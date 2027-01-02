//! HTTP admission for persistent Cloudroom chat sessions.
use crate::chat_turns;
use crate::identity::{self, Access};
use crate::title_gate::{CALLS, GATE};
use crate::token_streams::{self, RunToken};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::sse::{Event as SseEvent, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::Stream;
use reddington::access_roles::StudioRole;
use reddington::chat_run_origin::ChatSearchGrantDraft;
use reddington::model::{Error, StartRun};
use reddington::model_providers::{
    Locality, ModelProvider, ProviderKind, contains_secret_material,
};
use reddington::model_turns::PROVIDER as DEFAULT_PROVIDER;
use reddington::ports::ExecutionQueue;
use reddington::studio_chat::{
    ChatForkRequest, ChatMessage, ChatMessageDraft, ChatMessageInsert, ChatSession,
    ChatSessionDetail, ChatSessionDraft, ChatSessionUpdate, ChatUndoRequest, DefaultPersonaUpdate,
    TITLE_INSTRUCTIONS, TraceNode, title_from_reply, title_prompt, workflow_input_from_message,
};
use reddington::studio_workspaces::resolve_workspace_id;
use reddington::workflow_model::{self, DispatchRequest, StreamEnd};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// What a model may write when asked for a name: a few words, and some room
/// for one that thinks first.
const TITLE_MAX_TOKENS: u32 = 256;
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
            "/api/chat/default-persona",
            get(read_default_persona)
                .put(set_default_persona)
                .layer(DefaultBodyLimit::max(32 * 1024)),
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
        .route(
            "/api/chat/sessions/{id}/undo",
            post(undo_message).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/chat/sessions/{id}/title/suggest",
            post(suggest_title).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/api/chat/sessions/{id}/export", get(export_session))
        .route(
            "/api/chat/sessions/{id}/search-grants",
            get(list_search_grants)
                .post(create_search_grant)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/chat/sessions/{id}/search-grants/{grant_id}",
            delete(revoke_search_grant),
        )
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

fn search_grant_workspace(query: Option<&str>) -> Result<String, Error> {
    let workspace = query_value(query, "workspace_id")
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            Error::Invalid("chat search grants require an explicit workspace_id".into())
        })?;
    resolve_workspace_id(Some(&workspace))
}

async fn as_search_grant_owner<T: Send + 'static>(
    store: Store,
    identity: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut reddington::sqlite::SqliteStore, &str) -> Result<T, Error>
    + Send
    + 'static,
) -> ApiResult<T> {
    operator(&access, &identity)?;
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden.into());
    }
    db(store, move |store| match identity {
        Some(identity) => {
            identity.with_live_operator(&access, |_| operation(store, access.actor()))
        }
        None => operation(store, access.actor()),
    })
    .await
}

async fn list_search_grants(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let workspace = search_grant_workspace(query.as_deref())?;
    let grants = as_search_grant_owner(store, identity, access, move |store, _| {
        store.chat_search_grants(&workspace, &id)
    })
    .await?;
    Ok(Json(json!({"grants": grants})))
}

async fn create_search_grant(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(draft): Json<ChatSearchGrantDraft>,
) -> ApiResult<(
    StatusCode,
    Json<reddington::chat_run_origin::ChatSearchGrant>,
)> {
    let workspace = search_grant_workspace(query.as_deref())?;
    let grant = as_search_grant_owner(store, identity, access, move |store, actor| {
        store.grant_chat_search(&workspace, &id, actor, &draft)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(grant)))
}

