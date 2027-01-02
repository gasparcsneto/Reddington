mod access_api;
mod admin_cli;
mod agent_profiles_api;
mod agent_runtime;
mod channel_gateways_api;
mod chat_turns;
mod compute_api;
mod compute_rental_api;
mod credential_profiles_api;
mod delegation_api;
mod doctor_cli;
mod eval_suites_api;
mod harness_api;
mod identity;
mod inference;
mod integrations_hub_api;
mod mcp_catalog;
mod mcp_connectors_api;
mod mcp_preview;
mod mcp_server_api;
mod mcp_workflow;
mod memory_semantic_api;
mod memory_sharing_api;
mod model_discovery_api;
mod model_providers_api;
mod openapi_api;
mod permission_api;
mod profile_goals_api;
mod profile_inference;
mod profile_kanban_api;
mod profile_resource_api;
mod profile_routine_delivery_api;
mod profile_routines_api;
mod profile_routines_supervisor;
mod prompt_library_api;
mod published_apps_api;
mod run_agent_steps_api;
mod run_annotations_api;
mod run_cli;
mod run_compare_api;
mod run_diagnostics_api;
mod run_history_ops_api;
mod run_limits_api;
mod run_profile_api;
mod run_timeline_api;
mod runs_replay_api;
mod sandbox_api;
mod session_api;
mod skill_registry_api;
mod skills_api;
mod studio_analytics_api;
mod studio_arena_api;
mod studio_audit_api;
mod studio_budget_api;
mod studio_chat_api;
mod studio_dlq_api;
mod studio_expressions_api;
mod studio_live_api;
mod studio_packages_api;
mod studio_system_api;
mod studio_triggers_api;
mod supervision_cadence;
mod title_gate;
mod token_streams;
mod workflow_cache_api;
mod workflow_code_api;
mod workflow_compare_api;
mod workflow_data_table_api;
mod workflow_drafts_api;
mod workflow_generate_api;
mod workflow_guardrail_api;
mod workflow_human_input_api;
mod workflow_media_api;
mod workflow_notify_api;
mod workflow_partial_run_api;
mod workflow_preflight_api;
mod workflow_resilience_api;
mod workflow_schedule_api;
mod workflow_schedule_supervisor;
mod workflow_tests_api;
mod workflow_versions_api;
mod workflow_wait_api;
mod workflow_web_extract_api;
mod workflow_webhook_http;
mod workspace_api;
mod workspace_bundle_api;
mod workspace_files_api;
mod workspace_knowledge_api;
mod workspace_supervisor;
mod workspace_tables_api;
mod workspace_vars_api;

use axum::extract::{DefaultBodyLimit, FromRequest, Path, RawQuery, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::{self, Stream};
use reddington::agent::{
    DeterministicProvider, MemoryNote, MemorySearchPage, MemoryUpdate, ToolDescriptor,
    ToolRegistry, TurnRecord, TurnRequest,
};
use reddington::model::{self, Error, NodeKind, Publication, StartRun};
use reddington::ports::Failure;
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, finish_claim};
use serde::{Deserialize, Deserializer};
use serde_json::json;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

type Store = Arc<Mutex<SqliteStore>>;
type ApiResult<T> = Result<T, ApiError>;
const MEMORY_COLLECTION_INTERVAL: Duration = Duration::from_secs(60);

struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

impl ApiError {
    /// The status, the name and the words an error is answered with.
    fn described(self) -> (StatusCode, &'static str, String) {
        match self.0 {
            Error::Invalid(detail) => (StatusCode::BAD_REQUEST, "invalid_input", detail),
            Error::Forbidden => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Operation is not allowed".into(),
            ),
            Error::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found",
                "Resource not found".into(),
            ),
            Error::Conflict(detail) => (StatusCode::CONFLICT, "conflict", detail),
            Error::Capacity => (
                StatusCode::TOO_MANY_REQUESTS,
                "capacity",
                "Execution queue is full".into(),
            ),
            Error::StaleLease => (
                StatusCode::CONFLICT,
                "stale_lease",
                "Worker lease expired".into(),
            ),
            Error::Storage(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage",
                "Local storage operation failed".into(),
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.described();
        (status, Json(json!({"error":code,"message":message}))).into_response()
    }
}

fn container_bind_allowed() -> bool {
    matches!(
        std::env::var("REDDINGTON_CONTAINER").as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn database_path() -> PathBuf {
    if let Some(path) = std::env::var_os("REDDINGTON_DB") {
        return PathBuf::from(path);
    }
    if let Some(dir) = std::env::var_os("REDDINGTON_DATA_DIR") {
        return PathBuf::from(dir).join("workflows.sqlite");
    }
    PathBuf::from(".reddington/workflows.sqlite")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

tokio::task_local! {
    /// `(principal id, role)` of the request being handled, for the audit trail.
    pub(crate) static REQUEST_ACTOR: (String, String);
}

/// Starts work that goes on after the request without losing who asked
/// for it: a plain `tokio::spawn` drops the request's actor, and what the
/// work writes to the audit log is then signed "system".
pub(crate) fn spawn_as_caller<F>(work: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match REQUEST_ACTOR.try_with(Clone::clone) {
        Ok(actor) => tokio::spawn(REQUEST_ACTOR.scope(actor, work)),
        Err(_) => tokio::spawn(work),
    }
}

async fn db<T, F>(state: Store, operation: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&mut SqliteStore) -> model::Result<T> + Send + 'static,
{
    let actor = REQUEST_ACTOR.try_with(Clone::clone).ok();
    // Inside a workflow step: what the step has spent on model calls so far,
    // so the call that settles the step stores it in the same transaction.
    let spend = reddington::run_limits::current();
    tokio::task::spawn_blocking(move || {
        let mut connection = held(&state);
        connection.set_audit_actor(actor);
        connection.set_step_spend(spend);
        let result = operation(&mut connection);
        connection.set_audit_actor(None);
        connection.set_step_spend(None);
        result
    })
    .await
    .map_err(|_| Error::Storage("storage task unavailable".into()))?
    .map_err(ApiError)
}

/// The store, behind its lock. A panic inside one storage call must not take
/// the store away from every request after it: the call's transaction was
/// rolled back as it unwound, so the lock is cleared and the store handed on.
pub(crate) fn held(store: &Store) -> std::sync::MutexGuard<'_, SqliteStore> {
    store.lock().unwrap_or_else(|poisoned| {
        store.clear_poison();
        let mut store = poisoned.into_inner();
        store.settle_after_panic();
        store
    })
}

fn trusted_origin(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get("host").and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    if !matches!(
        authority.host(),
        "127.0.0.1" | "localhost" | "[::1]" | "::1"
    ) {
        return false;
    }
    headers.get("origin").is_none_or(|origin| {
        origin
            .to_str()
            .is_ok_and(|value| value.eq_ignore_ascii_case(&format!("http://{host}")))
    })
}

/// Host names, other than this machine's own, under which the routes made
/// for outside callers answer. Set by the operator in
/// `REDDINGTON_PUBLIC_HOSTS`; empty unless they do.
static PUBLIC_HOSTS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// Reads `REDDINGTON_PUBLIC_HOSTS`: up to eight host names separated by
/// commas, no scheme, port, path or wildcard. A bad value stops the start.
fn parse_public_hosts(raw: Option<&str>) -> Result<Vec<String>, String> {
    let mut hosts = Vec::new();
    for item in raw.unwrap_or("").split(',') {
        let host = item.trim().to_ascii_lowercase();
        if host.is_empty() {
            continue;
        }
        let label = |label: &str| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        if host.len() > 253 || !host.contains('.') || !host.split('.').all(label) {
            return Err(format!(
                "REDDINGTON_PUBLIC_HOSTS: `{item}` is not a host name (no scheme, port, path or wildcard)"
            ));
        }
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    if hosts.len() > 8 {
        return Err("REDDINGTON_PUBLIC_HOSTS takes at most eight host names".into());
    }
    Ok(hosts)
}

/// The routes made to be called from outside this machine: each checks its
/// caller by itself (a secret, a signature, a published key) or is public by
/// what it is. The Studio and its own API are not among them.
fn inbound_path(path: &str) -> bool {
    path.starts_with("/api/webhooks/")
        || path.starts_with(reddington::webhook_listen::TEST_PREFIX)
        || path.starts_with("/hooks/routines/")
        || path.starts_with("/api/run/")
        || path.starts_with("/mcp/")
        || path.starts_with("/app/")
        || (path.starts_with("/api/channels/") && path.ends_with("/inbound"))
        || matches!(
            path,
            "/app-runner.js"
                | "/v1/chat/completions"
                | "/v1/responses"
                | "/v1/models"
                | "/api/integrations/oauth/callback"
        )
}

/// A request for an inbound route under a host name the operator listed.
fn public_origin(headers: &HeaderMap, path: &str) -> bool {
    let Some(hosts) = PUBLIC_HOSTS.get().filter(|hosts| !hosts.is_empty()) else {
        return false;
    };
    if !inbound_path(path) {
        return false;
    }
    let Some(host) = headers.get("host").and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    if !hosts
        .iter()
        .any(|listed| authority.host().eq_ignore_ascii_case(listed))
    {
        return false;
    }
    // A page may call these routes only from the same host it was served under.
    headers.get("origin").is_none_or(|origin| {
        origin.to_str().is_ok_and(|value| {
            value.eq_ignore_ascii_case(&format!("https://{host}"))
                || value.eq_ignore_ascii_case(&format!("http://{host}"))
        })
    })
}

/// Marks a webhook call from a page served elsewhere, under a host this
/// server answers under. The guard lets it through to the webhook's own
/// handler, which refuses it unless the trigger lists the page's origin.
#[derive(Clone, Copy)]
pub(crate) struct ForeignOrigin;

/// The paths the Studio's trigger webhooks answer on: the one handler that
/// reads `ForeignOrigin`. Anything else under the prefix is another handler's.
fn trigger_webhook_path(path: &str) -> bool {
    (path.starts_with("/api/webhooks/")
        && !path.starts_with(workflow_webhook_http::DELIVERY_PREFIX))
        || path.starts_with(reddington::webhook_listen::TEST_PREFIX)
}

/// A trigger webhook call that fails the guard for its origin alone.
fn foreign_webhook_call(headers: &HeaderMap, path: &str) -> bool {
    if !trigger_webhook_path(path) || !headers.contains_key("origin") {
        return false;
    }
    let mut bare = headers.clone();
    bare.remove("origin");
    trusted_origin(&bare) || public_origin(&bare, path)
}

async fn local_guard(mut request: Request, next: Next) -> Response {
    let trusted =
        trusted_origin(request.headers()) || public_origin(request.headers(), request.uri().path());
    if !trusted && foreign_webhook_call(request.headers(), request.uri().path()) {
        request.extensions_mut().insert(ForeignOrigin);
    } else if !trusted {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"origin","message":"Use a local host and same origin"})),
        )
            .into_response();
    }
    let dynamic = request.uri().path().starts_with("/api/");
    // A webhook can answer with a page its workflow wrote: that page gets an
    // origin of its own and runs nothing, so it cannot act as the Studio.
    let webhook = request.uri().path().starts_with("/api/webhooks/")
        || request
            .uri()
            .path()
            .starts_with(reddington::webhook_listen::TEST_PREFIX);
    let mut response = next.run(request).await;
    if dynamic {
        response
            .headers_mut()
            .insert("cache-control", "no-store".parse().unwrap());
    }
    let policy = if webhook {
        "sandbox; default-src 'none'; style-src 'unsafe-inline'; img-src data: https:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    } else {
        "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'"
    };
    response
        .headers_mut()
        .insert("content-security-policy", policy.parse().unwrap());
    response
        .headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    response
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({"status":"ok","workflow_schema":1}))
}

async fn list_workflows(
    State(store): State<Store>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<model::WorkflowSummary>>> {
    let workspace_id = studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |s| s.workflows_in_workspace(&workspace_id)).await?,
    ))
}

async fn publish(
    State(store): State<Store>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    RawQuery(query): RawQuery,
    Json(doc): Json<Publication>,
) -> ApiResult<(StatusCode, Json<model::Revision>)> {
    let workspace_id = studio_live_api::query_workspace(query.as_deref())?;
    let revision = if doc.workflow.schema_version == 2 {
        mcp_workflow::authorized(
            store,
            supervisor,
            identity,
            access,
            move |s, authority, _| {
                s.require_workspace(&workspace_id)?;
                let revision = s.publish_mcp(doc, authority.fixture)?;
                home_publication(s, &revision, &workspace_id)?;
                Ok(revision)
            },
        )
        .await?
    } else {
        db(store, move |s| {
            // A workspace that does not exist is refused before anything is
            // stored: the workflow used to be saved in the default workspace
            // and the request answered "not found".
            s.require_workspace(&workspace_id)?;
            let revision = s.publish(doc)?;
            home_publication(s, &revision, &workspace_id)?;
            Ok(revision)
        })
        .await?
    };
    Ok((StatusCode::CREATED, Json(revision)))
}

/// Puts a new workflow in the workspace it was published from, and keeps its
/// audit history with the workspace the workflow is in. A later revision saved
/// from another workspace used to move that history there, away from the
/// workflow.
fn home_publication(
    store: &mut SqliteStore,
    revision: &model::Revision,
    workspace_id: &str,
) -> model::Result<()> {
    let id = &revision.workflow.id;
    if revision.revision == 1 {
        store.assign_workflow_workspace(id, workspace_id)?;
    }
    let home = store
        .workflow_workspace_id(id)
        .unwrap_or_else(|_| workspace_id.to_owned());
    let _ = store.rehome_workflow_audit(id, &home);
    Ok(())
}

pub(crate) fn query_integer(query: Option<String>, expected: &str) -> ApiResult<Option<i64>> {
    let Some(query) = query else { return Ok(None) };
    let Some((name, value)) = query.split_once('=') else {
        return Err(Error::Invalid(format!("expected numeric {expected} query parameter")).into());
    };
    let integer = value.parse::<i64>().ok().filter(|value| *value >= 0);
    if name != expected || integer.is_none() {
        return Err(Error::Invalid(format!("expected numeric {expected} query parameter")).into());
    }
    Ok(integer)
}

