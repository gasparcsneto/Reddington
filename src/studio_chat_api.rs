//! HTTP admission for persistent Cloudroom chat sessions.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::{Error, StartRun};
use reddington::model_providers::ProviderKind;
use reddington::ports::ExecutionQueue;
use reddington::studio_chat::{
    ChatForkRequest, ChatMessageDraft, ChatMessageInsert, ChatSessionDetail, ChatSessionDraft,
    ChatSessionUpdate, workflow_input_from_message,
};
use reddington::workflow_model::{self, DispatchRequest};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const RUN_TIMEOUT: Duration = Duration::from_secs(20);

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/chat/sessions",
            get(list_sessions)
                .post(create_session)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/chat/sessions/{id}",
            get(read_session)
                .patch(update_session)
                .delete(delete_session)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/chat/sessions/{id}/messages",
            post(post_message).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/chat/sessions/{id}/fork",
            post(fork_session).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/chat/sessions/{id}/export", get(export_session))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() {
        return Err(Error::Forbidden);
    }
    let actor = access.actor();
    if !reddington::model::valid_id(actor) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let name = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if name == key {
            return Some(percent_decode(&value.replace('+', " ")));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(parsed) = u8::from_str_radix(hex, 16) {
                out.push(parsed);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

async fn list_sessions(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let search = query_value(query.as_deref(), "q");
    let sessions = db(store, move |store| {
        store.list_chat_sessions(workspace_id.as_deref(), search.as_deref())
    })
    .await?;
    Ok(Json(json!({ "sessions": sessions })))
}

async fn create_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<ChatSessionDraft>,
) -> ApiResult<(StatusCode, Json<reddington::studio_chat::ChatSession>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = query_value(query.as_deref(), "workspace_id");
    }
    let created = db(store, move |store| store.create_chat_session(draft)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn read_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<ChatSessionDetail>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.chat_session_detail(&id)).await?,
    ))
}

async fn update_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<ChatSessionUpdate>,
) -> ApiResult<Json<reddington::studio_chat::ChatSession>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.update_chat_session(&id, update)).await?,
    ))
}