async fn revoke_search_grant(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, grant)): Path<(String, i64)>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    let workspace = search_grant_workspace(query.as_deref())?;
    as_search_grant_owner(store, identity, access, move |store, _| {
        store.revoke_chat_search(&workspace, &id, grant)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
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

async fn read_default_persona(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id =
        resolve_workspace_id(query_value(query.as_deref(), "workspace_id").as_deref())?;
    let (workspace_id, system_prompt) = db(store, move |store| {
        let persona = store.default_persona(&workspace_id)?;
        Ok((workspace_id, persona))
    })
    .await?;
    Ok(Json(
        json!({"workspace_id": workspace_id, "system_prompt": system_prompt}),
    ))
}

async fn set_default_persona(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(update): Json<DefaultPersonaUpdate>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id =
        resolve_workspace_id(query_value(query.as_deref(), "workspace_id").as_deref())?;
    let (workspace_id, system_prompt) = db(store, move |store| {
        store.set_default_persona(&workspace_id, &update.system_prompt)?;
        let persona = store.default_persona(&workspace_id)?;
        Ok((workspace_id, persona))
    })
    .await?;
    Ok(Json(
        json!({"workspace_id": workspace_id, "system_prompt": system_prompt}),
    ))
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
        db(store, move |store| {
            if crate::harness_api::busy(&id) {
                return Err(Error::Conflict(
                    "a harness turn is running in this thread; change the thread between turns"
                        .into(),
                ));
            }
            store.update_chat_session(&id, update)
        })
        .await?,
    ))
}

/// Asks the thread's own model for a title and gives it to the thread. One
/// model call, only when somebody asks for it; no store lock is held during
/// the call. A thread that gets none keeps the title it has.
async fn suggest_title(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    // Held until this request ends, however it ends.
    let Some(turn) = GATE.enter(&id, Instant::now()) else {
        return Err(Error::Conflict("this thread is already asking for a title".into()).into());
    };
    let (asked_with, request) = db(store.clone(), {
        let id = id.clone();
        move |store| {
            let detail = store.chat_session_detail(&id)?;
            let session = detail.session;
            let provider_id = session.provider_id.as_deref().unwrap_or(DEFAULT_PROVIDER);
            let provider = store.model_provider(provider_id)?;
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Conflict(
                    "a harness thread has no model to ask for a title; rename it".into(),
                ));
            }
            if !provider.enabled {
                return Err(Error::Conflict("Model provider is disabled.".into()));
            }
            // The first messages may be older than the provider: they were not
            // written to be sent to whoever runs this one, nor to cost anything.
            if provider.locality != Locality::Local {
                return Err(Error::Conflict(
                    "only a local model is asked for a title; rename the thread".into(),
                ));
            }
            // What the server wrote in place of an answer says nothing of the subject.
            let said: Vec<ChatMessage> = detail
                .messages
                .into_iter()
                .filter(|message| message.role == "user" || message.content != NO_COMPLETION)
                .collect();
            let prompt = title_prompt(&said)?.ok_or_else(|| {
                Error::Conflict("the thread has no message to take a title from".into())
            })?;
            if contains_secret_material(&prompt) {
                return Err(Error::Conflict(
                    "the thread's first messages look like they hold a secret; rename it".into(),
                ));
            }
            let request = DispatchRequest {
                model_id: session
                    .model_id
                    .clone()
                    .unwrap_or_else(|| provider.model_id.clone()),
                provider,
                prompt,
                skill_markdown: None,
                images: Vec::new(),
                system_prompt: Some(TITLE_INSTRUCTIONS.into()),
            };
            Ok((session, request))
        }
    })
    .await?;
    if let Err(wait) = turn.call(Instant::now()) {
        let seconds = wait.as_millis().div_ceil(1_000).to_string();
        let mut answer = (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({
                "error": "too_many_titles",
                "message": format!("This thread asked for a title {CALLS} times in a minute; try again in {seconds} s."),
            })),
        )
            .into_response();
        if let Ok(value) = HeaderValue::from_str(&seconds) {
            answer.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return Ok(answer);
    }
    let title = match workflow_model::dispatch_short(&request, TITLE_MAX_TOKENS).await {
        Ok(reply) => title_from_reply(&reply),
        Err(_) => None,
    };
    let Some(title) = title else {
        return Ok((
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "error": "no_title",
                "message": "The model gave no title for this thread; its name was kept.",
            })),
        )
            .into_response());
    };
    if !access.active() {
        return Err(Error::Forbidden.into());
    }
    let session = db(store, move |store| {
        store.accept_suggested_title(&asked_with, &title)
    })
    .await?;
    Ok(Json(session).into_response())
}