async fn get_workflow(
    State(store): State<Store>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<model::Revision>> {
    let workspace = studio_live_api::explicit_workspace(query.as_deref())?;
    let revision = if workspace.is_some() {
        studio_live_api::optional_query_i64(query.as_deref(), "revision")?
    } else {
        query_integer(query, "revision")?
    };
    Ok(Json(
        db(store, move |s| {
            if let Some(workspace) = workspace.as_deref()
                && s.workflow_workspace_id(&id)? != workspace
            {
                return Err(Error::NotFound);
            }
            s.revision(&id, revision)
        })
        .await?,
    ))
}

async fn list_runs(
    State(store): State<Store>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<model::RunSummary>>> {
    let before = query_integer(query, "before")?.unwrap_or(i64::MAX);
    Ok(Json(db(store, move |s| s.runs(&id, before)).await?))
}

async fn submit(
    State(store): State<Store>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    headers: axum::http::HeaderMap,
    Json(mut request): Json<StartRun>,
) -> ApiResult<(StatusCode, Json<model::Admission>)> {
    // The key may come as the `Idempotency-Key` header, which HTTP clients
    // and proxies that retry know how to send, or in the body as before.
    if let Some(value) = headers.get("idempotency-key") {
        let key = value
            .to_str()
            .map_err(|_| Error::Invalid("invalid idempotency key".into()))?;
        match &request.idempotency_key {
            Some(named) if named != key => {
                return Err(Error::Invalid(
                    "the Idempotency-Key header and idempotency_key name different keys".into(),
                )
                .into());
            }
            _ => request.idempotency_key = Some(key.to_owned()),
        }
    }
    let response = if supervisor.is_some() {
        mcp_workflow::authorized(
            store,
            supervisor,
            identity,
            access,
            move |s, authority, _| s.submit_mcp(request, authority.fixture, now_ms()),
        )
        .await?
    } else {
        db(store, move |s| s.submit(request, now_ms())).await?
    };
    let status = if response.reused {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((status, Json(response)))
}

async fn replay(
    State(store): State<Store>,
    Path(id): Path<i64>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
) -> ApiResult<(StatusCode, Json<model::Admission>)> {
    let response = if supervisor.is_some() {
        mcp_workflow::authorized(
            store,
            supervisor,
            identity,
            access,
            move |s, authority, _| s.replay_mcp(id, authority.fixture, now_ms()),
        )
        .await?
    } else {
        db(store, move |s| s.replay(id, now_ms())).await?
    };
    Ok((StatusCode::ACCEPTED, Json(response)))
}

async fn cancel(
    State(store): State<Store>,
    Path(id): Path<i64>,
) -> ApiResult<Json<model::RunView>> {
    Ok(Json(db(store, move |s| s.cancel(id, now_ms())).await?))
}

async fn stats(State(store): State<Store>) -> ApiResult<Json<model::EngineStats>> {
    Ok(Json(db(store, |s| s.stats()).await?))
}

async fn get_run(
    State(store): State<Store>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<model::RunView>> {
    let workspace = studio_live_api::explicit_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |s| s.run_in_workspace(id, workspace.as_deref())).await?,
    ))
}

async fn get_events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> ApiResult<Response> {
    if studio_live_api::wants_sse(&headers) {
        return studio_live_api::watch_run_live_events(
            State(store),
            Extension(identity),
            Extension(access),
            Path(id),
            RawQuery(query),
            headers,
        )
        .await;
    }
    let workspace = studio_live_api::explicit_workspace(query.as_deref())?;
    let after = match studio_live_api::optional_query_i64(query.as_deref(), "after")? {
        Some(value) => value,
        None if workspace.is_some() => 0,
        None => query_integer(query, "after")?.unwrap_or(0),
    };
    let events = db(store, move |s| match workspace {
        Some(workspace) => s.run_events_in_workspace(id, after, &workspace),
        None => s.events(id, after, 200),
    })
    .await?;
    Ok(Json(events).into_response())
}

struct StreamCursor {
    store: Store,
    access: identity::Access,
    run: i64,
    after: i64,
    buffered: VecDeque<model::Event>,
    complete: bool,
}

async fn watch_events(
    State(store): State<Store>,
    Extension(access): Extension<identity::Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    db(store.clone(), move |s| s.run(id)).await?;
    let resume = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(0);
    let after = query_integer(query, "after")?.unwrap_or(0);
    let cursor = StreamCursor {
        store,
        access,
        run: id,
        after: resume.max(after),
        buffered: VecDeque::new(),
        complete: false,
    };
    let stream = stream::unfold(cursor, |mut c| async move {
        loop {
            if !c.access.active() {
                return None;
            }
            if let Some(event) = c.buffered.pop_front() {
                c.after = event.sequence;
                let payload =
                    serde_json::to_string(&event).expect("event serialization is infallible");
                return Some((
                    Ok(SseEvent::default().id(c.after.to_string()).data(payload)),
                    c,
                ));
            }
            if c.complete {
                return None;
            }
            let (run, after) = (c.run, c.after);
            let batch = db(c.store.clone(), move |s| {
                let state = s.run(run)?.state;
                let terminal = !matches!(state.as_str(), "queued" | "running" | "waiting_human");
                let events = s.events(run, after, 200)?;
                Ok((terminal, events))
            })
            .await;
            match batch {
                Ok((terminal, events)) => {
                    c.complete = terminal && events.len() < 200;
                    c.buffered = events.into();
                    if c.buffered.is_empty() && !c.complete {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                }
                Err(_) => {
                    c.complete = true;
                    return Some((
                        Ok(SseEvent::default()
                            .event("store_error")
                            .data("stream unavailable")),
                        c,
                    ));
                }
            }
        }
    });
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

async fn agent_turn(
    State(store): State<Store>,
    Path((profile, session)): Path<(String, String)>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    Json(request): Json<TurnRequest>,
) -> ApiResult<Json<TurnRecord>> {
    if request.skill.is_some() {
        return Ok(Json(
            skills_api::authorized(store, identity, access.clone(), move |s, scope, _| {
                s.agent_turn_scoped(
                    scope,
                    &profile,
                    &session,
                    request,
                    &DeterministicProvider,
                    || access.active().then(now_ms).ok_or(Error::Forbidden),
                )
            })
            .await?,
        ));
    }
    Ok(Json(
        db(store, move |s| {
            s.agent_turn(
                &profile,
                &session,
                request,
                &DeterministicProvider,
                now_ms(),
            )
        })
        .await?,
    ))
}

async fn agent_history(
    State(store): State<Store>,
    Path((profile, session)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<TurnRecord>>> {
    let before = query_integer(query, "before")?.unwrap_or(i64::MAX);
    Ok(Json(
        db(store, move |s| s.agent_history(&profile, &session, before)).await?,
    ))
}

async fn remember(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    Path((profile, key)): Path<(String, String)>,
    Json(update): Json<MemoryUpdate>,
) -> ApiResult<Json<MemoryNote>> {
    Ok(Json(
        db(store, move |s| {
            if let Some(retention) = update.retention {
                let identity = identity.ok_or(Error::Forbidden)?;
                identity.with_live_memory_access(&access, &profile, || {
                    s.remember_with_retention(&profile, &key, update.value, Some(retention), || {
                        access.active().then(now_ms).ok_or(Error::Forbidden)
                    })
                })
            } else {
                s.remember_with_retention(&profile, &key, update.value, None, || Ok(now_ms()))
            }
        })
        .await?,
    ))
}

async fn recall(
    State(store): State<Store>,
    Path((profile, key)): Path<(String, String)>,
) -> ApiResult<Json<MemoryNote>> {
    Ok(Json(db(store, move |s| s.recall(&profile, &key)).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemorySearchRequest {
    query: String,
    #[serde(default, deserialize_with = "provided_search_field")]
    limit: Option<i64>,
    #[serde(default, deserialize_with = "provided_search_field")]
    after: Option<String>,
}

fn provided_search_field<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

async fn search_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    Path(profile): Path<String>,
    request: Request,
) -> Result<Json<MemorySearchPage>, Response> {
    let identity = identity.ok_or_else(|| ApiError(Error::Forbidden).into_response())?;
    let Json(search) = Json::<MemorySearchRequest>::from_request(request, &())
        .await
        .map_err(|rejection| {
            (
                rejection.status(),
                Json(json!({"error":"invalid_search_request","message":"Invalid memory search request"})),
            ).into_response()
        })?;
    db(store, move |s| {
        identity.with_live_memory_access(&access, &profile, || {
            let limit = usize::try_from(search.limit.unwrap_or(10))
                .map_err(|_| Error::Invalid("invalid memory search page size".into()))?;
            s.search_memory(
                &profile,
                &search.query,
                limit,
                search.after.as_deref(),
                || access.active().then(now_ms).ok_or(Error::Forbidden),
            )
        })
    })
    .await
    .map(Json)
    .map_err(IntoResponse::into_response)
}

async fn forget(
    State(store): State<Store>,
    Path((profile, key)): Path<(String, String)>,
) -> ApiResult<StatusCode> {
    db(store, move |s| s.forget(&profile, &key)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn tools() -> Json<Vec<ToolDescriptor>> {
    Json(ToolRegistry::local().list())
}

async fn models(
    Extension(model): Extension<inference::ModelConfig>,
    Extension(access): Extension<identity::Access>,
) -> Json<Vec<serde_json::Value>> {
    let mut models = vec![json!({
        "id": DeterministicProvider::ID,
        "streaming": false,
        "tool_calls": true,
        "max_input_bytes": DeterministicProvider::MAX_INPUT_BYTES,
        "context_tokens": null,
        "usage": false
    })];
    if let Some(model) = model {
        let profile_stream = access
            .profile()
            .is_some_and(|profile| model.allows_profile(profile));
        if access.operator() || profile_stream {
            let mut capability = json!({
                "id": reddington::model_turns::PROVIDER,
                "streaming": true,
                "tool_calls": false,
                "max_input_bytes": reddington::model_turns::MAX_MODEL_INPUT_BYTES,
                "context_tokens": null,
                "usage": true
            });
            if profile_stream {
                capability["turn_transport"] = json!("profile");
                capability["context_attachments"] = json!(model.checks_context());
            }
            if model.checks_context() {
                capability["context_preflight"] = json!(true);
            }
            models.push(capability);
        }
    }
    Json(models)
}

type EffectPolicy = Option<Arc<reddington::effects::Policy>>;

async fn effect_availability(
    Extension(policy): Extension<EffectPolicy>,
) -> Json<serde_json::Value> {
    Json(json!({"enabled": policy.is_some()}))
}

async fn request_effect(
    State(store): State<Store>,
    Extension(access): Extension<identity::Access>,
    Extension(policy): Extension<EffectPolicy>,
    Json(request): Json<reddington::effects::EffectRequest>,
) -> ApiResult<Json<reddington::effects::Effect>> {
    let policy = policy.ok_or(Error::Forbidden)?;
    Ok(Json(
        db(store, move |s| {
            s.request_effect(request, &policy, now_ms(), access.actor())
        })
        .await?,
    ))
}

async fn read_effect(
    State(store): State<Store>,
    Path(id): Path<i64>,
) -> ApiResult<Json<reddington::effects::Effect>> {
    Ok(Json(db(store, move |s| s.effect(id)).await?))
}

async fn effect_audit(
    State(store): State<Store>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<reddington::effects::AuditEvent>>> {
    Ok(Json(db(store, move |s| s.effect_audit(id)).await?))
}

async fn approve_effect(
    State(store): State<Store>,
    Extension(access): Extension<identity::Access>,
    Path(id): Path<i64>,
    Extension(policy): Extension<EffectPolicy>,
) -> ApiResult<Json<reddington::effects::Effect>> {
    let policy = policy.ok_or(Error::Forbidden)?;
    Ok(Json(
        db(store, move |s| {
            s.decide_effect(id, true, &policy, now_ms(), access.actor())
        })
        .await?,
    ))
}

async fn cancel_effect(
    State(store): State<Store>,
    Extension(access): Extension<identity::Access>,
    Path(id): Path<i64>,
    Extension(policy): Extension<EffectPolicy>,
) -> ApiResult<Json<reddington::effects::Effect>> {
    let policy = policy.ok_or(Error::Forbidden)?;
    Ok(Json(
        db(store, move |s| {
            s.decide_effect(id, false, &policy, now_ms(), access.actor())
        })
        .await?,
    ))
}

async fn dispatch_effects(store: Store, policy: Arc<reddington::effects::Policy>) {
    loop {
        let binding = policy.clone();
        if let Ok(Some(claim)) =
            db(store.clone(), move |s| s.claim_effect(&binding, now_ms())).await
        {
            let confirmed = reddington::effects::send(&policy, &claim).await;
            let binding = policy.clone();
            let _ = db(store.clone(), move |s| {
                s.settle_effect(&claim, confirmed, &binding, now_ms())
            })
            .await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn app(
    effects: EffectPolicy,
    model: inference::ModelConfig,
    identity: identity::Config,
    mcp: mcp_catalog::Config,
    preview: mcp_preview::Config,
    workflow_preview: mcp_workflow::Config,
    webhooks: bool,
) -> Router<Store> {
    let public = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/style.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/n8n-shell.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../web/n8n-shell.css"),
                )
            }),
        )
        .route(
            "/editor.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/editor.js"),
                )
            }),
        )
        .route(
            "/profile-goals.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/profile-goals.js"),
                )
            }),
        )
        .route(
            "/profile-kanban.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/profile-kanban.js"),
                )
            }),
        )
        .route(
            "/profile-routines.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/profile-routines.js"),
                )
            }),
        )
        .route(
            "/workflow-schedules.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-schedules.js"),
                )
            }),
        )
        .route(
            "/workflow-webhooks.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-webhooks.js"),
                )
            }),
        )
        .route(
            "/model-providers.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/model-providers.js"),
                )
            }),
        )
        .route(
            "/workflow-favorites.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-favorites.js"),
                )
            }),
        )
        .route(
            "/visual-explorer.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/visual-explorer.js"),
                )
            }),
        )
        .route(
            "/studio-views.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/studio-views.js"),
                )
            }),
        )
        .route(
            "/workspace.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workspace.js"),
                )
            }),
        )
        .route(
            "/checkpoints.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/checkpoints.js"),
                )
            }),
        )
        .route(
            "/side-chat.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/side-chat.js"),
                )
            }),
        )
        .route(
            "/skill-registry.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/skill-registry.js"),
                )
            }),
        )
        .route(
            "/mcp-connectors.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/mcp-connectors.js"),
                )
            }),
        )
        .route(
            "/workflow-resilience.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-resilience.js"),
                )
            }),
        )
        .route(
            "/workflow-templates.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-templates.js"),
                )
            }),
        )
        .route(
            "/agent-profiles.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/agent-profiles.js"),
                )
            }),
        )
        .route(
            "/studio-live.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/studio-live.js"),
                )
            }),
        )
        .route(
            "/model-compare.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/model-compare.js"),
                )
            }),
        )
        .route(
            "/canvas-ergonomics.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/canvas-ergonomics.js"),
                )
            }),
        )
        .route(
            "/command-palette.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/command-palette.js"),
                )
            }),
        )
        .route(
            "/model-discovery.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/model-discovery.js"),
                )
            }),
        )
        .route(
            "/studio-analytics.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/studio-analytics.js"),
                )
            }),
        )
        .route(
            "/model-picker.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/model-picker.js"),
                )
            }),
        )
        .route(
            "/workflow-history.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-history.js"),
                )
            }),
        )
        .route(
            "/node-pinning.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/node-pinning.js"),
                )
            }),
        )
        .route(
            "/prompt-library.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/prompt-library.js"),
                )
            }),
        )
        .route(
            "/eval-suites.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/eval-suites.js"),
                )
            }),
        )
        .route(
            "/workspace-variables.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workspace-variables.js"),
                )
            }),
        )
        .route(
            "/knowledge-base.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/knowledge-base.js"),
                )
            }),
        )
        .route(
            "/published-apps.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/published-apps.js"),
                )
            }),
        )
        .route(
            "/workflow-generate.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-generate.js"),
                )
            }),
        )
        .route(
            "/run-diagnostics.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-diagnostics.js"),
                )
            }),
        )
        .route(
            "/run-replay.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-replay.js"),
                )
            }),
        )
        .route(
            "/crew-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/crew-studio.js"),
                )
            }),
        )
        .route(
            "/router-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/router-studio.js"),
                )
            }),
        )
        .route(
            "/workspace-bundle.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workspace-bundle.js"),
                )
            }),
        )
        .route(
            "/human-input-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/human-input-studio.js"),
                )
            }),
        )
        .route(
            "/preflight-health.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/preflight-health.js"),
                )
            }),
        )
        .route(
            "/code-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/code-studio.js"),
                )
            }),
        )
        .route(
            "/loop-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/loop-studio.js"),
                )
            }),
        )
        .route(
            "/guardrail-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/guardrail-studio.js"),
                )
            }),
        )
        .route(
            "/media-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/media-studio.js"),
                )
            }),
        )
        .route(
            "/notify-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/notify-studio.js"),
                )
            }),
        )
        .route(
            "/notifications-feed.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/notifications-feed.js"),
                )
            }),
        )
        .route(
            "/run-diff.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-diff.js"),
                )
            }),
        )
        .route(
            "/cache-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/cache-studio.js"),
                )
            }),
        )
        .route(
            "/cache-manager.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/cache-manager.js"),
                )
            }),
        )
        .route(
            "/run-profiler.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-profiler.js"),
                )
            }),
        )
        .route(
            "/web-extract-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/web-extract-studio.js"),
                )
            }),
        )
        .route(
            "/edge-insert.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/edge-insert.js"),
                )
            }),
        )
        .route(
            "/workspace-files.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workspace-files.js"),
                )
            }),
        )
        .route(
            "/trigger-runtime.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/trigger-runtime.js"),
                )
            }),
        )
        .route(
            "/partial-run.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/partial-run.js"),
                )
            }),
        )
        .route(
            "/run-history-ops.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-history-ops.js"),
                )
            }),
        )
        .route(
            "/workflow-drafts.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-drafts.js"),
                )
            }),
        )
        .route(
            "/wait-webhook.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/wait-webhook.js"),
                )
            }),
        )
        .route(
            "/run-annotations.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-annotations.js"),
                )
            }),
        )
        .route(
            "/dispatch-receipts.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/dispatch-receipts.js"),
                )
            }),
        )
        .route(
            "/output-schema.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/output-schema.js"),
                )
            }),
        )
        .route(
            "/canvas-annotations.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/canvas-annotations.js"),
                )
            }),
        )
        .route(
            "/canvas-groups.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/canvas-groups.js"),
                )
            }),
        )
        .route(
            "/data-table-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/data-table-studio.js"),
                )
            }),
        )
        .route(
            "/tables-manager.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/tables-manager.js"),
                )
            }),
        )
        .route(
            "/node-palette.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/node-palette.js"),
                )
            }),
        )
        .route(
            "/curl-import.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/curl-import.js"),
                )
            }),
        )
        .route(
            "/http-pagination.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/http-pagination.js"),
                )
            }),
        )
        .route(
            "/system-health.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/system-health.js"),
                )
            }),
        )
        .route(
            "/expression-picker.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/expression-picker.js"),
                )
            }),
        )
        .route(
            "/run-limits.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/run-limits.js"),
                )
            }),
        )
        .route(
            "/dlq-studio.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/dlq-studio.js"),
                )
            }),
        )
        .route(
            "/token-stream.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/token-stream.js"),
                )
            }),
        )
        .route(
            "/cloudroom-chat.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/cloudroom-chat.js"),
                )
            }),
        )
        .route(
            "/chat-kept.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/chat-kept.js"),
                )
            }),
        )
        .route(
            "/chat-persona.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/chat-persona.js"),
                )
            }),
        )
        .route(
            "/chat-snippets.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/chat-snippets.js"),
                )
            }),
        )
        .route(
            "/credential-profiles.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/credential-profiles.js"),
                )
            }),
        )
        .route(
            "/model-arena.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/model-arena.js"),
                )
            }),
        )
        .route(
            "/workflow-tests.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/workflow-tests.js"),
                )
            }),
        )
        .route(
            "/agent-trace.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/agent-trace.js"),
                )
            }),
        )
        .route(
            "/audit-feed.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/audit-feed.js"),
                )
            }),
        )
        .route(
            "/integrations-hub.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/integrations-hub.js"),
                )
            }),
        )
        .route(
            "/n8n-shell.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/n8n-shell.js"),
                )
            }),
        )
        .route(
            "/brand.png",
            get(|| async {
                (
                    [("content-type", "image/png")],
                    include_bytes!("../branding/logo/reddington.png").as_slice(),
                )
            }),
        )
        .route("/healthz", get(health))
        .route(
            "/api/session",
            get(identity::mode)
                .post(identity::login)
                .delete(identity::logout),
        );

    let public = public
        .merge(workflow_webhook_http::delivery_routes(webhooks))
        .merge(workspace_api::webhook_routes())
        .merge(published_apps_api::public_routes())
        .merge(mcp_server_api::public_routes())
        .merge(studio_triggers_api::public_routes())
        .merge(channel_gateways_api::public_routes())
        .merge(integrations_hub_api::public_routes());
    let protected = Router::new()
        .merge(workflow_webhook_http::management_routes(webhooks))
        .merge(skills_api::routes())
        .merge(workflow_schedule_api::routes())
        .merge(profile_inference::routes())
        .merge(delegation_api::routes())
        .merge(profile_goals_api::routes())
        .merge(profile_kanban_api::routes())
        .merge(profile_routines_api::routes())
        .merge(profile_routine_delivery_api::routes())
        .merge(memory_semantic_api::routes())
        .merge(memory_sharing_api::routes())
        .merge(model_providers_api::routes())
        .merge(model_discovery_api::routes())
        .merge(studio_analytics_api::routes())
        .merge(studio_budget_api::routes())
        .merge(run_diagnostics_api::routes())
        .merge(run_history_ops_api::routes())
        .merge(run_limits_api::routes())
        .merge(sandbox_api::routes())
        .merge(compute_api::routes())
        .merge(compute_rental_api::routes())
        .merge(harness_api::routes())
        .merge(studio_triggers_api::management_routes())
        .merge(permission_api::routes())
        .merge(agent_profiles_api::routes())
        .merge(workspace_api::routes())
        .merge(session_api::routes())
        .merge(skill_registry_api::routes())
        .merge(mcp_connectors_api::routes())
        .merge(workflow_resilience_api::routes())
        .merge(workflow_compare_api::routes())
        .merge(workflow_versions_api::routes())
        .merge(prompt_library_api::routes())
        .merge(eval_suites_api::routes())
        .merge(workspace_vars_api::routes())
        .merge(workspace_knowledge_api::routes())
        .merge(published_apps_api::management_routes())
        .merge(mcp_server_api::management_routes())
        .merge(openapi_api::routes())
        .merge(workflow_generate_api::routes())
        .merge(workflow_human_input_api::routes())
        .merge(workflow_drafts_api::routes())
        .merge(workflow_partial_run_api::routes())
        .merge(workflow_wait_api::routes())
        .merge(runs_replay_api::routes())
        .merge(workflow_code_api::routes())
        .merge(workflow_guardrail_api::routes())
        .merge(workflow_media_api::routes())
        .merge(workflow_notify_api::routes())
        .merge(workflow_cache_api::routes())
        .merge(workflow_web_extract_api::routes())
        .merge(workflow_data_table_api::routes())
        .merge(workspace_tables_api::routes())
        .merge(run_compare_api::routes())
        .merge(run_annotations_api::routes())
        .merge(run_profile_api::routes())
        .merge(workspace_files_api::routes())
        .merge(workflow_preflight_api::routes())
        .merge(studio_system_api::routes())
        .merge(studio_expressions_api::routes())
        .merge(studio_dlq_api::routes())
        .merge(studio_chat_api::routes())
        .merge(token_streams::routes())
        .merge(agent_runtime::routes())
        .merge(integrations_hub_api::routes())
        .merge(channel_gateways_api::routes())
        .merge(access_api::routes())
        .merge(studio_packages_api::routes())
        .merge(credential_profiles_api::routes())
        .merge(studio_arena_api::routes())
        .merge(workflow_tests_api::routes())
        .merge(run_timeline_api::routes())
        .merge(run_agent_steps_api::routes())
        .merge(studio_audit_api::routes())
        .merge(studio_live_api::routes())
        .merge(workspace_bundle_api::routes())
        .route("/api/workflows", get(list_workflows).post(publish))
        .route("/api/workflows/{id}", get(get_workflow))
        .route("/api/workflows/{id}/runs", get(list_runs))
        .route("/api/runs", post(submit))
        .route("/api/status", get(stats))
        .route(
            "/api/effects",
            get(effect_availability).post(request_effect),
        )
        .route("/api/effects/{id}", get(read_effect))
        .route("/api/effects/{id}/audit", get(effect_audit))
        .route("/api/effects/{id}/approve", post(approve_effect))
        .route("/api/effects/{id}/cancel", post(cancel_effect))
        .route("/api/tools", get(tools))
        .route("/api/mcp/catalog", get(mcp_catalog::read))
        .route("/api/mcp/pure", get(mcp_preview::describe))
        .route("/api/mcp/workflow", get(mcp_workflow::capability))
        .route(
            "/api/runs/{id}/steps/{node}/mcp-approval",
            get(mcp_workflow::proposal).post(mcp_workflow::approve),
        )
        .route(
            "/api/runs/{id}/steps/{node}/mcp-dispatch",
            post(mcp_workflow::dispatch),
        )
        .route("/api/mcp/pure/approvals", post(mcp_preview::approve))
        .route(
            "/api/mcp/pure/approvals/{id}",
            get(mcp_preview::read_receipt),
        )
        .route(
            "/api/mcp/pure/approvals/{id}/invoke",
            post(mcp_preview::invoke),
        )
        .route("/api/models", get(models))
        .route("/api/inference", post(inference::start))
        .route(
            "/api/agents/{profile}/{session}/turns",
            get(agent_history).post(agent_turn),
        )
        .route(
            "/api/memory/{profile}/{key}",
            get(recall).put(remember).delete(forget),
        )
        .route(
            "/api/memory-search/{profile}",
            post(search_memory).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/runs/{id}/replay", post(replay))
        .route("/api/runs/{id}/cancel", post(cancel))
        .route("/api/runs/{id}", get(get_run))
        .route("/api/runs/{id}/events", get(get_events))
        .route("/api/runs/{id}/stream", get(watch_events))
        .route_layer(middleware::from_fn_with_state(
            identity.clone(),
            identity::authorize,
        ));

    public
        .merge(protected)
        .layer(Extension(identity))
        .layer(Extension(effects))
        .layer(Extension(model))
        .layer(Extension(mcp))
        .layer(Extension(preview))
        .layer(Extension(workflow_preview))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(middleware::from_fn(local_guard))
}

