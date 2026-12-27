//! HTTP admission for persistent Cloudroom chat sessions.
use crate::identity::{self, Access};
use crate::token_streams::{self, RunToken};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::Stream;
use reddington::model::{Error, StartRun};
use reddington::model_providers::ProviderKind;
use reddington::ports::ExecutionQueue;
use reddington::studio_chat::{
    ChatForkRequest, ChatMessageDraft, ChatMessageInsert, ChatSessionDetail, ChatSessionDraft,
    ChatSessionUpdate, workflow_input_from_message,
};
use reddington::studio_chat::{ChatMessage, ChatSession, TraceNode};
use reddington::workflow_model::{self, DispatchRequest, StreamEnd};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const RUN_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_RUN_TIMEOUT: Duration = Duration::from_secs(120);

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
            "/api/chat/sessions/{id}/messages/stream",
            post(post_message_stream).layer(DefaultBodyLimit::max(32 * 1024)),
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
        if bytes[index] == b'%'
            && let Some(hex) = value.get(index + 1..index + 3)
            && let Ok(parsed) = u8::from_str_radix(hex, 16)
        {
            out.push(parsed);
            index += 3;
            continue;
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
    if crate::harness_api::running(&id) {
        return Err(Error::Conflict(
            "a harness turn is running in this thread; stop it before deleting the thread".into(),
        )
        .into());
    }
    let thread = id.clone();
    db(store.clone(), move |store| store.delete_chat_session(&id)).await?;
    // The thread's sandbox, if a harness ever worked in it, goes with it.
    crate::harness_api::forget(&store, &thread).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Validates a draft, stores the user message and returns the turn context.
async fn admit_user_message(
    store: Store,
    id: &str,
    draft: ChatMessageDraft,
) -> ApiResult<(ChatSession, ChatMessage, String, Value)> {
    let id = id.to_owned();
    let attachments = draft.attachments.clone().unwrap_or_else(|| json!([]));
    let content = draft.content.trim().to_owned();
    if content.is_empty() {
        return Err(Error::Invalid("chat message content is required".into()).into());
    }
    // A harness works on one message at a time: the next waits for the turn to end.
    if crate::harness_api::running(&id) {
        return Err(Error::Conflict(
            "a harness turn is already running in this thread; stop it or wait for it".into(),
        )
        .into());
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
    db(store, {
        let content = content.clone();
        move |store| store.maybe_autotitle_chat_session(&id, &content)
    })
    .await?;
    Ok((session, user, content, attachments))
}

async fn post_message(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(draft): Json<ChatMessageDraft>,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    // The same endpoint streams when the client asks for server-sent events.
    if crate::studio_live_api::wants_sse(&headers) {
        return Ok(stream_message(store, id, draft, access)
            .await?
            .into_response());
    }
    let (session, user, content, attachments) =
        admit_user_message(store.clone(), &id, draft).await?;

    let (reply, run_id, traces, provider_id, model_id) = if session.mode == "workflow" {
        execute_workflow_turn(store.clone(), &session, &content, &attachments).await?
    } else {
        execute_model_turn(store.clone(), &session, &content, &attachments).await?
    };

    let assistant = db(store.clone(), {
        let id = id.clone();
        move |store| {
            store.insert_chat_reply(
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
    }))
    .into_response())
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
                    stop_after: None,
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

type EarlyReply = (String, Option<String>, Option<String>);

/// Resolves the provider and prompt of a direct-model turn, or the canned
/// reply when the provider cannot serve Cloudroom chat.
async fn prepare_model_turn(
    store: Store,
    session: &ChatSession,
    content: &str,
    attachments: &Value,
) -> ApiResult<Result<(DispatchRequest, String, String), EarlyReply>> {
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
        return Ok(Err((
            "Model provider is disabled.".into(),
            Some(provider_id),
            session.model_id.clone(),
        )));
    }
    if provider.kind == ProviderKind::Acp {
        return Ok(Err((
            "This thread uses a harness: send the message over the streaming endpoint (Accept: text/event-stream).".into(),
            Some(provider_id),
            session.model_id.clone(),
        )));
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
        let mut start = prompt.len() - 8_000;
        while !prompt.is_char_boundary(start) {
            start += 1;
        }
        prompt = prompt[start..].to_owned();
    }
    // Vault attachments: images go to multimodal models, documents join the prompt as text.
    let (extra, images) = db(store, {
        let mut input = reddington::model::Payload::new();
        input.insert("attachments".into(), attachments.clone());
        let workspace = session.workspace_id.clone();
        move |store| {
            Ok(reddington::workflow_media::multimodal_context_in(
                store,
                &input,
                Some(&workspace),
            ))
        }
    })
    .await?;
    let prompt = reddington::workflow_media::append_multimodal_text(prompt, &extra);
    let request = DispatchRequest {
        system_prompt: session.system_prompt.clone(),
        provider,
        model_id: model_id.clone(),
        prompt,
        skill_markdown: None,
        images,
    };
    Ok(Ok((request, provider_id, model_id)))
}

const NO_COMPLETION: &str = "Direct model provider did not return a completion.";

async fn execute_model_turn(
    store: Store,
    session: &ChatSession,
    content: &str,
    attachments: &Value,
) -> ApiResult<(
    String,
    Option<i64>,
    Vec<TraceNode>,
    Option<String>,
    Option<String>,
)> {
    let (request, provider_id, model_id) =
        match prepare_model_turn(store, session, content, attachments).await? {
            Ok(prepared) => prepared,
            Err((reply, provider_id, model_id)) => {
                return Ok((reply, None, Vec::new(), provider_id, model_id));
            }
        };
    let reply = match workflow_model::dispatch(&request).await {
        Ok(text) => text,
        Err(_) => NO_COMPLETION.into(),
    };
    Ok((reply, None, Vec::new(), Some(provider_id), Some(model_id)))
}

struct StreamedTurn {
    reply: String,
    run_id: Option<i64>,
    traces: Vec<TraceNode>,
    provider_id: Option<String>,
    model_id: Option<String>,
    cancelled: bool,
    /// A harness wrote the reply: it is scrubbed when stored, not refused.
    harness: bool,
}

fn forward(sender: &mpsc::Sender<SseEvent>, name: &str, payload: Value) {
    let _ = sender.try_send(token_streams::event(name, payload));
}

/// Forwards a workflow run's live text to the chat: its tokens, the start of
/// a retried attempt, and a notice when part of the preview was dropped.
fn forward_token(sender: &mpsc::Sender<SseEvent>, token: Option<RunToken>) {
    if let Some(token) = token
        && !matches!(token, RunToken::NodeDone { .. })
    {
        let _ = sender.try_send(token_streams::token_event(token));
    }
}

async fn stream_model_turn(
    store: Store,
    session: &ChatSession,
    content: &str,
    attachments: &Value,
    sender: &mpsc::Sender<SseEvent>,
    handle: &mut token_streams::StreamHandle,
) -> ApiResult<StreamedTurn> {
    // A harness keeps its own conversation and works in the thread's sandbox.
    let harness = db(store.clone(), {
        let provider_id = session.provider_id.clone();
        move |store| {
            Ok(provider_id
                .and_then(|id| store.model_provider(&id).ok())
                .filter(|provider| provider.enabled && provider.kind == ProviderKind::Acp))
        }
    })
    .await?;
    if let Some(provider) = harness {
        let (extra, _images) = db(store.clone(), {
            let mut input = reddington::model::Payload::new();
            input.insert("attachments".into(), attachments.clone());
            let workspace = session.workspace_id.clone();
            move |store| {
                Ok(reddington::workflow_media::multimodal_context_in(
                    store,
                    &input,
                    Some(&workspace),
                ))
            }
        })
        .await?;
        let prompt = reddington::workflow_media::append_multimodal_text(content.to_owned(), &extra);
        let finished =
            crate::harness_api::stream_turn(store, session, &provider, prompt, sender, handle)
                .await?;
        return Ok(StreamedTurn {
            reply: finished.reply,
            run_id: None,
            traces: finished.traces,
            provider_id: Some(provider.id),
            model_id: session.model_id.clone(),
            cancelled: finished.cancelled,
            harness: true,
        });
    }
    let (request, provider_id, model_id) =
        match prepare_model_turn(store, session, content, attachments).await? {
            Ok(prepared) => prepared,
            Err((reply, provider_id, model_id)) => {
                forward(sender, "token", json!({"delta": reply}));
                return Ok(StreamedTurn {
                    reply,
                    run_id: None,
                    traces: Vec::new(),
                    provider_id,
                    model_id,
                    cancelled: false,
                    harness: false,
                });
            }
        };
    let end = workflow_model::dispatch_stream(
        &request,
        |delta| forward(sender, "token", json!({"delta": delta})),
        async {
            tokio::select! {
                _ = handle.cancelled() => {}
                _ = sender.closed() => {}
            }
        },
    )
    .await;
    let (reply, cancelled) = match end {
        Ok(StreamEnd::Completed(text)) => (text, false),
        Ok(StreamEnd::Cancelled(partial)) => (partial, true),
        Err(_) => {
            forward(sender, "token", json!({"delta": NO_COMPLETION}));
            (NO_COMPLETION.into(), false)
        }
    };
    Ok(StreamedTurn {
        reply,
        run_id: None,
        traces: Vec::new(),
        provider_id: Some(provider_id),
        model_id: Some(model_id),
        cancelled,
        harness: false,
    })
}

async fn stream_workflow_turn(
    store: Store,
    session: &ChatSession,
    content: &str,
    attachments: &Value,
    sender: &mpsc::Sender<SseEvent>,
    handle: &mut token_streams::StreamHandle,
) -> ApiResult<StreamedTurn> {
    let workflow_id = session
        .workflow_id
        .clone()
        .ok_or_else(|| Error::Invalid("workflow mode requires a linked workflow_id".into()))?;
    let input = workflow_input_from_message(content, attachments);
    let admission = db(store.clone(), move |store| {
        store.submit(
            StartRun {
                stop_after: None,
                workflow_id,
                input,
                idempotency_key: None,
                revision: None,
            },
            now_ms(),
        )
    })
    .await?;
    let run_id = admission.run_id;
    forward(sender, "run", json!({"run_id": run_id}));
    let (_, mut tokens) = token_streams::subscribe_run(run_id);
    let deadline = Instant::now() + STREAM_RUN_TIMEOUT;
    let mut cancelled = false;
    let view = loop {
        let stop = tokio::select! {
            _ = handle.cancelled(), if !cancelled => true,
            _ = sender.closed(), if !cancelled => true,
            token = tokens.recv() => {
                forward_token(sender, token.ok());
                continue;
            }
            _ = tokio::time::sleep(Duration::from_millis(40)) => false,
        };
        if stop || (!cancelled && Instant::now() >= deadline) {
            cancelled = true;
            let _ = db(store.clone(), move |store| store.cancel(run_id, now_ms())).await;
        }
        let view = db(store.clone(), move |store| store.run(run_id)).await?;
        if matches!(
            view.state.as_str(),
            "succeeded" | "dead_letter" | "cancelled" | "failed"
        ) {
            break view;
        }
    };
    // Text still on its way, including from a separate worker process, is forwarded before the reply.
    token_streams::settle_relay(store.clone(), run_id).await;
    while let Ok(token) = tokens.try_recv() {
        forward_token(sender, Some(token));
    }
    drop(tokens);
    token_streams::release_run(run_id);
    let reply = db(store.clone(), move |store| {
        Ok(store.chat_reply_from_run(&view))
    })
    .await?;
    let traces = db(store, move |store| store.chat_trace_from_run(run_id)).await?;
    Ok(StreamedTurn {
        reply,
        run_id: Some(run_id),
        traces,
        provider_id: None,
        model_id: None,
        cancelled,
        harness: false,
    })
}

/// Same turn as `post_message`, delivered as server-sent events: `start`
/// (stream id and stored user message), `run` (workflow mode), `token`
/// deltas, then `done` or `error`. Cancelling through
/// `/api/streams/{id}/cancel` or closing the connection stops the provider
/// call; text received until then is stored as the assistant reply.
async fn post_message_stream(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(draft): Json<ChatMessageDraft>,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    operator(&access, &identity)?;
    stream_message(store, id, draft, access).await
}

async fn stream_message(
    store: Store,
    id: String,
    draft: ChatMessageDraft,
    access: Access,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    let (session, user, content, attachments) =
        admit_user_message(store.clone(), &id, draft).await?;
    let mut handle = token_streams::register();
    let (sender, receiver) = mpsc::channel(1024);
    tokio::spawn(async move {
        forward(
            &sender,
            "start",
            json!({"stream_id": handle.id, "user": user}),
        );
        let turn = if session.mode == "workflow" {
            stream_workflow_turn(
                store.clone(),
                &session,
                &content,
                &attachments,
                &sender,
                &mut handle,
            )
            .await
        } else {
            stream_model_turn(
                store.clone(),
                &session,
                &content,
                &attachments,
                &sender,
                &mut handle,
            )
            .await
        };
        let stored = match turn {
            Ok(turn) => {
                let cancelled = turn.cancelled;
                db(store, move |store| {
                    let assistant = if turn.cancelled && turn.reply.is_empty() {
                        None
                    } else {
                        let insert = ChatMessageInsert {
                            role: "assistant".into(),
                            content: turn.reply,
                            provider_id: turn.provider_id,
                            model_id: turn.model_id,
                            run_id: turn.run_id,
                            trace_nodes: turn.traces,
                            attachments: json!([]),
                        };
                        Some(if turn.harness {
                            store.insert_harness_reply(&id, insert)?
                        } else {
                            store.insert_chat_reply(&id, insert)?
                        })
                    };
                    let detail = store.chat_session_detail(&id)?;
                    Ok(json!({
                        "session": detail.session,
                        "messages": detail.messages,
                        "assistant": assistant,
                        "cancelled": cancelled,
                    }))
                })
                .await
            }
            Err(error) => Err(error),
        };
        let last = match stored {
            Ok(payload) => token_streams::event("done", payload),
            Err(error) => token_streams::event("error", json!({"message": error.0.to_string()})),
        };
        let _ = sender.send(last).await;
    });
    Ok(token_streams::sse(receiver, access))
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