async fn delete_session(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let thread = id.clone();
    db(store.clone(), move |store| {
        if crate::harness_api::busy(&id) {
            return Err(Error::Conflict(
                "a harness turn or queued prompt is active; stop or cancel it before deleting the thread"
                    .into(),
            ));
        }
        store.delete_chat_session(&id)
    })
    .await?;
    // The thread's sandbox, if a harness ever worked in it, goes with it.
    crate::harness_api::forget(&store, &thread).await;
    Ok(StatusCode::NO_CONTENT)
}

/// The ACP provider snapshot and its reservation travel with the admitted
/// message until the assistant reply has been stored. This prevents a later
/// provider edit from turning a different kind of request into an ACP turn.
struct HarnessAdmission {
    reservation: crate::harness_api::Turn,
    provider: ModelProvider,
}

fn harness_guidance(provider: &ModelProvider) -> &'static str {
    if provider.enabled {
        "This thread uses a harness: send the message over the streaming endpoint (Accept: text/event-stream)."
    } else {
        "Model provider is disabled."
    }
}

struct AdmittedMessage {
    session: ChatSession,
    user: ChatMessage,
    content: String,
    attachments: Value,
    harness: Option<HarnessAdmission>,
    receipt: bool,
    background: bool,
    turn: chat_turns::Turn,
}