/// Keeps a worker's heartbeat fresh while it runs a step. Never returns.
/// Resolves on Ctrl+C or SIGTERM (what `docker stop` sends), so workers can
/// sign off and release their leases instead of waiting to be declared dead.
/// How long requests in hand get to finish once the server is asked to stop.
/// Shorter than the ten seconds a container runtime waits before it kills.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// The longest a step's lease is kept by renewal. Every call a step makes has
/// its own time limit; this only bounds a step that never comes back.
const MAX_STEP_MS: i64 = 30 * 60 * 1000;

/// Runs beside a step: reports the worker in and keeps the step's lease, so
/// that a model still streaming after its first lease is not handed out again.
async fn heartbeat(store: Store, id: String, step: Option<(i64, String, i64)>) {
    let started = now_ms();
    loop {
        tokio::time::sleep(Duration::from_millis(
            reddington::queue_workers::HEARTBEAT_MS as u64,
        ))
        .await;
        let worker = id.clone();
        let step = step.clone();
        let _ = db(store.clone(), move |s| {
            let now = now_ms();
            s.worker_heartbeat(&worker, now)?;
            if let Some((run_id, node_id, epoch)) = step
                && now - started < MAX_STEP_MS
            {
                s.renew_step_lease(run_id, &node_id, epoch, &worker, now)?;
            }
            Ok(())
        })
        .await;
    }
}

/// How often runs are checked against their time ceiling.
const RUN_TIME_CHECK: Duration = Duration::from_secs(1);

/// Stops runs that have used up their time, on a timer of its own: a run
/// whose workers are all in the middle of long calls, or that only waits,
/// is stopped as well. Does nothing where no run has a time ceiling.
async fn watch_run_time(store: Store) {
    let mut consecutive = 0u64;
    loop {
        tokio::time::sleep(RUN_TIME_CHECK).await;
        let failures = match db(store.clone(), |s| s.stop_overdue_runs_report(now_ms())).await {
            Ok(report) => report.failures,
            Err(_) => 1,
        };
        reddington::ops_guard::record_run_time_sweep(failures);
        if failures == 0 {
            if consecutive != 0 {
                eprintln!("run-time watchdog: checks recovered");
            }
            consecutive = 0;
        } else {
            consecutive = consecutive.saturating_add(1);
            // Bounded, non-sensitive diagnostics: never emit a workflow,
            // run id, error detail, or credential value.
            if consecutive == 1 || consecutive.is_multiple_of(60) {
                eprintln!(
                    "run-time watchdog: {failures} check(s) incomplete; retrying on the next pass"
                );
            }
        }
    }
}