async fn delete_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_chat_session(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn post_message(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(draft): Json<ChatMessageDraft>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let attachments = draft.attachments.clone().unwrap_or_else(|| json!([]));
    let content = draft.content.trim().to_owned();
    if content.is_empty() {
        return Err(Error::Invalid("chat message content is required".into()).into());
    }
    let session = db(store.clone(), {
        let id = id.clone();
        move |store| store.chat_session(&id)
    })
    .await?;
    let user = db(store.clone(), {
        let id = id.clone();
        let content = content.clone();
        let attachments = attachments.clone();
        let provider_id = session.provider_id.clone();
        let model_id = session.model_id.clone();
        move |store| {
            store.insert_chat_message(
                &id,
                ChatMessageInsert {
                    role: "user".into(),
                    content,
                    provider_id,
                    model_id,
                    run_id: None,
                    trace_nodes: Vec::new(),
                    attachments,
                },
            )
        }
    })
    .await?;
    db(store.clone(), {
        let id = id.clone();
        let content = content.clone();
        move |store| store.maybe_autotitle_chat_session(&id, &content)
    })
    .await?;

    let (reply, run_id, traces, provider_id, model_id) = if session.mode == "workflow" {
        execute_workflow_turn(store.clone(), &session, &content, &attachments).await?
    } else {
        execute_model_turn(store.clone(), &session, &content).await?
    };

    let assistant = db(store.clone(), {
        let id = id.clone();
        move |store| {
            store.insert_chat_message(
                &id,
                ChatMessageInsert {
                    role: "assistant".into(),
                    content: reply,
                    provider_id,
                    model_id,
                    run_id,
                    trace_nodes: traces,
                    attachments: json!([]),
                },
            )
        }
    })
    .await?;
    let detail = db(store, {
        let id = id.clone();
        move |store| store.chat_session_detail(&id)
    })
    .await?;
    Ok(Json(json!({
        "session": detail.session,
        "messages": detail.messages,
        "user": user,
        "assistant": assistant,
    })))
}

async fn execute_workflow_turn(
    store: Store,
    session: &reddington::studio_chat::ChatSession,
    content: &str,
    attachments: &Value,
) -> ApiResult<(
    String,
    Option<i64>,
    Vec<reddington::studio_chat::TraceNode>,
    Option<String>,
    Option<String>,
)> {
    let workflow_id = session
        .workflow_id
        .clone()
        .ok_or_else(|| Error::Invalid("workflow mode requires a linked workflow_id".into()))?;
    let input = workflow_input_from_message(content, attachments);
    let admission = db(store.clone(), {
        let workflow_id = workflow_id.clone();
        move |store| {
            store.submit(
                StartRun {
                    workflow_id,
                    input,
                    idempotency_key: None,
                    revision: None,
                },
                now_ms(),
            )
        }
    })
    .await?;
    let run_id = admission.run_id;
    let deadline = Instant::now() + RUN_TIMEOUT;
    loop {
        let view = db(store.clone(), move |store| store.run(run_id)).await?;
        if matches!(
            view.state.as_str(),
            "succeeded" | "dead_letter" | "cancelled" | "failed"
        ) || Instant::now() >= deadline
        {
            let reply = {
                let view = view.clone();
                db(store.clone(), move |store| {
                    Ok(store.chat_reply_from_run(&view))
                })
                .await?
            };
            let traces = db(store, move |store| store.chat_trace_from_run(run_id)).await?;
            return Ok((reply, Some(run_id), traces, None, None));
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn execute_model_turn(
    store: Store,
    session: &reddington::studio_chat::ChatSession,
    content: &str,
) -> ApiResult<(
    String,
    Option<i64>,
    Vec<reddington::studio_chat::TraceNode>,
    Option<String>,
    Option<String>,
)> {
    let provider_id = session
        .provider_id
        .clone()
        .unwrap_or_else(|| "llama-local".into());
    let history = db(store.clone(), {
        let id = session.id.clone();
        move |store| store.list_chat_messages(&id)
    })
    .await?;
    let provider = db(store.clone(), {
        let provider_id = provider_id.clone();
        move |store| store.model_provider(&provider_id)
    })
    .await?;
    if !provider.enabled {
        return Ok((
            "Model provider is disabled.".into(),
            None,
            Vec::new(),
            Some(provider_id),
            session.model_id.clone(),
        ));
    }
    if provider.kind == ProviderKind::Acp {
        return Ok((
            "ACP providers cannot run Cloudroom direct-model chat yet.".into(),
            None,
            Vec::new(),
            Some(provider_id),
            session.model_id.clone(),
        ));
    }
    let model_id = session
        .model_id
        .clone()
        .unwrap_or_else(|| provider.model_id.clone());
    let mut prompt = String::new();
    for message in history.iter().rev().skip(1).rev() {
        prompt.push_str(&message.role);
        prompt.push_str(": ");
        prompt.push_str(&message.content);
        prompt.push('\n');
    }
    prompt.push_str("user: ");
    prompt.push_str(content);
    if prompt.len() > 8_000 {
        prompt = prompt[prompt.len() - 8_000..].to_owned();
    }
    let request = DispatchRequest {
        provider,
        model_id: model_id.clone(),
        prompt,
        skill_markdown: None,
        images: Vec::new(),
    };
    let reply = match workflow_model::dispatch(&request).await {
        Ok(text) => text,
        Err(_) => "Direct model provider did not return a completion.".into(),
    };
    Ok((reply, None, Vec::new(), Some(provider_id), Some(model_id)))
}

async fn fork_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<ChatForkRequest>,
) -> ApiResult<(StatusCode, Json<ChatSessionDetail>)> {
    operator(&access, &identity)?;
    let forked = db(store, move |store| {
        store.fork_chat_session(&id, &request.from_message_id)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(forked)))
}

async fn export_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    let format = query_value(query.as_deref(), "format").unwrap_or_else(|| "markdown".into());
    let (content_type, body) = db(store, {
        let id = id.clone();
        let format = format.clone();
        move |store| store.export_chat_session(&id, &format)
    })
    .await?;
    let filename = if format == "json" {
        format!("{id}.json")
    } else {
        format!("{id}.md")
    };
    let mut response = body.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type).unwrap_or(HeaderValue::from_static("text/plain")),
    );
    response.headers_mut().insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{filename}\""))
            .unwrap_or(HeaderValue::from_static("attachment")),
    );
    Ok(response)
}