/// Reserve a harness thread before storing its next user message. Both this
/// reservation and edits of the thread are serialized by the store lock.
async fn admit_user_message(
    store: Store,
    id: &str,
    draft: ChatMessageDraft,
    streaming: bool,
    queued: Option<crate::harness_api::queue::Claim>,
    child_parent: Option<(String, Access)>,
) -> ApiResult<AdmittedMessage> {
    let id = id.to_owned();
    let background = draft.background;
    let attachments = draft.attachments.unwrap_or_else(|| json!([]));
    let content = draft.content.trim().to_owned();
    if content.is_empty() {
        return Err(Error::Invalid("chat message content is required".into()).into());
    }
    db(store, move |store| {
        if crate::harness_api::running(&id) {
            return Err(Error::Conflict(
                "a harness turn is already running in this thread; stop it or wait for it".into(),
            ));
        }
        if queued.is_none() && crate::harness_api::queue::pending(&id) {
            return Err(Error::Conflict(
                "this thread has queued prompts; wait or cancel them first".into(),
            ));
        }
        let session = store.chat_session(&id)?;
        if session.mode == "workflow" {
            let workflow_id = session.workflow_id.as_deref().ok_or_else(|| {
                Error::Invalid("workflow mode requires a linked workflow_id".into())
            })?;
            store.require_chat_workflow_workspace(workflow_id, &session.workspace_id)?;
        }
        if let Some((parent_id, authority)) = child_parent.as_ref() {
            use reddington::access_roles::StudioRole;
            if !authority.active()
                || authority
                    .studio_role()
                    .is_none_or(|role| role < StudioRole::Editor)
            {
                return Err(Error::Forbidden);
            }
            let parent_id = parent_id.as_str();
            let parent = store.chat_session(parent_id)?;
            let allowed = parent.parent_session_id.is_none()
                && parent.mode == "direct_model"
                && session.workspace_id == parent.workspace_id
                && session.parent_session_id.as_deref() == Some(parent_id)
                && session.forked_from_message_id.is_none();
            if !allowed {
                return Err(Error::Invalid(
                    "destination is not an explicit child of this root".into(),
                ));
            }
            let parent_provider = parent
                .provider_id
                .as_deref()
                .and_then(|id| store.model_provider(id).ok())
                .filter(|provider| provider.enabled && provider.kind == ProviderKind::Acp)
                .ok_or_else(|| Error::Invalid("root has no enabled ACP provider".into()))?;
            crate::harness_api::harness_of(&parent_provider)?;
        }
        let provider = if session.mode == "direct_model" {
            session
                .provider_id
                .as_ref()
                .and_then(|provider_id| store.model_provider(provider_id).ok())
                .filter(|provider| provider.kind == ProviderKind::Acp)
        } else {
            None
        };
        if background && (!streaming || !provider.as_ref().is_some_and(|provider| provider.enabled))
        {
            return Err(Error::Invalid(
                "background turns require an enabled ACP provider and the streaming endpoint"
                    .into(),
            ));
        }
        if child_parent.is_some() {
            let provider = provider
                .as_ref()
                .filter(|provider| provider.enabled)
                .ok_or_else(|| Error::Invalid("child has no enabled ACP provider".into()))?;
            crate::harness_api::harness_of(provider)?;
        }
        if let Some(claim) = queued.as_ref() {
            let mode = store
                .harness_thread(&id)?
                .map_or_else(|| "manual".to_owned(), |row| row.permission_mode);
            crate::harness_api::queue::validate(&id, claim, provider.as_ref(), &mode)?;
        }
        let mut harness = match provider {
            Some(provider) => Some(HarnessAdmission {
                reservation: crate::harness_api::Turn::claim(&id)?,
                provider,
            }),
            None => None,
        };
        let turn = chat_turns::begin(&id);
        let insert = ChatMessageInsert {
            role: "user".into(),
            content: content.clone(),
            provider_id: session.provider_id.clone(),
            model_id: session.model_id.clone(),
            run_id: None,
            trace_nodes: Vec::new(),
            attachments: attachments.clone(),
        };
        let tracked = harness
            .as_mut()
            .filter(|admission| streaming && admission.provider.enabled);
        let receipt = tracked.is_some();
        let user = if let Some(admission) = tracked {
            let budget = crate::harness_api::harness_of(&admission.provider)
                .ok()
                .map(reddington::harness::time_request);
            let queue = queued.as_ref().map(|claim| (claim.id(), claim.actor()));
            let (user, granted) = store.insert_budgeted_harness_user_message(
                &id,
                insert,
                &admission.provider.id,
                queue,
                budget,
            )?;
            admission.reservation.set_protocol_seconds(granted);
            user
        } else {
            store.insert_chat_message(&id, insert)?
        };
        Ok(AdmittedMessage {
            session,
            user,
            content,
            attachments,
            harness,
            receipt,
            background,
            turn,
        })
    })
    .await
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
    let AdmittedMessage {
        session,
        user,
        content,
        attachments,
        harness,
        turn,
        ..
    } = admit_user_message(store.clone(), &id, draft, false, None, None).await?;

    let (reply, run_id, traces, provider_id, model_id) = if let Some(admission) = &harness {
        (
            harness_guidance(&admission.provider).into(),
            None,
            Vec::new(),
            Some(admission.provider.id.clone()),
            session.model_id.clone(),
        )
    } else if session.mode == "workflow" {
        execute_workflow_turn(store.clone(), &session, &user.id, &content, &attachments).await?
    } else {
        execute_model_turn(store.clone(), &session, &user, &attachments).await?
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
    drop(turn);
    let detail = db(store, {
        let id = id.clone();
        move |store| store.chat_session_detail(&id)
    })
    .await?;
    // Even the plain endpoint's explanatory response to an ACP request
    // belongs to the admitted message; release the reservation after storage.
    drop(harness);
    Ok(Json(json!({
        "session": detail.session,
        "messages": detail.messages,
        "user": user,
        "assistant": assistant,
    }))
    .into_response())
}

async fn admit_workflow_chat_run(
    store: Store,
    session: &ChatSession,
    user_message_id: &str,
    content: &str,
    attachments: &Value,
) -> ApiResult<reddington::model::Admission> {
    let workflow_id = session
        .workflow_id
        .clone()
        .ok_or_else(|| Error::Invalid("workflow mode requires a linked workflow_id".into()))?;
    let input = workflow_input_from_message(content, attachments);
    let session_id = session.id.clone();
    let workspace_id = session.workspace_id.clone();
    let user_message_id = user_message_id.to_owned();
    db(store, move |store| {
        store.require_chat_workflow_workspace(&workflow_id, &workspace_id)?;
        store.submit_chat_run(
            StartRun {
                stop_after: None,
                workflow_id,
                input,
                idempotency_key: None,
                revision: None,
            },
            &session_id,
            &user_message_id,
            &workspace_id,
            now_ms(),
        )
    })
    .await
}

async fn execute_workflow_turn(
    store: Store,
    session: &ChatSession,
    user_message_id: &str,
    content: &str,
    attachments: &Value,
) -> ApiResult<(
    String,
    Option<i64>,
    Vec<reddington::studio_chat::TraceNode>,
    Option<String>,
    Option<String>,
)> {
    let admission = admit_workflow_chat_run(
        store.clone(),
        session,
        user_message_id,
        content,
        attachments,
    )
    .await?;
    let run_id = admission.run_id;
    let deadline = Instant::now() + RUN_TIMEOUT;
    loop {
        let view = db(store.clone(), move |store| store.run(run_id)).await?;
        if matches!(
            view.state.as_str(),
            "succeeded" | "dead_letter" | "cancelled" | "failed"
        ) || view.parked_in_chat()
            || Instant::now() >= deadline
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
    user: &ChatMessage,
    attachments: &Value,
) -> ApiResult<Result<(DispatchRequest, String, String), EarlyReply>> {
    let provider_id = session
        .provider_id
        .clone()
        .unwrap_or_else(|| DEFAULT_PROVIDER.into());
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
    let prompt = db(store.clone(), {
        let user = user.clone();
        move |store| store.native_chat_prompt(&user)
    })
    .await?;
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
    user: &ChatMessage,
    attachments: &Value,
) -> ApiResult<(
    String,
    Option<i64>,
    Vec<TraceNode>,
    Option<String>,
    Option<String>,
)> {
    let (request, provider_id, model_id) =
        match prepare_model_turn(store, session, user, attachments).await? {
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
    /// An actual ACP attempt, with a scrubbed reply and terminal receipt.
    harness: Option<reddington::harness_turns::Outcome>,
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
    user: &ChatMessage,
    attachments: &Value,
    sender: &mpsc::Sender<SseEvent>,
    handle: &mut token_streams::StreamHandle,
    harness: Option<&HarnessAdmission>,
) -> ApiResult<StreamedTurn> {
    // Only the ACP provider admitted before the user message can run a harness.
    if let Some(admission) = harness {
        let provider = &admission.provider;
        if !provider.enabled {
            let reply = harness_guidance(provider).to_owned();
            forward(sender, "token", json!({"delta": reply}));
            return Ok(StreamedTurn {
                reply,
                run_id: None,
                traces: Vec::new(),
                provider_id: Some(provider.id.clone()),
                model_id: session.model_id.clone(),
                cancelled: false,
                harness: None,
            });
        }
        // A provider disabled or edited after admission must not silently
        // launch either the stale harness or a different one.
        let valid = db(store.clone(), {
            let (id, revision, harness_id) = (
                provider.id.clone(),
                provider.revision,
                provider.harness.clone(),
            );
            move |store| {
                Ok(store.model_provider(&id).is_ok_and(|current| {
                    current.enabled
                        && current.kind == ProviderKind::Acp
                        && current.revision == revision
                        && current.harness == harness_id
                }))
            }
        })
        .await?;
        if !valid {
            return Err(Error::Conflict("the ACP provider changed after admission; send a new message to use the current configuration".into()).into());
        }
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
        let prompt =
            reddington::workflow_media::append_multimodal_text(user.content.clone(), &extra);
        let finished = crate::harness_api::stream_turn(
            store,
            session,
            provider,
            prompt,
            sender,
            handle,
            &admission.reservation,
        )
        .await?;
        return Ok(StreamedTurn {
            reply: finished.reply,
            run_id: None,
            traces: finished.traces,
            provider_id: Some(provider.id.clone()),
            model_id: session.model_id.clone(),
            cancelled: finished.cancelled,
            harness: Some(finished.outcome),
        });
    }
    let (request, provider_id, model_id) =
        match prepare_model_turn(store, session, user, attachments).await? {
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
                    harness: None,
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
        harness: None,
    })
}

async fn stream_workflow_turn(
    store: Store,
    session: &ChatSession,
    user_message_id: &str,
    content: &str,
    attachments: &Value,
    sender: &mpsc::Sender<SseEvent>,
    handle: &mut token_streams::StreamHandle,
) -> ApiResult<StreamedTurn> {
    let admission = admit_workflow_chat_run(
        store.clone(),
        session,
        user_message_id,
        content,
        attachments,
    )
    .await?;
    let run_id = admission.run_id;
    // Certify the admitted revision: publishing a new workflow while this
    // turn starts cannot switch its disconnect policy.
    let workspace = session.workspace_id.clone();
    let detachable = db(store.clone(), move |store| {
        store.run_can_detach(run_id, &workspace)
    })
    .await
    .unwrap_or(false);
    forward(
        sender,
        "run",
        json!({"run_id": run_id, "detachable": detachable}),
    );
    let (_, mut tokens) = token_streams::subscribe_run(run_id);
    let deadline = Instant::now() + STREAM_RUN_TIMEOUT;
    let mut cancelled = false;
    let view = loop {
        let stop = tokio::select! {
            _ = handle.cancelled(), if !cancelled => true,
            _ = sender.closed(), if !cancelled && !detachable => true,
            token = tokens.recv() => {
                forward_token(sender, token.ok());
                continue;
            }
            _ = tokio::time::sleep(Duration::from_millis(40)) => false,
        };
        let mut view = db(store.clone(), move |store| store.run(run_id)).await?;
        if !stop && view.parked_in_chat() {
            break view;
        }
        if stop || (!cancelled && Instant::now() >= deadline) {
            cancelled = true;
            if let Ok(stopped) =
                db(store.clone(), move |store| store.cancel(run_id, now_ms())).await
            {
                view = stopped;
            }
        }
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
        harness: None,
    })
}

/// Same turn as `post_message`, delivered as server-sent events: `start`
/// (stream id and stored user message), `run` (workflow mode), `token`
/// deltas, then `done` or `error`. Cancelling through
/// `/api/streams/{id}/cancel` stops execution. Closing the connection
/// also stops it, except for certified local workflows or explicitly
/// detached ACP turns. A parked workflow stays in the durable queue.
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
    let admitted = admit_user_message(store.clone(), &id, draft, true, None, None).await?;
    Ok(start_admitted(store, id, admitted, access))
}