async fn work(store: Store, id: String) {
    let mut last_beat = 0;
    loop {
        // Idle workers report in too, so a silent worker means a dead one.
        if now_ms() - last_beat >= reddington::queue_workers::HEARTBEAT_MS {
            last_beat = now_ms();
            let worker = id.clone();
            let _ = db(store.clone(), move |s| {
                s.worker_heartbeat(&worker, now_ms())
            })
            .await;
        }
        let worker = id.clone();
        let claimed = db(store.clone(), move |s| s.claim(&worker, now_ms())).await;
        let (run_id, leased) = match &claimed {
            Ok(Some(claim)) => (
                claim.run_id,
                (claim.run_id, claim.node.id.clone(), claim.epoch),
            ),
            _ => {
                settle_claim(store.clone(), claimed).await;
                continue;
            }
        };
        // Cancelling the run drops the step future, which kills any model,
        // HTTP or sandbox helper process the step still has in flight.
        // Every node that calls a model streams its text to the canvas. `llm`
        // publishes its one call itself; the others stream each call their own
        // logic makes. Either way the attempt is opened here, so that it is
        // always closed: finished when the step settles, abandoned if the
        // step is dropped first.
        let live_node = match &claimed {
            Ok(Some(claim)) if reddington::run_token_relay::streams(claim.node.kind) => Some((
                claim.node.id.clone(),
                claim.epoch,
                claim.node.kind == NodeKind::Llm,
            )),
            _ => None,
        };
        // Every model call the step makes is counted against the run's ceilings.
        let meter = match &claimed {
            Ok(Some(claim)) => Some(reddington::run_limits::Meter::new(
                claim.run_id,
                &claim.node.id,
                claim.epoch,
                claim.budget,
            )),
            _ => None,
        };
        // The step future is large: it lives on the heap so wrapping it stays cheap.
        let settle = Box::pin(settle_claim(store.clone(), claimed));
        let step = async move {
            let Some((node_id, epoch, publishes_itself)) = live_node else {
                return settle.await;
            };
            let attempt = token_streams::LiveAttempt::open(run_id, &node_id, epoch);
            if publishes_itself {
                settle.await;
            } else {
                reddington::workflow_model::with_live_tokens(attempt.publisher(), settle).await;
            }
            attempt.finish();
        };
        let metered = async {
            match meter.clone() {
                Some(meter) => reddington::run_limits::with_meter(meter, step).await,
                None => step.await,
            }
        };
        // Dropping the step on a cancel also abandons its live text, for that attempt only.
        tokio::select! {
            _ = metered => {}
            _ = token_streams::run_cancelled(store.clone(), run_id) => {}
            _ = heartbeat(store.clone(), id.clone(), Some(leased)) => {}
        }
        // A step dropped before it settled still spent what its calls cost,
        // and so did one whose settling write failed (a lease that had
        // passed on, a busy database): that spend used to be lost. Storing
        // it again for the same attempt replaces the row, it does not add.
        if let Some(meter) = meter {
            let spend = meter.spend();
            if spend.calls > 0 {
                let _ = db(store.clone(), move |s| {
                    s.record_step_spend(&spend, now_ms())
                })
                .await;
            }
        }
        last_beat = now_ms();
    }
}

async fn dispatch_http_page(
    store: &Store,
    claim: &model::Claim,
    request: &reddington::workflow_http::PreparedHttp,
    workspace: Option<&str>,
    position: u32,
) -> Result<reddington::workflow_http::HttpResponse, reddington::workflow_http::HttpFailure> {
    use reddington::dispatch_receipts::{EffectAdmission, EffectOrigin, EffectOutcome};
    use reddington::workflow_http;

    if !request.method.mutating() {
        return workflow_http::dispatch_explained(request).await;
    }
    let Some(workspace) = workspace.map(str::to_owned) else {
        return Err((
            Failure::Stopped,
            Some("HTTP dispatch workspace was not prepared"),
        ));
    };
    let held = claim.clone();
    let admitted = db(store.clone(), move |store| {
        store.begin_dispatch(
            &held,
            EffectOrigin::Http {
                workspace: &workspace,
                position,
            },
            now_ms(),
        )
    })
    .await;
    let operation = match admitted {
        Ok(EffectAdmission::Dispatch(id)) => id,
        Ok(EffectAdmission::Reconcile(_)) => return Err((Failure::Stopped, None)),
        Err(error) if matches!(error.0, model::Error::Forbidden) => {
            return Err((
                Failure::Stopped,
                Some("HTTP workflow changed workspace before dispatch"),
            ));
        }
        Err(_) => {
            return Err((
                Failure::Stopped,
                Some("HTTP dispatch admission could not be recorded"),
            ));
        }
    };
    let (response, outcome) = workflow_http::dispatch_with_outcome(request).await;
    let held = claim.clone();
    let settled = db(store.clone(), move |store| {
        store.settle_dispatch(&held, &operation, outcome, now_ms())?;
        if matches!(outcome, EffectOutcome::Acknowledged) {
            Ok(store.dispatch_to_reconcile(&held, now_ms())?.is_none())
        } else {
            Ok(true)
        }
    })
    .await;
    if matches!(settled, Ok(true)) {
        response
    } else {
        Err((
            Failure::Stopped,
            Some("HTTP dispatch could not be settled under the current lease"),
        ))
    }
}

async fn settle_http_items(store: Store, claim: model::Claim) -> ApiResult<()> {
    use reddington::workflow_http;

    let outcome = match workflow_http::claim_item_inputs(&claim) {
        Ok((inputs, mut outputs)) => {
            let timeout_ms = claim
                .node
                .http
                .as_ref()
                .map_or(0, |binding| binding.timeout_ms);
            let remaining = claim.deadline_ms.saturating_sub(now_ms()).max(0) as u64;
            let mutating = claim
                .node
                .http
                .as_ref()
                .is_some_and(|binding| binding.method.mutating());
            let mutating_batch = claim
                .node
                .http
                .as_ref()
                .is_some_and(|binding| binding.max_mutating_items.is_some());
            let deadline =
                tokio::time::Instant::now() + Duration::from_millis(timeout_ms.min(remaining));
            let mut acknowledged = false;
            let batch = async {
                for (index, input) in inputs.into_iter().enumerate() {
                    let (mut request, scope) = {
                        let held = claim.clone();
                        let input = input.clone();
                        db(store.clone(), move |s| {
                            s.prepare_item_http(&held, &input, now_ms())
                        })
                        .await
                        .map_err(|error| {
                            (
                                Failure::InvalidOutput,
                                workflow_http::preparing_reason(&error.0),
                            )
                        })?
                    };
                    if mutating_batch {
                        let left = deadline
                            .saturating_duration_since(tokio::time::Instant::now())
                            .as_millis() as u64;
                        if left < workflow_http::MIN_TIMEOUT_MS {
                            return Err((Failure::Stopped, Some("HTTP item batch timeout".into())));
                        }
                        request.timeout_ms = request.timeout_ms.min(left);
                    }
                    let response = dispatch_http_page(
                        &store,
                        &claim,
                        &request,
                        scope.as_deref(),
                        index as u32 + 1,
                    )
                    .await
                    .map_err(|(failure, reason)| (failure, reason.map(str::to_owned)))?;
                    acknowledged = true;
                    let output = workflow_http::apply_kept_response(input, response, None)
                        .map_err(|error| (Failure::InvalidOutput, Some(error.to_string())))?;
                    outputs
                        .push(output)
                        .map_err(|error| (Failure::InvalidOutput, Some(error.to_string())))?;
                }
                outputs
                    .finish()
                    .map_err(|error| (Failure::InvalidOutput, Some(error.to_string())))
            };
            if mutating {
                // Let the transport classify and settle the admitted receipt
                // under its own timeout before deciding what the step did.
                batch.await.map_err(|(failure, reason)| {
                    // A confirmed prefix needs reconciliation after a local
                    // failure too. Never restart or continue that item batch.
                    (
                        if mutating_batch && acknowledged {
                            Failure::Stopped
                        } else {
                            failure
                        },
                        reason,
                    )
                })
            } else {
                tokio::time::timeout(Duration::from_millis(timeout_ms.min(remaining)), batch)
                    .await
                    .unwrap_or_else(|_| {
                        Err((Failure::Transient, Some("HTTP item batch timeout".into())))
                    })
            }
        }
        Err(error) => Err((Failure::InvalidOutput, Some(error.to_string()))),
    };
    db(store, move |s| match outcome {
        Ok(output) => s.finish(&claim, &output, now_ms()),
        Err((failure, Some(reason))) => s.fail_with_reason(&claim, failure, &reason, now_ms()),
        Err((failure, None)) => s.fail(&claim, failure, now_ms()),
    })
    .await
}