/// Internal queue driver only: the claim is never accepted from an HTTP
/// body. Admission still creates the ordinary user row and durable receipt.
pub(crate) async fn launch_queued(
    store: Store,
    id: String,
    claim: crate::harness_api::queue::Claim,
) -> ApiResult<String> {
    let access = claim.access.clone();
    let draft = ChatMessageDraft {
        content: claim.content.clone(),
        attachments: None,
        background: true,
    };
    let admitted = admit_user_message(store.clone(), &id, draft, true, Some(claim), None).await?;
    let user = admitted.user.id.clone();
    drop(start_admitted(store, id, admitted, access));
    Ok(user)
}

/// Explicit child dispatch only; the ordinary admission rechecks parentage,
/// permissions and the child budget before storing a durable turn receipt.
pub(crate) async fn launch_child(
    store: Store,
    parent: String,
    id: String,
    content: String,
    access: Access,
) -> ApiResult<String> {
    use reddington::access_roles::StudioRole;
    if !access.active()
        || access
            .studio_role()
            .is_none_or(|role| role < StudioRole::Editor)
    {
        return Err(Error::Forbidden.into());
    }
    let draft = ChatMessageDraft {
        content,
        attachments: None,
        background: true,
    };
    let admitted = admit_user_message(
        store.clone(),
        &id,
        draft,
        true,
        None,
        Some((parent, access.clone())),
    )
    .await?;
    let user = admitted.user.id.clone();
    drop(start_admitted(store, id, admitted, access));
    Ok(user)
}

fn start_admitted(
    store: Store,
    id: String,
    admitted: AdmittedMessage,
    access: Access,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let AdmittedMessage {
        session,
        user,
        content,
        attachments,
        mut harness,
        receipt,
        background,
        turn: answering,
    } = admitted;
    let user_message_id = user.id.clone();
    let mut handle = token_streams::register();
    if let Some(admission) = &mut harness {
        admission
            .reservation
            .attach(&handle.id, access.clone(), background);
    }
    let (sender, receiver) = mpsc::channel(1024);
    crate::spawn_as_caller(async move {
        forward(
            &sender,
            "start",
            json!({"stream_id": handle.id, "user": user}),
        );
        let turn = if session.mode == "workflow" {
            stream_workflow_turn(
                store.clone(),
                &session,
                &user_message_id,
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
                &user,
                &attachments,
                &sender,
                &mut handle,
                harness.as_ref(),
            )
            .await
        };
        let archive = harness
            .as_ref()
            .and_then(|admission| admission.reservation.archive());
        let primary_archive = archive.clone();
        use reddington::harness_turns::Outcome;
        let settle_session = id.clone();
        let settle_user = user_message_id.clone();
        let stored = match turn {
            Ok(turn) => {
                let cancelled = turn.cancelled;
                db(store.clone(), move |store| {
                    let assistant = if turn.cancelled && turn.reply.is_empty() {
                        if let Some(outcome) = turn.harness {
                            store.finish_harness_turn_without_reply(
                                &id,
                                &user_message_id,
                                outcome,
                                now_ms(),
                                primary_archive.as_ref(),
                            )?;
                        }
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
                        Some(if let Some(outcome) = turn.harness {
                            store.finish_harness_turn_with_reply(
                                &id,
                                &user_message_id,
                                insert,
                                outcome,
                                primary_archive.as_ref(),
                            )?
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
        if receipt && stored.is_err() {
            // Setup/dispatch or storage failed. If the reply transaction did
            // not already settle it, end the receipt; never fabricate a reply.
            let fallback_session = settle_session.clone();
            let fallback_user = settle_user.clone();
            let archived = db(store.clone(), move |store| {
                store.finish_harness_turn_without_reply(
                    &fallback_session,
                    &fallback_user,
                    Outcome::Failed,
                    now_ms(),
                    archive.as_ref(),
                )
            })
            .await;
            if archived.is_err() {
                // Archive storage failure must not leave a running receipt.
                // The original error remains visible; this is not a success.
                let _ = db(store, move |store| {
                    store.finish_harness_turn_without_reply(
                        &settle_session,
                        &settle_user,
                        Outcome::Failed,
                        now_ms(),
                        None,
                    )
                })
                .await;
            }
        }
        let last = match stored {
            Ok(payload) => token_streams::event("done", payload),
            Err(error) => token_streams::event("error", json!({"message": error.0.to_string()})),
        };
        // The final reply is stored (or the error known) before another
        // harness turn is admitted; do not wait for a slow SSE reader.
        drop(harness);
        drop(answering);
        token_streams::send_last(&sender, last).await;
    });
    token_streams::sse(receiver, access)
}

/// Takes back the last message and its answer. To ask again, the caller sends
/// the message it is given back.
async fn undo_message(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<ChatUndoRequest>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    db(store, move |store| {
        let session = store.chat_session(&id)?;
        let provider = session
            .provider_id
            .as_ref()
            .and_then(|provider| store.model_provider(provider).ok());
        if session.mode == "direct_model"
            && provider.is_some_and(|provider| provider.kind == ProviderKind::Acp)
        {
            return Err(Error::Conflict(
                "a harness remembers what it was told; fork the thread instead".into(),
            ));
        }
        if chat_turns::answering(&id) || crate::harness_api::running(&id) {
            return Err(Error::Conflict(
                "an answer is under way in this thread; stop it or wait for it".into(),
            ));
        }
        let undone =
            store.undo_chat_message(&id, &request.message_id, request.through.as_deref())?;
        let detail = store.chat_session_detail(&id)?;
        Ok(Json(json!({
            "session": detail.session,
            "messages": detail.messages,
            "undone": undone,
        })))
    })
    .await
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
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let (content_type, body) = db(store, {
        let id = id.clone();
        let format = format.clone();
        move |store| store.export_chat_session_scoped(&id, &format, workspace_id.as_deref())
    })
    .await?;
    if !access.active() {
        return Err(Error::Forbidden.into());
    }
    let extension = match format.as_str() {
        "json" => "json",
        "jsonl" => "jsonl",
        _ => "md",
    };
    let filename = format!("{id}.{extension}");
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