async fn settle_claim(store: Store, claimed: ApiResult<Option<model::Claim>>) {
    match claimed {
        Ok(Some(claim)) if claim.node.kind == NodeKind::Agent => {
            let authorized = {
                let held = claim.clone();
                db(store.clone(), move |s| {
                    let now = now_ms();
                    if let Some(id) = s.dispatch_to_reconcile(&held, now)? {
                        let reason = reddington::dispatch_receipts::reconciliation_reason(&id);
                        s.fail_with_reason(&held, Failure::Stopped, &reason, now)?;
                        return Ok(false);
                    }
                    s.authorize_agent_dispatch(held.run_id, &held.node.id)?;
                    Ok(true)
                })
                .await
            };
            if matches!(authorized, Ok(false)) {
                return;
            }
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let prepared = {
                let run_id = claim.run_id;
                let node = claim.node.clone();
                let input = claim.input.clone();
                db(store.clone(), move |s| {
                    let view = s.run(run_id)?;
                    let workflow =
                        WorkflowStore::revision(s, &view.workflow_id, Some(view.revision))?
                            .workflow;
                    s.prepare_agent_dispatch_for_run(run_id, &workflow, &node, &input)
                })
                .await
            };
            let started = now_ms();
            let outcome = match prepared {
                Ok(mut dispatch) => {
                    let tooling = {
                        let run_id = claim.run_id;
                        match db(store.clone(), move |s| Ok(s.run(run_id)?.workflow_id)).await {
                            Ok(workflow_id) => {
                                agent_runtime::prepare(
                                    store.clone(),
                                    workflow_id,
                                    run_id,
                                    &claim.node,
                                    &mut dispatch,
                                )
                                .await
                            }
                            Err(_) => None,
                        }
                    };
                    let mut used_fallback = false;
                    // Set when no provider of this agent can be called at all, and the
                    // reply is the built-in placeholder instead of a model's answer.
                    let mut simulated = false;
                    let reply = if reddington::agent_profiles::can_dispatch(&dispatch.provider) {
                        match reddington::workflow_model::dispatch(
                            &reddington::agent_profiles::dispatch_request(&dispatch, false),
                        )
                        .await
                        {
                            Ok(text) => Ok(text),
                            Err(_)
                                if dispatch
                                    .fallback
                                    .as_ref()
                                    .is_some_and(reddington::agent_profiles::can_dispatch) =>
                            {
                                used_fallback = true;
                                reddington::workflow_model::dispatch(
                                    &reddington::agent_profiles::dispatch_request(&dispatch, true),
                                )
                                .await
                            }
                            // A model that was asked and failed is a failed step, to be
                            // retried or routed, never an invented answer.
                            Err(failure) => Err(failure),
                        }
                    } else if dispatch
                        .fallback
                        .as_ref()
                        .is_some_and(reddington::agent_profiles::can_dispatch)
                    {
                        used_fallback = true;
                        reddington::workflow_model::dispatch(
                            &reddington::agent_profiles::dispatch_request(&dispatch, true),
                        )
                        .await
                    } else {
                        simulated = true;
                        Ok(reddington::sqlite::SqliteStore::local_agent_reply(
                            &dispatch.route,
                            &claim.input,
                        ))
                    };
                    // Tool loop: run what the model asks for until it answers in prose.
                    let (reply, tool_calls) = match (reply, &tooling) {
                        (Ok(first), Some(context)) => {
                            let fallback = used_fallback;
                            let dispatch_ref = &dispatch;
                            let (answer, calls) = Box::pin(agent_runtime::run(
                                &store,
                                &claim,
                                context,
                                &dispatch.prompt,
                                first,
                                |transcript| async move {
                                    let mut request = reddington::agent_profiles::dispatch_request(
                                        dispatch_ref,
                                        fallback,
                                    );
                                    request.prompt = transcript;
                                    reddington::workflow_model::dispatch(&request).await
                                },
                            ))
                            .await;
                            match answer {
                                Ok(answer) => (Ok(answer), calls),
                                Err(stop) => {
                                    let route = dispatch.route.clone();
                                    let prompt = dispatch.prompt.clone();
                                    let failed_claim = claim.clone();
                                    let duration = now_ms().saturating_sub(started);
                                    let settled = db(store.clone(), move |s| {
                                        // Fence the failure with the claim's lease before
                                        // recording any diagnostic tool history.
                                        s.fail_with_reason(
                                            &failed_claim,
                                            stop.cause,
                                            &stop.reason,
                                            now_ms(),
                                        )?;
                                        let _ = s.record_agent_node_steps(
                                            reddington::run_agent_steps::AgentNodeTrace {
                                                run_id: failed_claim.run_id,
                                                node: &failed_claim.node,
                                                route: &route,
                                                prompt: &prompt,
                                                reply: &stop.reason,
                                                duration_ms: duration,
                                                status: "error",
                                                now: now_ms(),
                                                tool_calls: &calls,
                                            },
                                        );
                                        Ok(())
                                    })
                                    .await;
                                    if settled.is_err() {
                                        eprintln!(
                                            "worker could not settle an incomplete agent tool loop"
                                        );
                                        tokio::time::sleep(Duration::from_millis(250)).await;
                                    }
                                    return;
                                }
                            }
                        }
                        (reply, _) => (reply, Vec::new()),
                    };
                    match reply {
                        Ok(text) => {
                            let repaired =
                                repair_schema_reply(store.clone(), &claim.node, text).await;
                            let route = dispatch.route.clone();
                            let prompt = dispatch.prompt.clone();
                            let node = claim.node.clone();
                            let input = claim.input.clone();
                            let run_id = claim.run_id;
                            let duration = now_ms().saturating_sub(started);
                            db(store.clone(), move |s| {
                                let mut output = s.apply_agent_reply(
                                    &node,
                                    input,
                                    &route,
                                    &repaired,
                                    used_fallback,
                                )?;
                                if simulated {
                                    // Whatever reads this output can tell it from a model's answer.
                                    output
                                        .insert("simulated".into(), serde_json::Value::Bool(true));
                                }
                                let workflow = {
                                    let view = s.run(run_id)?;
                                    WorkflowStore::revision(
                                        s,
                                        &view.workflow_id,
                                        Some(view.revision),
                                    )?
                                    .workflow
                                };
                                let depth = reddington::agent_profiles::guard_delegation(
                                    &workflow,
                                    &node,
                                    route.max_depth,
                                )
                                .unwrap_or(1);
                                s.record_delegation_trace(
                                    reddington::agent_profiles::TraceWrite {
                                        run_id,
                                        node_id: &node.id,
                                        route: &route,
                                        status: "succeeded",
                                        depth,
                                        duration_ms: Some(duration),
                                        summary: Some(&repaired),
                                        output: Some(&output),
                                        now: now_ms(),
                                    },
                                )?;
                                if let Ok(steps) = s.record_agent_node_steps(
                                    reddington::run_agent_steps::AgentNodeTrace {
                                        run_id,
                                        node: &node,
                                        route: &route,
                                        prompt: &prompt,
                                        reply: &repaired,
                                        duration_ms: duration,
                                        status: "ok",
                                        now: now_ms(),
                                        tool_calls: &tool_calls,
                                    },
                                ) {
                                    let _ = reddington::sqlite::SqliteStore::attach_agent_steps(
                                        &mut output,
                                        &steps,
                                    );
                                }
                                Ok(output)
                            })
                            .await
                            .map_err(|_| Failure::InvalidOutput)
                        }
                        Err(failure) => Err(failure),
                    }
                }
                Err(_) => Err(Failure::InvalidOutput),
            };
            let finished = db(store.clone(), move |s| match outcome {
                Ok(output) => s.finish(&claim, &output, now_ms()),
                Err(failure) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle an agent step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Crew => {
            if reddington::workflow_pin::is_pinned(&claim.node) {
                let finished = db(store.clone(), move |s| {
                    let output = reddington::workflow_pin::pinned_payload(&claim.node)?;
                    s.finish(&claim, &output, now_ms())
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a pinned crew step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let crew_started = now_ms();
            let outcome = run_crew_claim(store.clone(), &claim).await;
            let finished = db(store.clone(), move |s| match outcome {
                Ok((binding, transcript, members_ran, final_output, task)) => {
                    let duration = now_ms().saturating_sub(crew_started);
                    let _ = s.record_crew_node_steps(reddington::run_agent_steps::CrewNodeTrace {
                        run_id: claim.run_id,
                        node: &claim.node,
                        task: &task,
                        transcript: &transcript,
                        final_output: &final_output,
                        duration_ms: duration,
                        now: now_ms(),
                    });
                    s.finish_crew(
                        &claim,
                        &binding,
                        transcript,
                        members_ran,
                        &final_output,
                        now_ms(),
                    )
                }
                Err(failure) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a crew step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Router => {
            if reddington::workflow_pin::is_pinned(&claim.node) {
                let finished = db(store.clone(), move |s| {
                    let output = reddington::workflow_pin::pinned_payload(&claim.node)?;
                    s.finish(&claim, &output, now_ms())
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a pinned router step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let outcome = run_router_claim(store.clone(), &claim).await;
            let outcome = match outcome {
                Ok((binding, routed_to, attempts, output)) => {
                    let repaired = repair_schema_reply(store.clone(), &claim.node, output).await;
                    Ok((binding, routed_to, attempts, repaired))
                }
                Err(failure) => Err(failure),
            };
            let finished = db(store.clone(), move |s| match outcome {
                Ok((binding, routed_to, attempts, output)) => {
                    s.finish_router(&claim, &binding, &routed_to, attempts, &output, now_ms())
                }
                Err(failure) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a router step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Knowledge => {
            let finished = db(store.clone(), move |s| {
                s.execute_knowledge_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a knowledge step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Transform => {
            let finished = db(store.clone(), move |s| {
                s.execute_transform_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a transform step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Code => {
            // The script runs with the store free: it can take seconds, and
            // the store is one lock that every request and worker waits on.
            let finished = if reddington::workflow_pin::is_pinned(&claim.node) {
                db(store.clone(), move |s| {
                    s.execute_code_claim(&claim, now_ms())
                })
                .await
            } else {
                let prepared = {
                    let claim = claim.clone();
                    db(store.clone(), move |s| s.prepare_code_claim(&claim)).await
                };
                match prepared {
                    Ok(job) => {
                        let input = claim.input.clone();
                        let outcome = tokio::task::spawn_blocking(move || job.run(&input))
                            .await
                            .ok();
                        db(store.clone(), move |s| {
                            s.settle_code_claim(&claim, outcome, now_ms())
                        })
                        .await
                    }
                    Err(error) => {
                        db(store.clone(), move |s| {
                            s.settle_code_claim(&claim, Some(Err(error.0)), now_ms())
                        })
                        .await
                    }
                }
            };
            if finished.is_err() {
                eprintln!("worker could not settle a code step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Guardrail => {
            let finished = db(store.clone(), move |s| {
                s.execute_guardrail_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a guardrail step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Media => {
            let finished = db(store.clone(), move |s| {
                s.execute_media_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a media step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Cache => {
            let finished = db(store.clone(), move |s| {
                s.execute_cache_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a cache step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::DataTable => {
            let finished = db(store.clone(), move |s| {
                s.execute_data_table_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a data_table step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::WebExtract => {
            if reddington::workflow_pin::is_pinned(&claim.node) {
                let finished = db(store.clone(), move |s| {
                    let output = reddington::workflow_pin::pinned_payload(&claim.node)?;
                    s.finish(&claim, &output, now_ms())
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a pinned web_extract step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let prepared = {
                let run_id = claim.run_id;
                let node = claim.node.clone();
                let input = claim.input.clone();
                db(store.clone(), move |s| {
                    s.prepare_web_extract_for_run(run_id, &node, &input)
                })
                .await
            };
            match prepared {
                Ok(request) => match reddington::workflow_web_extract::dispatch(&request).await {
                    Ok(extracted) => {
                        let finished = db(store.clone(), move |s| {
                            s.settle_web_extract_prepared_claim(
                                &claim,
                                &request,
                                &extracted,
                                now_ms(),
                            )
                        })
                        .await;
                        if finished.is_err() {
                            eprintln!("worker could not settle a web_extract step");
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                    Err(failure) => {
                        let finished =
                            db(store.clone(), move |s| s.fail(&claim, failure, now_ms())).await;
                        if finished.is_err() {
                            eprintln!("worker could not fail a web_extract step");
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                },
                Err(_) => {
                    let finished = db(store.clone(), move |s| {
                        s.fail(&claim, Failure::InvalidOutput, now_ms())
                    })
                    .await;
                    if finished.is_err() {
                        eprintln!("worker could not fail a web_extract prepare");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Notify => {
            if reddington::workflow_pin::is_pinned(&claim.node) {
                let finished = db(store.clone(), move |s| {
                    s.execute_notify_claim(&claim, now_ms())
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a pinned notify step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let prepared = {
                let claim_for_prepare = claim.clone();
                db(store.clone(), move |s| {
                    s.prepare_notify_claim_result(&claim_for_prepare)
                })
                .await
            };
            match prepared {
                Ok(Ok(prepared)) if !prepared.live => {
                    let finished = db(store.clone(), move |s| {
                        s.execute_notify_claim(&claim, now_ms())
                    })
                    .await;
                    if finished.is_err() {
                        eprintln!("worker could not settle a notify step");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                Ok(Ok(prepared)) if prepared.email.is_some() => {
                    if settle_email_step(&store, claim, prepared).await.is_err() {
                        eprintln!("worker could not settle an email notify step");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                Ok(Ok(prepared)) => {
                    let dispatched = reddington::workflow_notify::dispatch_live(&prepared).await;
                    let finished = db(store.clone(), move |s| {
                        let view = s.run(claim.run_id)?;
                        let workspace_id = s.workspace_for_workflow(&view.workflow_id)?;
                        match dispatched {
                            Ok(code) if (200..300).contains(&code) => {
                                let output = s.settle_notify(
                                    &workspace_id,
                                    claim.run_id,
                                    &claim.node.id,
                                    &prepared,
                                    Some(code),
                                    None,
                                    &claim.input,
                                )?;
                                s.finish(&claim, &output, now_ms())
                            }
                            Ok(code) => s.fail_notify_claim(
                                &claim,
                                Some(&prepared),
                                format!("notify HTTP dispatch returned status {code}"),
                                now_ms(),
                            ),
                            Err(error) => {
                                s.fail_notify_claim(&claim, Some(&prepared), error, now_ms())
                            }
                        }
                    })
                    .await;
                    if finished.is_err() {
                        eprintln!("worker could not settle a live notify step");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                Ok(Err(message)) => {
                    let finished = db(store.clone(), move |s| {
                        s.fail_notify_claim(&claim, None, message, now_ms())
                    })
                    .await;
                    if finished.is_err() {
                        eprintln!("worker could not fail a notify step");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
                Err(_) => {
                    let finished = db(store.clone(), move |s| {
                        s.fail_notify_claim(
                            &claim,
                            None,
                            "notify node could not be prepared".into(),
                            now_ms(),
                        )
                    })
                    .await;
                    if finished.is_err() {
                        eprintln!("worker could not fail a notify step");
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                }
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Loop => {
            if reddington::workflow_pin::is_pinned(&claim.node) {
                let finished = db(store.clone(), move |s| {
                    let output = reddington::workflow_pin::pinned_payload(&claim.node)?;
                    s.finish(&claim, &output, now_ms())
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a pinned loop step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let action = claim
                .node
                .loop_node
                .as_ref()
                .map(|binding| binding.action_kind);
            if matches!(
                action,
                Some(
                    reddington::workflow_loop::LoopActionKind::Llm
                        | reddington::workflow_loop::LoopActionKind::Router
                )
            ) {
                let authorized = {
                    let run_id = claim.run_id;
                    let node_id = claim.node.id.clone();
                    db(store.clone(), move |s| {
                        s.authorize_llm_dispatch(run_id, &node_id)
                    })
                    .await
                };
                if authorized.is_err() {
                    let claim_for_fail = claim.clone();
                    let _ = db(store.clone(), move |s| {
                        s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                    })
                    .await;
                    return;
                }
                let outcome = run_loop_provider_claim(store.clone(), &claim).await;
                let finished = db(store.clone(), move |s| match outcome {
                    Ok(output) => {
                        s.record_loop_progress(claim.run_id, &claim.node.id, &output, now_ms())?;
                        s.finish(&claim, &output, now_ms())
                    }
                    Err(failure) => s.fail(&claim, failure, now_ms()),
                })
                .await;
                if finished.is_err() {
                    eprintln!("worker could not settle a loop step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            } else {
                // As for a code step: the iterations run with the store free.
                let prepared = {
                    let claim = claim.clone();
                    db(store.clone(), move |s| s.prepare_loop_claim(&claim)).await
                };
                let finished = match prepared {
                    Ok(job) => {
                        let input = claim.input.clone();
                        let outcome = tokio::task::spawn_blocking(move || job.run(&input))
                            .await
                            .ok();
                        db(store.clone(), move |s| {
                            s.settle_loop_claim(&claim, outcome, now_ms())
                        })
                        .await
                    }
                    Err(error) => Err(error),
                };
                if finished.is_err() {
                    eprintln!("worker could not settle a loop step");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Http => {
            if claim.item_mode {
                if settle_http_items(store.clone(), claim).await.is_err() {
                    eprintln!("worker could not settle an HTTP item batch");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                return;
            }
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let prepared = {
                let run_id = claim.run_id;
                let node = claim.node.clone();
                let input = claim.input.clone();
                db(store.clone(), move |s| {
                    let view = s.run(run_id)?;
                    let scope = node
                        .http
                        .as_ref()
                        .filter(|binding| binding.method.mutating())
                        .map(|_| s.workflow_workspace_id(&view.workflow_id))
                        .transpose()?;
                    let request = s.prepare_http_for_run(run_id, &node, &input)?;
                    // Where a response kept as a file will go is settled
                    // before the request leaves.
                    let workspace = s.response_file_workspace(&view.workflow_id, &request)?;
                    Ok((request, workspace, scope))
                })
                .await
            };
            // A failure whose cause is the response itself carries its reason.
            let pagination = claim
                .node
                .http
                .as_ref()
                .and_then(|http| http.pagination.clone());
            // `Ok(None)`: the step was settled where its file was stored, or
            // is no longer this worker's to settle.
            let outcome = match (prepared, pagination) {
                // Page after page, each sent as one request is.
                (Ok((request, _, scope)), Some(pagination)) => {
                    let budget = reddington::http_pagination::items_budget(&claim.input);
                    let mut position = 0;
                    let store_ref = &store;
                    let held = &claim;
                    let workspace = scope.as_deref();
                    match reddington::http_pagination::read_pages(
                        &request,
                        &pagination,
                        budget,
                        |page| {
                            position += 1;
                            let current = position;
                            async move {
                                dispatch_http_page(store_ref, held, &page, workspace, current).await
                            }
                        },
                    )
                    .await
                    {
                        Ok(paged) => {
                            reddington::http_pagination::apply_pages(claim.input.clone(), paged)
                                .map(Some)
                                .map_err(|error| (Failure::InvalidOutput, Some(error.to_string())))
                        }
                        Err(failure) => Err(failure),
                    }
                }
                (Ok((request, workspace, scope)), None) => {
                    match dispatch_http_page(&store, &claim, &request, scope.as_deref(), 1).await {
                        Ok(response) => match response.saved.clone() {
                            // A response kept as a file is stored and its
                            // step settled in one database call: a step
                            // that was cancelled or lost its lease while
                            // the request was out stores nothing, and a
                            // file whose step cannot be finished is taken
                            // back.
                            Some(saved) => {
                                let held = claim.clone();
                                let settled = db(store.clone(), move |s| {
                                    s.settle_kept_response(
                                        &held,
                                        &request,
                                        &saved,
                                        workspace.as_deref(),
                                        response,
                                        now_ms(),
                                    )
                                })
                                .await;
                                match settled {
                                    Ok(()) => Ok(None),
                                    Err(error) if matches!(error.0, model::Error::StaleLease) => {
                                        Ok(None)
                                    }
                                    Err(error) => Err((
                                        Failure::InvalidOutput,
                                        reddington::workflow_http::preparing_reason(&error.0),
                                    )),
                                }
                            }
                            None => reddington::workflow_http::apply_kept_response(
                                claim.input.clone(),
                                response,
                                None,
                            )
                            .map(Some)
                            .map_err(|error| (Failure::InvalidOutput, Some(error.to_string()))),
                        },
                        Err((failure, reason)) => Err((failure, reason.map(str::to_owned))),
                    }
                }
                // A form whose file is not in the workspace says so.
                (Err(error), _) => Err((
                    Failure::InvalidOutput,
                    reddington::workflow_http::preparing_reason(&error.0),
                )),
            };
            let finished = db(store.clone(), move |s| match outcome {
                Ok(None) => Ok(()),
                Ok(Some(output)) => s.finish(&claim, &output, now_ms()),
                Err((failure, Some(reason))) => {
                    s.fail_with_reason(&claim, failure, &reason, now_ms())
                }
                Err((failure, None)) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle an HTTP step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Memory => {
            let finished = db(store.clone(), move |s| {
                s.execute_memory_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a memory step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Checkpoint => {
            let finished = db(store.clone(), move |s| {
                s.execute_checkpoint_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a checkpoint step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Subworkflow => {
            let finished = db(store.clone(), move |s| {
                s.execute_subworkflow_claim(&claim, now_ms())
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a subworkflow step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::McpTool => {
            use reddington::dispatch_receipts::{
                EffectAdmission, EffectOrigin, reconciliation_reason,
            };
            let prepared = {
                let claim = claim.clone();
                db(store.clone(), move |s| {
                    s.prepare_mcp_tool_claim(&claim, now_ms())
                })
                .await
            };
            let finished = match prepared {
                Ok(Some((output, call, fail_on_error))) => {
                    let receipt = if call.tool.is_some()
                        && reddington::workflow_mcp_tool::check_transport(&call).is_ok()
                    {
                        let held = claim.clone();
                        match db(store.clone(), move |s| {
                            s.begin_dispatch(&held, EffectOrigin::Workflow, now_ms())
                        })
                        .await
                        {
                            Ok(EffectAdmission::Dispatch(id)) => Some(id),
                            Ok(EffectAdmission::Reconcile(id)) => {
                                let reason = reconciliation_reason(&id);
                                let _ = db(store.clone(), move |s| {
                                    s.fail_with_reason(&claim, Failure::Stopped, &reason, now_ms())
                                })
                                .await;
                                return;
                            }
                            Err(error) => {
                                if !matches!(error.0, model::Error::StaleLease) {
                                    eprintln!("worker could not record an MCP dispatch");
                                    tokio::time::sleep(Duration::from_millis(250)).await;
                                }
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    let reply = reddington::workflow_mcp_tool::dispatch(&call).await;
                    db(store.clone(), move |s| {
                        let now = now_ms();
                        if let Some(id) = receipt {
                            s.settle_mcp_effect(&claim, &id, reply.is_ok(), now)?;
                            if reply.is_err() {
                                let reason = reconciliation_reason(&id);
                                return s.fail_with_reason(&claim, Failure::Stopped, &reason, now);
                            }
                        }
                        match reply.and_then(|reply| {
                            reddington::workflow_mcp_tool::apply_reply(
                                output,
                                &call,
                                &reply,
                                fail_on_error,
                            )
                        }) {
                            Ok(output) if reddington::model::validate_payload(&output).is_ok() => {
                                s.finish(&claim, &output, now)
                            }
                            Ok(_) => s.fail(&claim, Failure::InvalidOutput, now),
                            Err(failure) => {
                                // Peer-provided text stays out of the log.
                                eprintln!(
                                    "mcp_tool step {} failed: {}",
                                    claim.node.id, failure.kind
                                );
                                s.fail(&claim, failure.failure(), now)
                            }
                        }
                    })
                    .await
                }
                Ok(None) => Ok(()),
                Err(error) => Err(error),
            };
            if finished.is_err() {
                eprintln!("worker could not settle an MCP tool step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Compare => {
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let prepared = {
                let run_id = claim.run_id;
                let node = claim.node.clone();
                let input = claim.input.clone();
                db(store.clone(), move |s| {
                    let view = s.run(run_id)?;
                    let workflow =
                        WorkflowStore::revision(s, &view.workflow_id, Some(view.revision))?
                            .workflow;
                    s.prepare_compare_for_run(run_id, &workflow, &node, &input)
                })
                .await
            };
            let outcome = match prepared {
                Ok((binding, _prompt, candidates)) => {
                    let mut outcomes = Vec::new();
                    for candidate in &candidates {
                        outcomes.push(
                            reddington::workflow_compare::dispatch_candidate(
                                candidate,
                                &claim.input,
                            )
                            .await,
                        );
                    }
                    match reddington::workflow_compare::apply_strategy(
                        &claim.node,
                        &claim.input,
                        &binding,
                        outcomes,
                    ) {
                        Ok((output, results)) => {
                            let run_id = claim.run_id;
                            let node_id = claim.node.id.clone();
                            let persisted = db(store.clone(), move |s| {
                                s.persist_compare_results(run_id, &node_id, &results)
                            })
                            .await;
                            if persisted.is_err() {
                                Err(Failure::InvalidOutput)
                            } else {
                                Ok(output)
                            }
                        }
                        Err(_) => Err(Failure::InvalidOutput),
                    }
                }
                Err(_) => Err(Failure::InvalidOutput),
            };
            let finished = db(store.clone(), move |s| match outcome {
                Ok(output) => s.finish(&claim, &output, now_ms()),
                Err(failure) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a compare step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) if claim.node.kind == NodeKind::Llm => {
            let authorized = {
                let run_id = claim.run_id;
                let node_id = claim.node.id.clone();
                db(store.clone(), move |s| {
                    s.authorize_llm_dispatch(run_id, &node_id)
                })
                .await
            };
            if authorized.is_err() {
                let claim_for_fail = claim.clone();
                let _ = db(store.clone(), move |s| {
                    s.fail(&claim_for_fail, Failure::InvalidOutput, now_ms())
                })
                .await;
                return;
            }
            let prepared = {
                let run_id = claim.run_id;
                let node = claim.node.clone();
                let input = claim.input.clone();
                db(store.clone(), move |s| {
                    reddington::workflow_model::prepare_run(s, &node, &input, run_id)
                })
                .await
            };
            let outcome = match prepared {
                Ok(request) => {
                    let (run_id, node_id) = (claim.run_id, claim.node.id.clone());
                    let epoch = claim.epoch;
                    let streamed = reddington::workflow_model::dispatch_stream(
                        &request,
                        |delta| token_streams::publish_run(run_id, &node_id, epoch, delta),
                        token_streams::run_cancelled(store.clone(), run_id),
                    )
                    .await;
                    match streamed {
                        Ok(reddington::workflow_model::StreamEnd::Completed(text)) => {
                            let repaired =
                                repair_schema_reply(store.clone(), &claim.node, text).await;
                            reddington::workflow_model::apply_reply(
                                &claim.node,
                                claim.input.clone(),
                                &repaired,
                            )
                            .map_err(|_| Failure::InvalidOutput)
                        }
                        // The run was cancelled or closed; its steps are already settled.
                        Ok(reddington::workflow_model::StreamEnd::Cancelled(_)) => return,
                        Err(failure) => Err(failure),
                    }
                }
                Err(_) => Err(Failure::InvalidOutput),
            };
            let finished = db(store.clone(), move |s| match outcome {
                Ok(output) => s.finish(&claim, &output, now_ms()),
                Err(failure) => s.fail(&claim, failure, now_ms()),
            })
            .await;
            if finished.is_err() {
                eprintln!("worker could not settle a model step");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(Some(claim)) => {
            if db(store.clone(), move |s| {
                finish_claim(s, &PureExecutor, &claim, now_ms)
            })
            .await
            .is_err()
            {
                eprintln!("worker could not advance the queue");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        Ok(None) => tokio::time::sleep(Duration::from_millis(35)).await,
        Err(_) => {
            eprintln!("worker could not advance the queue");
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

/// A live `email` notify step. A step can be run more than once (the node's
/// retries, a worker that stopped), and a message that may be with the mail
/// server must not leave again because of that: the step reads its receipt
/// before it sends, and writes how the attempt ended before it settles.
async fn settle_email_step(
    store: &Store,
    claim: model::Claim,
    prepared: reddington::workflow_notify::PreparedNotify,
) -> ApiResult<()> {
    use reddington::notify_email::{Delivery, deliver, message_id};
    use reddington::notify_receipts::{Before, Outcome};
    let Some(envelope) = prepared.email.clone() else {
        return Ok(());
    };
    let id = message_id(claim.run_id, &claim.node.id, &envelope, &prepared.message);
    let before = {
        let (claim, id) = (claim.clone(), id.clone());
        db(store.clone(), move |s| {
            let view = s.run(claim.run_id)?;
            match s.begin_email_delivery(&claim, &view.workflow_id, &id, now_ms()) {
                // No longer this worker's step: whoever has it now decides.
                Err(model::Error::StaleLease) => Ok(None),
                before => before.map(Some),
            }
        })
        .await?
    };
    let Some(before) = before else {
        return Ok(());
    };
    let delivery = match before {
        Before::Send => Some(deliver(&envelope, &prepared.message, Some(&id)).await),
        Before::SentEarlier | Before::Unconfirmed(_) => None,
    };
    db(store.clone(), move |s| {
        let now = now_ms();
        match (before, delivery) {
            (Before::SentEarlier, _) => s.finish_sent_notify(&claim, &prepared, 250, now),
            (Before::Unconfirmed(earlier), _) => s.stop_notify_claim(
                &claim,
                &prepared,
                format!(
                    "notify email: an earlier attempt wrote the message to the mail server and no verdict is known: it may have been delivered and is not sent again (Message-ID {earlier})"
                ),
                now,
            ),
            (Before::Send, Some(Delivery::Sent(code))) => {
                s.settle_email_delivery(&claim, Outcome::Sent, now)?;
                s.finish_sent_notify(&claim, &prepared, code, now)
            }
            (Before::Send, Some(Delivery::Refused(why))) => {
                s.settle_email_delivery(&claim, Outcome::Refused, now)?;
                s.fail_notify_claim(&claim, Some(&prepared), why, now)
            }
            (Before::Send, Some(Delivery::Unknown(why))) => {
                s.settle_email_delivery(&claim, Outcome::Unknown, now)?;
                s.stop_notify_claim(&claim, &prepared, format!("{why} (Message-ID {id})"), now)
            }
            // Not reached: a step that was told to send has a delivery.
            (Before::Send, None) => Ok(()),
        }
    })
    .await
}

async fn repair_schema_reply(store: Store, node: &model::Node, reply: String) -> String {
    let mut probe = model::Payload::new();
    probe.insert("reply".into(), json!(reply.clone()));
    if node.kind == NodeKind::Llm
        && let Some(binding) = &node.model
    {
        probe.insert(binding.output_key().to_owned(), json!(reply.clone()));
    }
    if node.kind == NodeKind::Agent
        && let Some(binding) = &node.agent
    {
        probe.insert(binding.output_key().to_owned(), json!(reply.clone()));
    }
    if reddington::workflow_output_schema::attach(node, &mut probe).is_err() {
        return reply;
    }
    if !reddington::workflow_output_schema::needs_repair(node, &probe) {
        return reply;
    }
    let prompt = reddington::workflow_output_schema::repair_prompt(node, &probe);
    let provider_id = node
        .model
        .as_ref()
        .map(|binding| binding.provider_id.clone())
        .or_else(|| {
            node.agent
                .as_ref()
                .and_then(|binding| binding.provider_id.clone())
        })
        .or_else(|| {
            node.router
                .as_ref()
                .and_then(|binding| binding.provider_chain.first().cloned())
        })
        .unwrap_or_else(|| "llama-local".into());
    let prepared = {
        let provider_id = provider_id.clone();
        let prompt = prompt.clone();
        db(store, move |s| {
            let provider = s.model_provider(&provider_id)?;
            Ok(reddington::workflow_model::DispatchRequest {
                system_prompt: None,
                model_id: provider.model_id.clone(),
                provider,
                prompt,
                skill_markdown: None,
                images: Vec::new(),
            })
        })
        .await
    };
    match prepared {
        Ok(request) => reddington::workflow_model::dispatch(&request)
            .await
            .unwrap_or(reply),
        Err(_) => reply,
    }
}

async fn run_loop_provider_claim(
    store: Store,
    claim: &model::Claim,
) -> std::result::Result<model::Payload, Failure> {
    let prepared = {
        let node = claim.node.clone();
        let input = claim.input.clone();
        let run_id = claim.run_id;
        db(store.clone(), move |s| {
            let binding = node
                .loop_node
                .clone()
                .ok_or_else(|| model::Error::Invalid("loop nodes require a loop binding".into()))?;
            binding.validate()?;
            let vars = s.vars_for_run(run_id)?;
            let items = reddington::workflow_loop::resolve_items(&binding, &input)?;
            Ok((binding, vars, items))
        })
        .await
        .map_err(|_| Failure::InvalidOutput)?
    };
    let (binding, vars, items) = prepared;
    let items_total = items.len();
    let cap = binding.max_iterations() as usize;
    let truncated = items_total > cap;
    let slice: Vec<_> = items.into_iter().take(cap).collect();
    let total = slice.len();
    let mut results = Vec::new();
    // A parallel loop asks for several items at once, a few at a time; the
    // results keep the order of the items. It used to ask one by one and
    // report itself parallel.
    let width = match binding.mode {
        reddington::workflow_loop::LoopMode::Parallel => LOOP_PARALLEL,
        reddington::workflow_loop::LoopMode::Sequential => 1,
    };
    use futures_util::StreamExt as _;
    let jobs: Vec<_> = slice
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let payload =
                reddington::workflow_loop::item_payload(&binding, &claim.input, item, index, total);
            loop_item_job(store.clone(), &binding, &vars, payload, index)
        })
        .collect();
    let mut outcomes = futures_util::stream::iter(jobs).buffered(width);
    while let Some((index, outcome, duration_ms)) = outcomes.next().await {
        match outcome {
            Ok(output) => results.push(reddington::workflow_loop::LoopItemResult {
                index,
                status: "ok".into(),
                output,
                error: None,
                duration_ms,
            }),
            Err(error) => {
                results.push(reddington::workflow_loop::LoopItemResult {
                    index,
                    status: "error".into(),
                    output: serde_json::Value::Null,
                    error: Some(error),
                    duration_ms,
                });
                if !binding.continue_on_error {
                    return Err(Failure::InvalidOutput);
                }
            }
        }
        let preview = format!("loop item {index}");
        let run_id = claim.run_id;
        let node_id = claim.node.id.clone();
        let _ = db(store.clone(), move |s| {
            s.record_loop_progress(
                run_id,
                &node_id,
                &{
                    let mut payload = model::Payload::new();
                    payload.insert("processed".into(), json!(index + 1));
                    payload
                },
                now_ms(),
            )
        })
        .await;
        let _ = preview;
    }
    drop(outcomes);
    reddington::workflow_loop::finish_provider_loop(
        &claim.input,
        &binding,
        items_total,
        truncated,
        results,
    )
    .map_err(|_| Failure::InvalidOutput)
}

/// How many items a parallel loop over model calls has in flight at once.
const LOOP_PARALLEL: usize = 4;

type LoopItemOutcome = (usize, std::result::Result<serde_json::Value, String>, u64);

/// One item of a loop over model calls: its place, what it gave and how long it took.
fn loop_item_job<'a>(
    store: Store,
    binding: &'a reddington::workflow_loop::LoopBinding,
    vars: &'a std::collections::BTreeMap<String, String>,
    payload: model::Payload,
    index: usize,
) -> std::pin::Pin<Box<dyn Future<Output = LoopItemOutcome> + Send + 'a>> {
    Box::pin(async move {
        let started = std::time::Instant::now();
        let outcome = dispatch_loop_item(store, binding, vars, &payload).await;
        (index, outcome, started.elapsed().as_millis() as u64)
    })
}

async fn dispatch_loop_item(
    store: Store,
    binding: &reddington::workflow_loop::LoopBinding,
    vars: &std::collections::BTreeMap<String, String>,
    payload: &model::Payload,
) -> std::result::Result<serde_json::Value, String> {
    match binding.action_kind {
        reddington::workflow_loop::LoopActionKind::Llm => {
            let provider_id = binding
                .provider_id
                .clone()
                .ok_or_else(|| "loop llm actions require a provider_id".to_string())?;
            let prompt_template = binding.prompt.clone().unwrap_or_else(|| "{{item}}".into());
            let prompt = reddington::workflow_loop::interpolate_loop(
                &prompt_template,
                vars,
                payload,
                binding.item_var(),
            )
            .map_err(|error| error.to_string())?;
            let request = {
                let provider_id = provider_id.clone();
                let prompt = prompt.clone();
                db(store, move |s| {
                    let provider = s.model_provider(&provider_id)?;
                    Ok(reddington::workflow_model::DispatchRequest {
                        system_prompt: None,
                        model_id: provider.model_id.clone(),
                        provider,
                        prompt,
                        skill_markdown: None,
                        images: Vec::new(),
                    })
                })
                .await
                .map_err(|_| "provider is unreachable".to_string())?
            };
            let text = reddington::workflow_model::dispatch(&request)
                .await
                .map_err(|_| "provider dispatch failed".to_string())?;
            Ok(reddington::workflow_loop::parse_rendered(&text))
        }
        reddington::workflow_loop::LoopActionKind::Router => {
            let router = binding
                .router
                .clone()
                .ok_or_else(|| "loop router actions require a router binding".to_string())?;
            let prompt = reddington::workflow_loop::interpolate_loop(
                &router.prompt,
                vars,
                payload,
                binding.item_var(),
            )
            .map_err(|error| error.to_string())?;
            let mut last_error = "router exhausted every provider".to_string();
            for provider_id in &router.provider_chain {
                let request = {
                    let provider_id = provider_id.clone();
                    let prompt = prompt.clone();
                    db(store.clone(), move |s| {
                        let provider = s.model_provider(&provider_id)?;
                        Ok(reddington::workflow_model::DispatchRequest {
                            system_prompt: None,
                            model_id: provider.model_id.clone(),
                            provider,
                            prompt,
                            skill_markdown: None,
                            images: Vec::new(),
                        })
                    })
                    .await
                };
                match request {
                    Ok(request) => {
                        match reddington::workflow_router::dispatch_provider(&request).await {
                            Ok(text) => {
                                return Ok(json!({
                                    "routed_to": provider_id,
                                    "output": text,
                                }));
                            }
                            Err(error) => last_error = error,
                        }
                    }
                    Err(_) => last_error = "provider is unreachable".into(),
                }
            }
            Err(last_error)
        }
        _ => Err("loop provider dispatch requires llm or router".into()),
    }
}

async fn run_router_claim(
    store: Store,
    claim: &model::Claim,
) -> std::result::Result<
    (
        reddington::workflow_router::RouterBinding,
        String,
        Vec<reddington::workflow_router::RouterAttempt>,
        String,
    ),
    Failure,
> {
    let prepared = {
        let run_id = claim.run_id;
        let node = claim.node.clone();
        let input = claim.input.clone();
        db(store.clone(), move |s| {
            let binding = node.router.clone().ok_or_else(|| {
                model::Error::Invalid("router nodes require a router binding".into())
            })?;
            let prompt = s.router_prompt_for_run(run_id, &node, &input)?;
            let order = s.router_execution_order(&binding, &prompt)?;
            Ok((binding, prompt, order))
        })
        .await
        .map_err(|_| Failure::InvalidOutput)?
    };
    let (binding, prompt, order) = prepared;
    let mut attempts = Vec::new();
    let mut last_error = "router exhausted every provider".to_string();
    for (index, provider) in order.iter().enumerate() {
        let started = std::time::Instant::now();
        let prepared = {
            let node = claim.node.clone();
            let input = claim.input.clone();
            let provider_id = provider.id.clone();
            let prompt = prompt.clone();
            db(store.clone(), move |s| {
                s.prepare_router_provider(&node, &provider_id, &prompt, &input)
            })
            .await
        };
        let reply = match prepared {
            Ok(request) => reddington::workflow_router::dispatch_provider(&request).await,
            Err(_) => Err("provider is unreachable".into()),
        };
        let allow_refusal = binding.fallback_on_refusal
            && binding.strategy != reddington::workflow_router::RouterStrategy::ContentRoute;
        let (attempt, text, failover) = reddington::workflow_router::attempt_from_result(
            provider,
            started,
            reply,
            allow_refusal,
        );
        let preview = format!(
            "{} · {} · {}",
            attempt.provider_id, attempt.status, attempt.duration_ms
        );
        let run_id = claim.run_id;
        let node_id = claim.node.id.clone();
        let provider_id = provider.id.clone();
        let _ = db(store.clone(), move |s| {
            s.record_router_attempt(run_id, &node_id, &provider_id, &preview, now_ms())
        })
        .await;
        let can_failover = failover && index + 1 < order.len();
        attempts.push(attempt);
        if !failover {
            return Ok((
                binding,
                provider.id.clone(),
                attempts,
                text.unwrap_or_default(),
            ));
        }
        last_error = text.unwrap_or(last_error);
        if !can_failover {
            break;
        }
    }
    let _ = last_error;
    Err(Failure::Transient)
}

async fn run_crew_claim(
    store: Store,
    claim: &model::Claim,
) -> std::result::Result<
    (
        reddington::workflow_crew::CrewBinding,
        Vec<reddington::workflow_crew::CrewTurn>,
        Vec<String>,
        String,
        String,
    ),
    Failure,
> {
    let prepared = {
        let run_id = claim.run_id;
        let node = claim.node.clone();
        let input = claim.input.clone();
        db(store.clone(), move |s| {
            let binding = node
                .crew
                .clone()
                .ok_or_else(|| model::Error::Invalid("crew nodes require a crew binding".into()))?;
            let task = s.crew_task_for_run(run_id, &node, &input)?;
            Ok((binding, task))
        })
        .await
        .map_err(|_| Failure::InvalidOutput)?
    };
    let (binding, task) = prepared;
    let original = reddington::workflow_crew::original_input_text(&claim.input);
    let mut transcript = Vec::new();
    let mut members_ran = Vec::new();
    let mut turn = 1usize;

    async fn speak(
        store: Store,
        claim: &model::Claim,
        member: &reddington::workflow_crew::CrewMember,
        prompt: String,
        meta: (usize, u8, &str, &str),
    ) -> reddington::workflow_crew::CrewTurn {
        let (turn, round, from, to) = meta;
        let prepared = {
            let node = claim.node.clone();
            let input = claim.input.clone();
            let member = member.clone();
            db(store.clone(), move |s| {
                s.prepare_crew_member(&node, &member, &prompt, &input)
            })
            .await
        };
        let reply = match prepared {
            Ok(request) => reddington::workflow_crew::dispatch_member(&request).await,
            Err(_) => Err("provider is unreachable".into()),
        };
        let recorded =
            reddington::workflow_crew::turn_from_reply(turn, round, member, from, to, reply);
        let run_id = claim.run_id;
        let node_id = claim.node.id.clone();
        let member_id = member.id.clone();
        let preview = format!("{} → {}: {}", recorded.name, recorded.to, recorded.content);
        let _ = db(store, move |s| {
            s.record_crew_handoff(run_id, &node_id, &member_id, &preview, now_ms())
        })
        .await;
        recorded
    }

    match binding.mode {
        reddington::workflow_crew::CrewMode::Sequential => {
            let mut prior = None;
            for (index, member) in binding.members.iter().enumerate() {
                let next = binding
                    .members
                    .get(index + 1)
                    .map(|item| item.id.as_str())
                    .unwrap_or("output");
                let from = if index == 0 {
                    "input"
                } else {
                    binding.members[index - 1].id.as_str()
                };
                let prompt = reddington::workflow_crew::sequential_prompt(
                    member,
                    &task,
                    &original,
                    prior.as_deref(),
                    &transcript,
                );
                let recorded =
                    speak(store.clone(), claim, member, prompt, (turn, 0, from, next)).await;
                prior = Some(recorded.content.clone());
                members_ran.push(member.id.clone());
                transcript.push(recorded);
                turn += 1;
            }
        }
        reddington::workflow_crew::CrewMode::ParallelMerge => {
            let synth = binding.synthesizer_index();
            let mut jobs = Vec::new();
            for (index, member) in binding.members.iter().enumerate() {
                if index == synth {
                    continue;
                }
                let prompt = reddington::workflow_crew::parallel_prompt(member, &task, &original);
                jobs.push(speak(
                    store.clone(),
                    claim,
                    member,
                    prompt,
                    (turn, 0, "input", binding.members[synth].id.as_str()),
                ));
                turn += 1;
            }
            let opened = futures_util::future::join_all(jobs).await;
            for recorded in opened {
                members_ran.push(recorded.member_id.clone());
                transcript.push(recorded);
            }
            let synthesizer = &binding.members[synth];
            let prompt =
                reddington::workflow_crew::merge_prompt(synthesizer, &task, &original, &transcript);
            let recorded = speak(
                store.clone(),
                claim,
                synthesizer,
                prompt,
                (turn, 0, "members", "output"),
            )
            .await;
            members_ran.push(synthesizer.id.clone());
            transcript.push(recorded);
        }
        reddington::workflow_crew::CrewMode::Debate => {
            for (index, member) in binding.members.iter().enumerate() {
                let prompt =
                    reddington::workflow_crew::debate_open_prompt(member, &task, &original);
                let next = binding
                    .members
                    .get(index + 1)
                    .map(|item| item.id.as_str())
                    .unwrap_or("debate");
                let recorded = speak(
                    store.clone(),
                    claim,
                    member,
                    prompt,
                    (turn, 0, "input", next),
                )
                .await;
                members_ran.push(member.id.clone());
                transcript.push(recorded);
                turn += 1;
            }
            for round in 1..=binding.rounds {
                for member in &binding.members {
                    let prompt = reddington::workflow_crew::debate_critique_prompt(
                        member,
                        &task,
                        &original,
                        &transcript,
                        round,
                    );
                    let recorded = speak(
                        store.clone(),
                        claim,
                        member,
                        prompt,
                        (turn, round, member.id.as_str(), "debate"),
                    )
                    .await;
                    transcript.push(recorded);
                    turn += 1;
                }
            }
            let synth = binding.synthesizer_index();
            let synthesizer = &binding.members[synth];
            let prompt = reddington::workflow_crew::debate_synth_prompt(
                synthesizer,
                &task,
                &original,
                &transcript,
            );
            let recorded = speak(
                store.clone(),
                claim,
                synthesizer,
                prompt,
                (turn, binding.rounds, "debate", "output"),
            )
            .await;
            transcript.push(recorded);
        }
    }

    // A crew in which no member got an answer has produced nothing: the step fails,
    // to be retried or routed, instead of handing on "could not reach provider".
    if !transcript.is_empty() && transcript.iter().all(|item| item.status != "ok") {
        return Err(Failure::Transient);
    }
    let final_output = transcript
        .iter()
        .rev()
        .find(|item| item.status == "ok")
        .or_else(|| transcript.last())
        .map(|item| item.content.clone())
        .unwrap_or_else(|| "crew produced no member output".into());
    Ok((binding, transcript, members_ran, final_output, task))
}

async fn collect_memory(store: Store, period: Duration) {
    let mut ticks = tokio::time::interval(period);
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticks.tick().await;
        match db(store.clone(), |s| s.prune_expired_memory(|| Ok(now_ms()))).await {
            Ok(0) => {}
            Ok(removed) => eprintln!("memory retention removed {removed} expired notes"),
            Err(_) => eprintln!("memory retention collection failed"),
        }
        match db(store.clone(), |s| {
            s.prune_expired_memory_shares(|| Ok(now_ms()))
        })
        .await
        {
            Ok(0) => {}
            Ok(removed) => eprintln!("memory sharing removed {removed} expired grants"),
            Err(_) => eprintln!("memory sharing collection failed"),
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    reddington::metrics::mark_start();
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let path = database_path();
    let mut headless = None;
    let mut admin = None;
    let mut doctor = None;
    let worker_only = match arguments.as_slice() {
        [] => false,
        [command] if command == "worker" => true,
        [command, rest @ ..] if command == "doctor" => {
            doctor =
                Some(doctor_cli::parse(rest).unwrap_or_else(|message| doctor_cli::abort(&message)));
            false
        }
        [command, rest @ ..] if command == "run" => {
            headless = Some(run_cli::parse(rest).unwrap_or_else(|error| run_cli::abort(&error)));
            false
        }
        [command, rest @ ..] if ["export", "import", "audit"].contains(&command.as_str()) => {
            admin = Some((
                command.clone(),
                admin_cli::parse(command, rest)
                    .unwrap_or_else(|error| admin_cli::abort(command, &error)),
            ));
            false
        }
        [command, id, role, flag] if command == "auth-entry" && flag == "--write" => {
            match identity::write_member_entry(id, role) {
                Ok(written) => {
                    println!("{}", serde_json::to_string_pretty(&written)?);
                    eprintln!(
                        "Give the token to {id}; it is not stored. A running server takes the member in when an owner reloads the members (Studio > Audit)."
                    );
                    return Ok(());
                }
                Err(message) => {
                    eprintln!("reddington auth-entry <id> <owner|editor|viewer> --write: {message}");
                    std::process::exit(64);
                }
            }
        }
        [command, id, role, rest @ ..] if command == "api-key" => {
            let days = match rest {
                [write] if write == "--write" => Ok(None),
                [flag, days, write] if flag == "--days" && write == "--write" => days
                    .parse::<u64>()
                    .map(Some)
                    .map_err(|_| "--days takes a whole number".to_owned()),
                _ => Err("a key is only ever written to the sign-in file: end with --write".to_owned()),
            };
            match days.and_then(|days| identity::write_key_entry(id, role, days)) {
                Ok(written) => {
                    println!("{}", serde_json::to_string_pretty(&written)?);
                    eprintln!(
                        "The token is shown this once and is not stored. Send it as `Authorization: Bearer <token>`. A running server takes the key in when an owner reloads the members (Studio > Audit > Members)."
                    );
                    return Ok(());
                }
                Err(message) => {
                    eprintln!("reddington api-key <name> <editor|viewer> [--days N] --write: {message}");
                    std::process::exit(64);
                }
            }
        }
        [command, id, role] if command == "auth-entry" => {
            match identity::new_member_entry(id, role) {
                Ok(entry) => {
                    println!("{}", serde_json::to_string_pretty(&entry)?);
                    return Ok(());
                }
                Err(message) => {
                    eprintln!("reddington auth-entry <id> <owner|editor|viewer>: {message}");
                    std::process::exit(64);
                }
            }
        }
        [command, mode] if command == "hermes-handshake" && mode == "request" => {
            println!("{}", reddington::hermes::initialize());
            return Ok(());
        }
        [command, mode] if command == "hermes-handshake" && mode == "response" => {
            let mut frame = Vec::new();
            std::io::stdin()
                .take((reddington::hermes::MAX_ACP_FRAME + 1) as u64)
                .read_to_end(&mut frame)?;
            let capabilities = reddington::hermes::handshake(&frame)?;
            println!("{}", serde_json::to_string(&capabilities)?);
            return Ok(());
        }
        [command, destination] if command == "backup" => {
            let report = reddington::backup::create(&path, std::path::Path::new(destination))?;
            println!("{}", serde_json::to_string(&report)?);
            return Ok(());
        }
        [command, source] if command == "verify-backup" => {
            let report = reddington::backup::verify(std::path::Path::new(source))?;
            println!("{}", serde_json::to_string(&report)?);
            return Ok(());
        }
        _ => return Err("usage: reddington [worker|doctor [--json]|run --workflow FILE_OR_ID|export WORKFLOW_ID|import FILE...|audit|backup PATH|verify-backup PATH|hermes-handshake request|response]".into()),
    };
    // Before anything is read that can stop a start: the doctor reports
    // such things instead of stopping at the first.
    if let Some(json) = doctor {
        std::process::exit(doctor_cli::run(&path, json));
    }
    let address: SocketAddr = std::env::var("REDDINGTON_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:3217".into())
        .parse()?;
    if !address.ip().is_loopback() && !container_bind_allowed() {
        return Err("the local editor requires a loopback address".into());
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent)?;
    }
    // Every mode runs under the operator's sandbox settings, the headless
    // `run` included: a bad value stops the start in all of them.
    reddington::sandbox::configure()?;
    // The harness file is read once, here: nothing sent later changes what may run.
    reddington::harness::configure()?;
    let studio_database_path = path.clone();
    let mut database = SqliteStore::open(path)?;
    // A worker is named after this start, not only after its process id: in
    // a container every start is process 1, and a restarted worker must not
    // pass for the one whose leases are still to be given up.
    let boot = now_ms() & 0xff_ffff;
    let worker_id = format!("local-{}-{boot:06x}", std::process::id());
    if let Some((name, command)) = admin {
        let code = admin_cli::execute(&mut database, command)
            .unwrap_or_else(|error| admin_cli::fail(&name, &error));
        std::process::exit(code);
    }
    if let Some(options) = headless {
        // The instance's ceilings hold for a headless run as they do for the server.
        reddington::ops_guard::configure()?;
        let store = Arc::new(Mutex::new(database));
        let worker = format!("cli-{}-{boot:06x}", std::process::id());
        let code = run_cli::execute(store, options, worker)
            .await
            .unwrap_or_else(|error| run_cli::abort(&error));
        std::process::exit(code);
    }
    if worker_only {
        let store = Arc::new(Mutex::new(database));
        // The server is another process: hand it this worker's model text through the store.
        reddington::ops_guard::configure()?;
        // Each claim of a streaming node announces its attempt to the server, in the claim itself.
        store.lock().unwrap().announce_streams();
        let _relay = token_streams::start_relay(store.clone());
        println!("Reddington worker {worker_id}");
        tokio::select! {
            _ = work(store.clone(), worker_id.clone()) => {}
            _ = watch_run_time(store.clone()) => {}
            _ = shutdown_signal() => {}
        }
        // Stopping dropped the step in hand; hand over what it had streamed and its end marker.
        token_streams::drain_relay(&store, Duration::from_secs(2)).await;
        let _ = db(store, move |s| s.worker_stopped(&worker_id, now_ms())).await;
        return Ok(());
    }
    reddington::ops_guard::configure()?;
    let _harness_turn_authority = reddington::harness_turns::lock_studio(&studio_database_path)?;
    let public_hosts =
        parse_public_hosts(std::env::var("REDDINGTON_PUBLIC_HOSTS").ok().as_deref())?;
    let _ = PUBLIC_HOSTS.set(public_hosts);
    let identity = identity::Identity::load()?;
    let routine_profiles = profile_routines_supervisor::load(identity.as_deref())?;
    let workflow_scheduling = workflow_schedule_supervisor::load(identity.is_some())?;
    let webhooks = workflow_webhook_http::load(identity.is_some())?;
    let model = inference::LocalModel::load(identity.as_deref())?;
    if model.is_some() {
        let now = now_ms();
        database.recover_model_turns(now)?;
        database.recover_shared_model_turns(now)?;
    }
    if identity.is_none() && database.has_mcp_revisions()? {
        return Err("workflow v2 storage requires operator authentication".into());
    }
    let (embeddings, index_models) =
        memory_semantic_api::load(identity.as_deref(), &mut database).await?;
    let delegations = delegation_api::load(identity.as_deref())?;
    let mcp = mcp_catalog::PinnedCatalog::load(identity.is_some())?;
    let preview = mcp_preview::Preview::load(identity.is_some())?;
    let workflow_preview = mcp_workflow::Supervisor::load(identity.is_some()).await?;
    if let Some(warning) = reddington::ops_guard::open_without_sign_in(address, identity.is_some())
    {
        eprintln!("warning: {warning}");
    }
    let listener = tokio::net::TcpListener::bind(address).await?;
    let delegation_owner = delegation_api::activate(&mut database, delegations.is_some())?;
    // The port is ours, so no other server is carrying these runs out.
    database.fail_interrupted_eval_runs(now_ms())?;
    database.interrupt_harness_turns(now_ms())?;
    database.recover_harness_drafts()?;
    let store = Arc::new(Mutex::new(database));
    let worker_count = reddington::queue_workers::parse_worker_count(
        std::env::var("REDDINGTON_WORKERS").ok().as_deref(),
    )?;
    let worker_ids: Vec<String> = (1..=worker_count)
        .map(|index| match index {
            1 => worker_id.clone(),
            other => format!("{worker_id}-w{other}"),
        })
        .collect();
    let shutdown_store = store.clone();
    let workers: Vec<_> = match std::env::var("REDDINGTON_WORKER").as_deref() {
        Err(std::env::VarError::NotPresent) | Ok("local") => {
            reddington::queue_workers::set_configured(worker_count);
            worker_ids
                .iter()
                .map(|id| tokio::spawn(work(store.clone(), id.clone())))
                .collect()
        }
        Ok("external") => Vec::new(),
        _ => return Err("REDDINGTON_WORKER must be local or external".into()),
    };
    println!("Reddington http://{}", listener.local_addr()?);
    let effects: EffectPolicy = if let Some(config) = std::env::var_os("REDDINGTON_EFFECTS_POLICY")
    {
        if !cfg!(unix) {
            return Err("external effects require Unix sockets".into());
        }
        let mut bytes = Vec::new();
        std::fs::File::open(config)?
            .take(16_385)
            .read_to_end(&mut bytes)?;
        if bytes.len() > 16_384 {
            return Err("effect policy exceeds 16 KiB".into());
        }
        let policy: reddington::effects::Policy = serde_json::from_slice(&bytes)?;
        policy.validate()?;
        Some(Arc::new(policy))
    } else {
        None
    };
    let dispatcher = effects
        .clone()
        .map(|policy| tokio::spawn(dispatch_effects(store.clone(), policy)));
    let routine_worker = routine_profiles
        .map(|profiles| tokio::spawn(profile_routines_supervisor::run(store.clone(), profiles)));
    let schedule_worker =
        workflow_scheduling.then(|| tokio::spawn(workflow_schedule_supervisor::run(store.clone())));
    let workspace_routine_worker = tokio::spawn(workspace_supervisor::run(store.clone()));
    let channel_worker = tokio::spawn(channel_gateways_api::supervise(store.clone()));
    // Model text from separate `reddington worker` processes reaches canvas and chat through this.
    let token_bridge = tokio::spawn(token_streams::bridge(store.clone()));
    // Runs on a timer whether or not anything else happens: retention must not wait for activity.
    let token_janitor = tokio::spawn(token_streams::janitor(store.clone()));
    // On a timer of its own for the same reason: a run's time ceiling holds while every worker is busy.
    let run_time_watch = tokio::spawn(watch_run_time(store.clone()));
    let trigger_scheduler = studio_triggers_api::scheduler_enabled()
        .then(|| tokio::spawn(studio_triggers_api::run_scheduler(store.clone())));
    let collector = tokio::spawn(collect_memory(store.clone(), MEMORY_COLLECTION_INTERVAL));
    let indexer = embeddings.clone().map(|runtime| {
        tokio::spawn(memory_semantic_api::index(
            store.clone(),
            runtime,
            index_models,
        ))
    });
    let delegation_worker =
        delegations
            .clone()
            .zip(identity.clone())
            .map(|(profiles, identity)| {
                tokio::spawn(delegation_api::work(
                    store.clone(),
                    identity,
                    profiles,
                    delegation_owner.clone(),
                ))
            });
    let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(
        listener,
        app(
            effects,
            model,
            identity,
            mcp,
            preview,
            workflow_preview,
            webhooks,
        )
        .layer(Extension(embeddings))
        .layer(Extension(delegations))
        .with_state(store)
        .into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = stopping.send(());
    });
    let server = server.into_future();
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result,
        _ = stopped => {
            // Asked to stop: take no more work, then give requests in hand a
            // bounded time. An open event stream never ends by itself, and
            // waiting for it would leave the stop to a kill, with every lease
            // of this process still held.
            for worker in &workers {
                worker.abort();
            }
            tokio::time::timeout(SHUTDOWN_GRACE, &mut server)
                .await
                .unwrap_or(Ok(()))
        }
    };
    collector.abort();
    if let Some(trigger_scheduler) = trigger_scheduler {
        trigger_scheduler.abort();
        let _ = trigger_scheduler.await;
    }
    workspace_routine_worker.abort();
    let _ = workspace_routine_worker.await;
    channel_worker.abort();
    token_bridge.abort();
    token_janitor.abort();
    run_time_watch.abort();
    if let Some(schedule_worker) = schedule_worker {
        schedule_worker.abort();
        let _ = schedule_worker.await;
    }
    if let Some(routine_worker) = routine_worker {
        routine_worker.abort();
        let _ = routine_worker.await;
    }
    if let Some(indexer) = indexer {
        indexer.abort();
    }
    if let Some(delegation_worker) = delegation_worker {
        delegation_worker.abort();
    }
    drop(delegation_owner);
    if let Some(dispatcher) = dispatcher {
        dispatcher.abort();
    }
    if !workers.is_empty() {
        for worker in &workers {
            worker.abort();
        }
        // Release this process's leases right away instead of after a timeout.
        let _ = db(shutdown_store, move |s| {
            for id in &worker_ids {
                s.worker_stopped(id, now_ms())?;
            }
            Ok(())
        })
        .await;
    }
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_against_untrusted_host_and_origin() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "127.0.0.1:3217".parse().unwrap());
        assert!(trusted_origin(&headers));
        headers.insert("origin", "https://example.invalid".parse().unwrap());
        assert!(!trusted_origin(&headers));
        headers.insert("origin", "http://127.0.0.1:3217".parse().unwrap());
        assert!(trusted_origin(&headers));
        headers.insert("host", "example.invalid:3217".parse().unwrap());
        assert!(!trusted_origin(&headers));
    }

    #[tokio::test]
    async fn memory_collector_removes_notes_on_startup_and_later_ticks() {
        use reddington::agent::MemoryRetention;

        let store = Arc::new(Mutex::new(SqliteStore::open(":memory:").unwrap()));
        let seed = |store: &mut SqliteStore, key| {
            store
                .remember_with_retention(
                    "alpha",
                    key,
                    "fixture".into(),
                    Some(MemoryRetention::Until { expires_ms: 1 }),
                    || Ok(0),
                )
                .unwrap();
        };
        seed(&mut store.lock().unwrap(), "startup");
        let collector = tokio::spawn(collect_memory(store.clone(), Duration::from_millis(40)));
        let shared = &store;
        let check_removed = |key: &'static str| async move {
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    match shared.lock().unwrap().recall_at("alpha", key, 0) {
                        Err(Error::NotFound) => break,
                        Ok(_) => {}
                        Err(other) => panic!("{other:?}"),
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
        };
        let first = check_removed("startup").await;
        seed(&mut store.lock().unwrap(), "periodic");
        let second = check_removed("periodic").await;
        collector.abort();
        let _ = collector.await;
        first.unwrap();
        second.unwrap();
    }

    #[test]
    fn public_hosts_are_plain_host_names() {
        assert_eq!(parse_public_hosts(None).unwrap(), Vec::<String>::new());
        assert_eq!(
            parse_public_hosts(Some(
                " Hooks.Example.com, bot.example.org ,hooks.example.com,"
            ))
            .unwrap(),
            vec!["hooks.example.com".to_owned(), "bot.example.org".to_owned()]
        );
        for bad in [
            "https://hooks.example.com",
            "hooks.example.com:443",
            "hooks.example.com/path",
            "*.example.com",
            "localhost",
            "-bad.example.com",
            "a..b",
        ] {
            assert!(parse_public_hosts(Some(bad)).is_err(), "{bad}");
        }
        let nine = (1..=9)
            .map(|n| format!("h{n}.example.com"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(parse_public_hosts(Some(&nine)).is_err());
    }

    #[test]
    fn only_inbound_routes_answer_outside_callers() {
        for path in [
            "/api/webhooks/orders/new",
            "/api/webhooks/local/v1/abc",
            "/api/webhook-tests/orders/new",
            "/hooks/routines/daily",
            "/api/run/my-app",
            "/mcp/my-app",
            "/app/my-app",
            "/app-runner.js",
            "/v1/chat/completions",
            "/v1/responses",
            "/v1/models",
            "/api/channels/telegram-main/inbound",
            "/api/integrations/oauth/callback",
        ] {
            assert!(inbound_path(path), "{path}");
        }
        for path in [
            "/",
            "/editor.js",
            "/api/workflows",
            "/api/runs",
            "/api/session",
            "/api/channels",
            "/api/channels/telegram-main",
            "/api/channels/telegram-main/inbound/extra",
            "/api/integrations/oauth/connections",
            "/api/files/upload",
            "/api/webhooks",
            "/api/webhook-tests",
            "/application",
            // Every published workflow at once is the Studio's own API.
            "/mcp",
            "/mcpx/my-app",
        ] {
            assert!(!inbound_path(path), "{path}");
        }
    }

    #[test]
    fn a_page_elsewhere_is_passed_on_only_to_trigger_webhooks() {
        let call = |host: &str, origin: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert("host", host.parse().unwrap());
            if let Some(origin) = origin {
                headers.insert("origin", origin.parse().unwrap());
            }
            headers
        };
        let page = call("127.0.0.1:7070", Some("https://app.example"));
        assert!(foreign_webhook_call(&page, "/api/webhooks/orders/new"));
        assert!(foreign_webhook_call(&page, "/api/webhook-tests/orders/new"));
        // The local workflow webhooks, and every other route, stay shut to it.
        for path in [
            "/api/webhooks/local/v1/abc",
            "/api/webhooks/local/v1/abc/more",
            "/api/webhooks",
            "/api/workflows",
            "/api/triggers",
            "/api/run/my-app",
            "/hooks/routines/daily",
            "/v1/chat/completions",
            "/",
        ] {
            assert!(!foreign_webhook_call(&page, path), "{path}");
        }
        // Nothing to pass on without an Origin, and nothing under a host the server does not answer under.
        assert!(!foreign_webhook_call(
            &call("127.0.0.1:7070", None),
            "/api/webhooks/orders/new"
        ));
        assert!(!foreign_webhook_call(
            &call("evil.example", Some("https://app.example")),
            "/api/webhooks/orders/new"
        ));
        // A call the guard already trusts is not marked: it is not foreign.
        let own = call("127.0.0.1:7070", Some("http://127.0.0.1:7070"));
        assert!(trusted_origin(&own));
    }
}
