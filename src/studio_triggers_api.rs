//! HTTP admission for live webhook/schedule triggers and run history.
use crate::identity::{self, Access};
use crate::published_apps_api::{Frame, Outlet, follow_answer, run_failure, sse_response};
use crate::{ApiResult, Store, db, now_ms};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{Extensions, HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Extension, Json, Router};
use reddington::answer_stream::Changed;
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::published_apps::{duration_ms, run_output_text, terminal_state};
use reddington::studio_triggers::{
    PreparedFire, RunHistoryItem, TriggerEvent, TriggerEventDraft, TriggerFireResult, TriggerPatch,
    TriggerRegisterRequest, TriggerRegistration, TriggerSyncRequest, TriggerTestRequest,
    TriggerTickRequest, TriggerTickResult, WEBHOOK_CHANGED, WebhookProof, attach_claims,
    authorize_webhook, fire_status, history_filters, outputs_from_run, parse_body, parse_query,
    query_limit, query_workspace_optional, raw_body, sanitize_headers, schedule_payload,
};
use reddington::webhook_files::{
    BODY_LIMIT, PLAIN_BODY_LIMIT, Read as FilesRead, Room, without_reserved,
};
use reddington::webhook_listen::{Listeners, Listening, Received};
use reddington::webhook_options::{WebhookAuth, WebhookOptions};
use reddington::webhook_response::{Reply, ResponseMode, file_headers, reply_from};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const RUN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a run is followed after its webhook has already answered.
const FOLLOW_TIMEOUT: Duration = Duration::from_secs(600);
const TICK_INTERVAL: Duration = Duration::from_secs(1);

pub fn management_routes() -> Router<Store> {
    Router::new()
        .route("/api/triggers", get(list_triggers).post(register_or_sync))
        .route(
            "/api/triggers/tests",
            post(prepare_paused_trigger).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/triggers/sync",
            post(sync_triggers).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/triggers/publications/{id}",
            delete(unpublish_triggers).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/triggers/tick",
            post(tick_triggers).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/api/triggers/{id}",
            patch(patch_trigger)
                .delete(delete_trigger)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/triggers/{id}/events", get(list_events))
        .route(
            "/api/triggers/{id}/test",
            post(test_trigger).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/triggers/{id}/listen",
            get(listening)
                .post(listen)
                .delete(stop_listening)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route("/api/runs/history", get(run_history))
}

pub fn public_routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/webhooks/{*webhook_path}",
            get(deliver)
                .post(deliver)
                .put(deliver)
                .patch(deliver)
                .delete(deliver)
                .options(preflight)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        // The test URL of the same triggers (`webhook_listen::TEST_PREFIX`):
        // one call, while an editor listens.
        .route(
            "/api/webhook-tests/{*webhook_path}",
            get(deliver_test)
                .post(deliver_test)
                .put(deliver_test)
                .patch(deliver_test)
                .delete(deliver_test)
                .options(preflight)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
}

/// The triggers an editor listens on for a test call. Kept in this process.
fn listeners() -> MutexGuard<'static, Listeners> {
    static LISTENERS: OnceLock<Mutex<Listeners>> = OnceLock::new();
    LISTENERS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The run a webhook's answer belongs to, for the handler that listens.
#[derive(Clone, Copy)]
struct RunStarted(i64);

fn with_run(mut response: Response, run_id: i64) -> Response {
    response.extensions_mut().insert(RunStarted(run_id));
    response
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

fn json_error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error": code, "message": message}))).into_response()
}

async fn list_triggers(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<TriggerRegistration>>> {
    operator(&access, &identity)?;
    let workspace_id = query_workspace_optional(query.as_deref()).map_err(crate::ApiError::from)?;
    Ok(Json(
        db(store, move |store| {
            store.list_trigger_registrations(workspace_id.as_deref())
        })
        .await?,
    ))
}

async fn register_or_sync(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(value): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    if value.get("nodes").is_some()
        || value.get("workflow").is_some()
        || value.get("workflow_id").is_some()
    {
        if value.get("node_id").is_some() && value.get("trigger_type").is_some() {
            let mut request: TriggerRegisterRequest = serde_json::from_value(value)
                .map_err(|_| Error::Invalid("invalid trigger registration".into()))?;
            if request.workspace_id.is_none() {
                request.workspace_id =
                    query_workspace_optional(query.as_deref()).map_err(crate::ApiError::from)?;
            }
            let item = db(store, move |store| {
                store.register_trigger(request, now_ms())
            })
            .await?;
            return Ok((
                StatusCode::CREATED,
                Json(serde_json::to_value(item).unwrap_or(json!({}))),
            ));
        }
        let Json(items) = sync_from_value(store, query, value).await?;
        return Ok((StatusCode::OK, Json(json!({ "triggers": items }))));
    }
    Err(Error::Invalid("invalid trigger registration".into()).into())
}

async fn sync_triggers(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(value): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    sync_from_value(store, query, value).await
}

async fn sync_from_value(
    store: Store,
    query: Option<String>,
    value: Value,
) -> ApiResult<Json<Value>> {
    let request: TriggerSyncRequest = serde_json::from_value(value.clone())
        .or_else(|_| {
            serde_json::from_value::<reddington::model::Workflow>(value).map(|workflow| {
                TriggerSyncRequest {
                    workspace_id: None,
                    workflow_id: Some(workflow.id.clone()),
                    workflow: Some(workflow),
                    publication_revision: None,
                }
            })
        })
        .map_err(|_| Error::Invalid("invalid trigger sync payload".into()))?;
    let workspace_id = request
        .workspace_id
        .clone()
        .or(query_workspace_optional(query.as_deref()).map_err(crate::ApiError::from)?)
        .unwrap_or_else(|| "default".into());
    let items = db(store, move |store| {
        if let Some(revision) = request.publication_revision {
            let workflow = request
                .workflow_id
                .as_deref()
                .ok_or_else(|| Error::Invalid("publication requires a workflow id".into()))?;
            if request.workflow.is_some() {
                return Err(Error::Invalid(
                    "publish a saved revision without an inline workflow".into(),
                ));
            }
            return store.publish_trigger_revision(&workspace_id, workflow, revision, now_ms());
        }
        let workflow = if let Some(workflow) = request.workflow {
            workflow
        } else if let Some(workflow_id) = request.workflow_id {
            reddington::ports::WorkflowStore::revision(store, &workflow_id, None)?.workflow
        } else {
            return Err(Error::Invalid(
                "sync requires a workflow or workflow_id".into(),
            ));
        };
        store.sync_workflow_triggers(&workspace_id, &workflow, now_ms())
    })
    .await?;
    Ok(Json(json!({ "triggers": items })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TestTriggerRegistration {
    workflow_id: String,
    node_id: String,
}

async fn prepare_paused_trigger(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(request): Json<TestTriggerRegistration>,
) -> ApiResult<Json<TriggerRegistration>> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.ensure_test_trigger_registration(
                &workspace,
                &request.workflow_id,
                &request.node_id,
                now_ms(),
            )
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TriggerUnpublish {
    publication_revision: i64,
}

async fn unpublish_triggers(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Path(id): Path<String>,
    Json(request): Json<TriggerUnpublish>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| {
        store.unpublish_trigger_revision(&workspace, &id, request.publication_revision, now_ms())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn patch_trigger(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(patch): Json<TriggerPatch>,
) -> ApiResult<Json<TriggerRegistration>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.patch_trigger(&id, patch, now_ms())
        })
        .await?,
    ))
}

async fn delete_trigger(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_trigger(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<TriggerEvent>>> {
    operator(&access, &identity)?;
    let limit = query_limit(query.as_deref())
        .map_err(crate::ApiError::from)?
        .unwrap_or(40);
    Ok(Json(
        db(store, move |store| store.list_trigger_events(&id, limit)).await?,
    ))
}

async fn run_history(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<RunHistoryItem>>> {
    operator(&access, &identity)?;
    let filters = history_filters(query.as_deref()).map_err(crate::ApiError::from)?;
    Ok(Json(
        db(store, move |store| store.run_history(&filters)).await?,
    ))
}

/// Starts listening for one test call on a webhook trigger.
async fn listen(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Listening>> {
    operator(&access, &identity)?;
    let registration = db(store, {
        let id = id.clone();
        move |store| store.trigger_registration(&id)
    })
    .await?;
    let path = registration
        .webhook_path
        .as_deref()
        .filter(|_| registration.trigger_type == "webhook")
        .ok_or_else(|| Error::Invalid("only a webhook trigger takes a test call".into()))?;
    Ok(Json(listeners().listen(&id, path, now_ms())?))
}

async fn listening(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Listening>> {
    operator(&access, &identity)?;
    // A trigger that is not there is not found, whatever was listened for.
    db(store, {
        let id = id.clone();
        move |store| store.trigger_registration(&id)
    })
    .await?;
    Ok(Json(listeners().shown(&id, now_ms())))
}

async fn stop_listening(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    listeners().stop(&id);
    Ok(StatusCode::NO_CONTENT)
}

async fn test_trigger(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    body: Option<Json<TriggerTestRequest>>,
) -> Response {
    if let Err(error) = operator(&access, &identity) {
        return crate::ApiError::from(error).into_response();
    }
    let payload = body.and_then(|Json(request)| request.payload);
    match fire_test(store, id, payload).await {
        Ok(result) => Json(result).into_response(),
        Err(error) => error.into_response(),
    }
}

async fn tick_triggers(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    body: Option<Json<TriggerTickRequest>>,
) -> Response {
    if let Err(error) = operator(&access, &identity) {
        return crate::ApiError::from(error).into_response();
    }
    let now = body
        .and_then(|Json(request)| request.now_ms)
        .unwrap_or_else(now_ms);
    match tick_due(store, now).await {
        Ok(result) => Json(result).into_response(),
        Err(error) => error.into_response(),
    }
}

/// Every method a webhook answers to arrives here.
async fn deliver(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    method: Method,
    extensions: Extensions,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let caller = Caller::of(&extensions);
    deliver_webhook(
        store,
        webhook_path,
        method,
        query,
        headers,
        caller,
        body,
        false,
    )
    .await
}

/// A call to a trigger's test URL: admitted as a live call is, then taken
/// only if an editor is listening for it.
async fn deliver_test(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    method: Method,
    extensions: Extensions,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let caller = Caller::of(&extensions);
    deliver_webhook(
        store,
        webhook_path,
        method,
        query,
        headers,
        caller,
        body,
        true,
    )
    .await
}

/// Where a call came from, as far as the connection and the guard tell.
#[derive(Clone, Copy)]
struct Caller {
    /// The address of the connection. Behind a proxy this is the proxy's.
    address: Option<IpAddr>,
    /// The call came from a page served elsewhere (see `crate::ForeignOrigin`).
    foreign: bool,
}

impl Caller {
    fn of(extensions: &Extensions) -> Self {
        Self {
            address: extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|info| info.0.ip()),
            foreign: extensions.get::<crate::ForeignOrigin>().is_some(),
        }
    }
}

fn origin_refused() -> Response {
    json_error(
        StatusCode::FORBIDDEN,
        "origin",
        "Use a local host and same origin",
    )
}

/// The registration behind a path with what its trigger asks of callers, and
/// what to answer a page at the request's origin, if anything. A page served
/// elsewhere is refused here unless the trigger lists its origin.
async fn admitted(
    store: &Store,
    path: &str,
    headers: &HeaderMap,
    caller: Caller,
) -> Result<(TriggerRegistration, WebhookOptions, Option<String>, String), Response> {
    let found = db(store.clone(), {
        let path = path.to_owned();
        move |store| {
            let registration = store.trigger_registration_by_path(&path)?;
            let options = store.webhook_options(&registration)?;
            // The workspace the workflow is in as the caller is let in:
            // what the call brings is stored there or nowhere.
            let workspace = store.workflow_workspace_id(&registration.workflow_id)?;
            Ok((registration, options, workspace))
        }
    })
    .await;
    let (registration, options, workspace) = match found {
        Ok(found) => found,
        Err(_) if caller.foreign => return Err(origin_refused()),
        Err(error) => return Err(error.into_response()),
    };
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    let allow = options.allow_origin(origin);
    if caller.foreign && allow.is_none() {
        return Err(origin_refused());
    }
    Ok((registration, options, allow, workspace))
}

fn with_origin(mut response: Response, allow: Option<String>) -> Response {
    if let Some(value) = allow.and_then(|allow| allow.parse().ok()) {
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        headers.append(header::VARY, header::ORIGIN.into());
    }
    response
}

/// A browser asking, before the call itself, whether a page may make it.
async fn preflight(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    extensions: Extensions,
    headers: HeaderMap,
) -> Response {
    let path = webhook_path.trim_matches('/').to_owned();
    let (registration, _, allow, _) =
        match admitted(&store, &path, &headers, Caller::of(&extensions)).await {
            Ok(admitted) => admitted,
            Err(refused) => return refused,
        };
    if allow.is_none() {
        return origin_refused();
    }
    // The headers the page says it will send, if they read as header names.
    let asked = headers
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .and_then(|value| value.to_str().ok())
        .filter(|names| {
            names.len() <= 512
                && names.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b',' | b' ')
                })
        })
        .unwrap_or("authorization, content-type, x-reddington-secret")
        .to_owned();
    let mut response = StatusCode::NO_CONTENT.into_response();
    let answer = response.headers_mut();
    for (name, value) in [
        (
            header::ACCESS_CONTROL_ALLOW_METHODS,
            format!("{}, OPTIONS", registration.http_method),
        ),
        (header::ACCESS_CONTROL_ALLOW_HEADERS, asked),
        (header::ACCESS_CONTROL_MAX_AGE, "600".to_owned()),
    ] {
        if let Ok(value) = value.parse() {
            answer.insert(name, value);
        }
    }
    with_origin(response, allow)
}

#[allow(clippy::too_many_arguments)]
async fn deliver_webhook(
    store: Store,
    webhook_path: String,
    method: Method,
    query: Option<String>,
    headers: HeaderMap,
    caller: Caller,
    body: Body,
    test: bool,
) -> Response {
    let path = webhook_path.trim_matches('/').to_owned();
    let (registration, options, allow, workspace) =
        match admitted(&store, &path, &headers, caller).await {
            Ok(admitted) => admitted,
            Err(refused) => return refused,
        };
    // The body of a call that brings files is held in memory, so only so
    // many are read at once; one more is told to come back, unread.
    let room = if options.files
        && method != Method::GET
        && would_admit(&registration, &options, &headers, caller, test)
    {
        match Room::take(reddington::ops_guard::limits().webhook_files_at_once) {
            Some(room) => Some(room),
            None => {
                let _ = record_rejected(store, registration, "busy", None).await;
                let mut busy = json_error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "busy",
                    "Too many calls with files are being read; try again",
                );
                busy.headers_mut()
                    .insert(header::RETRY_AFTER, header::HeaderValue::from_static("1"));
                return with_origin(busy, allow);
            }
        }
    } else {
        None
    };
    let body = match read_body(
        &method,
        body,
        &registration,
        &options,
        &headers,
        caller,
        test,
    )
    .await
    {
        Ok(body) => body,
        Err(refused) => return with_origin(refused, allow),
    };
    let response = deliver_admitted(
        store,
        path,
        method,
        query,
        headers,
        caller,
        body,
        registration,
        options,
        Admission { workspace, room },
        test,
    )
    .await;
    with_origin(response, allow)
}

/// Takes back the files of a call that did not become a run.
async fn discard_files(store: &Store, kept: reddington::webhook_files::Kept) {
    if kept.file_ids.is_empty() {
        return;
    }
    let _ = db(store.clone(), move |store| {
        store.discard_webhook_files(&kept);
        Ok(())
    })
    .await;
}

/// Whether a call would pass the checks that come before its body is read:
/// the trigger is on (or the call is a test), the address is allowed, and
/// the caller signed in. `deliver_admitted` makes the same checks again and
/// answers them.
fn would_admit(
    registration: &TriggerRegistration,
    options: &WebhookOptions,
    headers: &HeaderMap,
    caller: Caller,
    test: bool,
) -> bool {
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    (registration.enabled || test)
        && (options.allowed_ips.is_empty()
            || caller
                .address
                .is_some_and(|address| options.allows_address(address)))
        && authorize_webhook(
            registration,
            options,
            WebhookProof {
                secret_header: text("x-reddington-secret"),
                authorization: text(header::AUTHORIZATION.as_str()),
                // The body is not read yet: a signature cannot be checked.
                signed: None,
                signed_time: None,
            },
            now_ms(),
        )
        .is_ok()
}

/// Reads the body of a call, up to what the trigger takes. A GET carries no
/// body worth reading. A webhook that takes files reads a large body, and
/// only from a caller who would be let in: anyone else is answered without
/// their body being read.
async fn read_body(
    method: &Method,
    body: Body,
    registration: &TriggerRegistration,
    options: &WebhookOptions,
    headers: &HeaderMap,
    caller: Caller,
    test: bool,
) -> Result<Bytes, Response> {
    if method == Method::GET {
        return Ok(Bytes::new());
    }
    let limit = if !options.files {
        PLAIN_BODY_LIMIT
    } else if would_admit(registration, options, headers, caller, test) {
        BODY_LIMIT
    } else {
        return Ok(Bytes::new());
    };
    axum::body::to_bytes(body, limit).await.map_err(|_| {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            "Failed to buffer the request body: length limit exceeded",
        )
            .into_response()
    })
}

/// What was settled when the caller was let in and holds until the call is
/// handed on: the workspace the workflow was in, and room in memory for a
/// body that brings files.
struct Admission {
    workspace: String,
    room: Option<Room>,
}

#[allow(clippy::too_many_arguments)]
async fn deliver_admitted(
    store: Store,
    path: String,
    method: Method,
    query: Option<String>,
    headers: HeaderMap,
    caller: Caller,
    body: Bytes,
    registration: TriggerRegistration,
    options: WebhookOptions,
    admission: Admission,
    test: bool,
) -> Response {
    let Admission { workspace, room } = admission;
    // A test call is taken while the trigger is paused too: that is when a
    // workflow is still being built. It is taken only while an editor listens.
    if !registration.enabled && !test {
        let _ = record_rejected(store, registration, "trigger is paused", None).await;
        return json_error(StatusCode::CONFLICT, "paused", "Trigger is paused");
    }
    // Only the addresses the trigger lists, when it lists any. The address is
    // the connection's own: a caller whose address is not known is not let in.
    if !options.allowed_ips.is_empty()
        && !caller
            .address
            .is_some_and(|address| options.allows_address(address))
    {
        let _ = record_rejected(store, registration, "address not allowed", None).await;
        return json_error(
            StatusCode::FORBIDDEN,
            "address",
            "This address may not call the webhook",
        );
    }
    let secret = headers
        .get("x-reddington-secret")
        .and_then(|value| value.to_str().ok());
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    let signature_header = options.signature_header();
    let proof = WebhookProof {
        secret_header: secret,
        authorization,
        signed: Some((
            headers
                .get(signature_header.as_str())
                .and_then(|value| value.to_str().ok()),
            &body,
        )),
        signed_time: headers
            .get(reddington::webhook_options::SLACK_TIME_HEADER)
            .and_then(|value| value.to_str().ok()),
    };
    let claims = match authorize_webhook(&registration, &options, proof, now_ms()) {
        Ok(claims) => claims,
        Err(_) => {
            let _ = record_rejected(store, registration, "unauthorized", None).await;
            let mut refused = json_error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Valid webhook secret required",
            );
            if options.auth == WebhookAuth::Basic {
                // What makes a browser or an HTTP client ask for the pair.
                refused.headers_mut().insert(
                    header::WWW_AUTHENTICATE,
                    header::HeaderValue::from_static("Basic realm=\"webhook\""),
                );
            }
            return refused;
        }
    };
    let header_pairs = headers
        .iter()
        // The signature did its work; it is not handed on or kept.
        .filter(|(name, _)| {
            options.auth != WebhookAuth::Signature || name.as_str() != signature_header
        })
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|text| (name.as_str().to_owned(), text.to_owned()))
        })
        .collect::<Vec<_>>();
    let method_name = method.as_str().to_owned();
    let sanitized = sanitize_headers(&header_pairs);
    let query_map = parse_query(query.as_deref());
    // A webhook that takes files reads a form, or a body that is one file.
    let files = if options.files {
        let text =
            |name: header::HeaderName| headers.get(name).and_then(|value| value.to_str().ok());
        match reddington::webhook_files::read(
            text(header::CONTENT_TYPE),
            text(header::CONTENT_DISPOSITION),
            &body,
        ) {
            Ok(FilesRead::Files(fields, files)) => Some((fields, files)),
            Ok(FilesRead::Plain) => None,
            Err(error) => {
                let _ = record_rejected(store, registration, "body not readable", None).await;
                return json_error(StatusCode::BAD_REQUEST, "invalid_form", &error.to_string());
            }
        }
    } else {
        None
    };
    let plain = files.is_none().then(|| {
        let read = if options.raw_body {
            raw_body(&body)
        } else {
            parse_body(&body)
        };
        // The keys the server writes when files arrive are its own in
        // every body such a webhook takes, JSON included.
        if options.files {
            without_reserved(read)
        } else {
            read
        }
    });
    drop(body);
    // What an editor who listens is shown: what the workflow is handed,
    // so without the headers that carry a credential.
    let shown = test.then(|| (sanitized.clone(), query_map.clone()));
    let prepared = {
        let path = path.clone();
        let method_name = method_name.clone();
        let workflow_id = registration.workflow_id.clone();
        let let_in = registration.clone();
        db(store.clone(), move |store| {
            // The body took its time to arrive. Before anything is stored
            // or handed on, the webhook must still be the one the caller
            // was checked against; this and what follows are one call to
            // the store.
            store.webhook_still_admitted(&path, &let_in, &options, &workspace)?;
            // The files go into the vault first, so that the run is handed
            // their ids; they are taken back if the call does not become one.
            let (body_value, kept) = match (files, plain) {
                (Some((fields, files)), _) => {
                    store.keep_webhook_files(&workflow_id, &workspace, fields, files)?
                }
                (None, plain) => (plain.unwrap_or(Value::Null), Default::default()),
            };
            let prepared = if test {
                store.prepare_webhook_test_call(
                    &path,
                    &method_name,
                    sanitized,
                    query_map,
                    body_value.clone(),
                )
            } else {
                store.prepare_webhook_fire(
                    &path,
                    &method_name,
                    sanitized,
                    query_map,
                    body_value.clone(),
                )
            };
            match prepared {
                Ok(mut prepared) => {
                    if let Some(claims) = claims {
                        attach_claims(&mut prepared.input, claims);
                    }
                    prepared.held_files = kept.file_ids.clone();
                    Ok((prepared, body_value, kept))
                }
                Err(error) => {
                    store.discard_webhook_files(&kept);
                    Err(error)
                }
            }
        })
        .await
    };
    // The body and its parts are out of memory: the next call may be read.
    drop(room);
    let shown = shown.zip(prepared.as_ref().ok().map(|(_, body, _)| body.clone()));
    match prepared {
        Ok((mut prepared, _, kept)) => {
            // The one call a listening editor waits for is taken here, after
            // the caller has passed every check a live call passes.
            let listened = match shown {
                Some(((headers, query), body)) => {
                    let trigger_id = prepared.registration.id.clone();
                    let now = now_ms();
                    let received = Received {
                        at_ms: now,
                        method: method_name,
                        headers,
                        query,
                        body,
                        run_id: None,
                        answered: None,
                    };
                    if !listeners().take(&trigger_id, received, now) {
                        discard_files(&store, kept).await;
                        return json_error(
                            StatusCode::NOT_FOUND,
                            "not_listening",
                            "Nobody is listening for a test call on this webhook",
                        );
                    }
                    prepared.preview = format!("test call · {}", prepared.preview);
                    Some(trigger_id)
                }
                None => None,
            };
            let files_store = store.clone();
            let response = match prepared.response_mode {
                ResponseMode::RunSummary => match execute_prepared(store, prepared, true).await {
                    Ok(result) => {
                        let run_id = result.run_id;
                        with_run(Json(result).into_response(), run_id)
                    }
                    Err(error) => error.into_response(),
                },
                ResponseMode::Immediately => answer_at_once(store, prepared).await,
                ResponseMode::RespondNode => answer_from_step(store, prepared).await,
                ResponseMode::Stream => answer_as_stream(store, prepared).await,
            };
            if let Some(trigger_id) = listened {
                let run_id = response.extensions().get::<RunStarted>().map(|run| run.0);
                listeners().settle(&trigger_id, run_id, response.status().as_u16());
            }
            // No run began (the queue was full, say): its files are taken back.
            if response.extensions().get::<RunStarted>().is_none() {
                discard_files(&files_store, kept).await;
            }
            response
        }
        Err(error) => match &error.0 {
            Error::Conflict(message) if message == WEBHOOK_CHANGED => json_error(
                StatusCode::CONFLICT,
                "changed",
                "The webhook changed while the call was being read; nothing was stored. Call again",
            ),
            Error::Conflict(_) => json_error(StatusCode::CONFLICT, "paused", "Trigger is paused"),
            _ => error.into_response(),
        },
    }
}

/// Follows a run whose webhook has already answered, so that the trigger's
/// history still records how it ended.
fn follow(store: Store, prepared: PreparedFire, run_id: i64, started: i64) {
    tokio::spawn(async move {
        let _ = settle_prepared(store, prepared, run_id, started, true, FOLLOW_TIMEOUT).await;
    });
}

async fn answer_at_once(store: Store, prepared: PreparedFire) -> Response {
    let (run_id, started) = match submit_prepared(store.clone(), &prepared).await {
        Ok(queued) => queued,
        Err(error) => return error.into_response(),
    };
    let body = json!({
        "ok": true,
        "run_id": run_id,
        "status": "queued",
        "registration_id": prepared.registration.id,
        "trigger_type": prepared.registration.trigger_type,
    });
    follow(store, prepared, run_id, started);
    with_run((StatusCode::ACCEPTED, Json(body)).into_response(), run_id)
}

/// The answer as server-sent events: `run` when the run is queued, `text`
/// for each piece of the answer while the model writes it (when the workflow
/// ends in one model node; all of it at the end otherwise), then `done` with
/// the summary a webhook answers with by default, or `error`. The text
/// events together are the answer as text.
async fn answer_as_stream(store: Store, prepared: PreparedFire) -> Response {
    let (run_id, started) = match submit_prepared(store.clone(), &prepared).await {
        Ok(queued) => queued,
        Err(error) => return error.into_response(),
    };
    let (outlet, receiver) = Outlet::for_caller();
    tokio::spawn(write_stream(store, prepared, run_id, started, outlet));
    with_run(sse_response(receiver), run_id)
}

/// Writes a webhook's answer as events. The trigger's history is recorded
/// when the run has ended, before the last events are written and whether
/// or not anyone is still reading: what the caller does with the stream
/// decides what they are sent, never what is recorded, and never whether
/// the run goes on.
async fn write_stream(
    store: Store,
    prepared: PreparedFire,
    run_id: i64,
    started: i64,
    mut outlet: Outlet,
) {
    let registration_id = prepared.registration.id.clone();
    outlet
        .send(Frame::named_json(
            "run",
            json!({"run_id": run_id, "registration_id": registration_id}),
        ))
        .await;
    let (run, live) = follow_answer(
        store.clone(),
        run_id,
        &mut outlet,
        &mut |text| Frame::named_json("text", json!({"text": text})),
        RUN_TIMEOUT,
    )
    .await;
    // The trigger's history records how the run ended. A caller who is still
    // reading is answered now; one who hung up, or stopped reading, is not
    // waited for, and the run is followed for the history's sake.
    let patience = if outlet.is_open() {
        Duration::ZERO
    } else {
        FOLLOW_TIMEOUT
    };
    let settled = settle_prepared(store, prepared, run_id, started, true, patience).await;
    if !outlet.is_open() {
        return;
    }
    let failed = |code: &str, message: &str| {
        Frame::named_json(
            "error",
            json!({"error": {"code": code, "message": message}, "run_id": run_id}),
        )
    };
    let frames = match (run, settled) {
        (Ok(run), Ok(result)) if result.ok => match live.finish(&run_output_text(&run)) {
            Ok(rest) => {
                let mut frames = Vec::new();
                if !rest.is_empty() {
                    frames.push(Frame::named_json("text", json!({"text": rest})));
                }
                frames.push(Frame::named_json(
                    "done",
                    serde_json::to_value(result).unwrap_or(Value::Null),
                ));
                frames
            }
            Err(Changed) => vec![failed(
                "answer_changed",
                "the stored answer is not what was sent while it was written; read the run for it",
            )],
        },
        (Ok(run), Ok(_)) => {
            let (code, message) = run_failure(&run);
            vec![failed(code, &message)]
        }
        _ => vec![failed("run_unreadable", "the run could not be read")],
    };
    for frame in frames {
        if !outlet.send(frame).await {
            return;
        }
    }
}

/// The first `respond` step that has finished, in document order, and its reply.
fn first_reply(
    run: &reddington::model::RunView,
    respond_nodes: &[String],
) -> Option<(String, Reply)> {
    respond_nodes.iter().find_map(|node| {
        run.steps
            .iter()
            .find(|step| &step.node_id == node && step.state == "succeeded")
            .and_then(|step| step.output.as_ref())
            .and_then(reply_from)
            .map(|reply| (node.clone(), reply))
    })
}

fn reply_response(reply: Reply) -> Response {
    let mut response = Response::new(axum::body::Body::from(reply.body));
    *response.status_mut() = StatusCode::from_u16(reply.status).unwrap_or(StatusCode::OK);
    let headers = response.headers_mut();
    for (name, value) in reply.headers {
        // Names and values were checked when the step wrote them and when they were read.
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            header::HeaderValue::from_str(&value),
        ) {
            headers.insert(name, value);
        }
    }
    if let Some(kind) = reply.content_type {
        headers.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(kind));
    }
    response
}

/// Sends a reply. One that answers with a file reads it now, if the webhook
/// that was called may still hand it over: see `SqliteStore::reply_file`.
async fn send_reply(
    store: Store,
    called: TriggerRegistration,
    run_id: i64,
    node_id: String,
    mut reply: Reply,
) -> Response {
    let Some(file) = reply.file.take() else {
        return reply_response(reply);
    };
    let id = file.id.clone();
    let read = db(store, move |store| {
        store.reply_file(&called, run_id, &node_id, &id)
    })
    .await;
    let Ok((stored, bytes)) = read else {
        // One answer for every reason: a caller does not learn from it
        // whether a file is there. Nothing of the step's reply is sent.
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "ok": false,
                "code": "response_file_unavailable",
                "message": "The file this workflow answers with cannot be handed over",
                "run_id": run_id,
            })),
        )
            .into_response();
    };
    let (kind, disposition) = file_headers(&stored.filename, &stored.mime_type, file.inline);
    reply.body = bytes;
    let mut response = reply_response(reply);
    let headers = response.headers_mut();
    // Set last: the step's own headers do not say what the file is or how it is handed over.
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_str(&kind)
            .unwrap_or(header::HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        header::HeaderValue::from_str(&disposition)
            .unwrap_or(header::HeaderValue::from_static("attachment")),
    );
    response
}

async fn answer_from_step(store: Store, prepared: PreparedFire) -> Response {
    let (run_id, started) = match submit_prepared(store.clone(), &prepared).await {
        Ok(queued) => queued,
        Err(error) => return error.into_response(),
    };
    with_run(step_answer(store, prepared, run_id, started).await, run_id)
}

async fn step_answer(store: Store, prepared: PreparedFire, run_id: i64, started: i64) -> Response {
    let asked = Instant::now();
    let deadline = asked + RUN_TIMEOUT;
    loop {
        let view = match db(store.clone(), move |store| {
            ExecutionQueue::run(store, run_id)
        })
        .await
        {
            Ok(view) => view,
            Err(error) => return error.into_response(),
        };
        if let Some((node_id, reply)) = first_reply(&view, &prepared.respond_nodes) {
            let called = prepared.registration.clone();
            // The workflow may go on after it has answered.
            follow(store.clone(), prepared, run_id, started);
            return send_reply(store, called, run_id, node_id, reply).await;
        }
        if terminal_state(&view.state) {
            // The run ended and no respond step ran: a summary, or an error without detail.
            return match settle_prepared(store, prepared, run_id, started, true, RUN_TIMEOUT).await
            {
                Ok(result) if result.ok => Json(result).into_response(),
                Ok(result) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({
                        "ok": false,
                        "code": "run_failed",
                        "message": "The workflow run failed",
                        "run_id": result.run_id,
                    })),
                )
                    .into_response(),
                Err(error) => error.into_response(),
            };
        }
        if Instant::now() >= deadline {
            follow(store, prepared, run_id, started);
            return (
                StatusCode::GATEWAY_TIMEOUT,
                Json(json!({
                    "ok": false,
                    "code": "timeout",
                    "message": "The workflow did not answer in time",
                    "run_id": run_id,
                })),
            )
                .into_response();
        }
        // Quick answers are read quickly; a slow workflow is asked four times a second.
        let pause = if asked.elapsed() < Duration::from_secs(2) {
            40
        } else {
            250
        };
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

async fn fire_test(
    store: Store,
    id: String,
    payload: Option<Value>,
) -> Result<TriggerFireResult, crate::ApiError> {
    let prepared = db(store.clone(), {
        let id = id.clone();
        move |store| store.prepare_test_fire(&id, payload, now_ms())
    })
    .await?;
    execute_prepared(store, prepared, false).await
}

async fn tick_due(store: Store, now: i64) -> Result<TriggerTickResult, crate::ApiError> {
    let due = db(store.clone(), move |store| store.due_schedule_triggers(now)).await?;
    let mut fired = Vec::new();
    let mut skipped = 0;
    for registration in due {
        let Some(due_at) = registration.next_run_at else {
            continue;
        };
        let moved = db(store.clone(), {
            let id = registration.id.clone();
            move |store| store.advance_schedule_trigger(&id, due_at, now_ms())
        })
        .await?;
        if !moved {
            // Another tick took this slot, or the schedule changed meanwhile.
            continue;
        }
        let extra = json!({ "scheduled": true, "tick": true });
        let prepared = PreparedFire {
            workflow_id: registration.workflow_id.clone(),
            preview: format!(
                "schedule {}",
                registration.schedule_expr.clone().unwrap_or_default()
            ),
            input: match schedule_payload(
                registration.schedule_expr.as_deref().unwrap_or("@every 5m"),
                now,
                Some(extra),
            ) {
                Ok(input) => input,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            },
            registration,
            live: true,
            response_mode: ResponseMode::RunSummary,
            respond_nodes: Vec::new(),
            held_files: Vec::new(),
        };
        match execute_prepared(store.clone(), prepared, false).await {
            Ok(result) => fired.push(result),
            Err(_) => skipped += 1,
        }
    }
    Ok(TriggerTickResult {
        fired,
        skipped,
        now_ms: now,
    })
}

async fn execute_prepared(
    store: Store,
    prepared: PreparedFire,
    advance_schedule: bool,
) -> Result<TriggerFireResult, crate::ApiError> {
    let (run_id, started) = submit_prepared(store.clone(), &prepared).await?;
    settle_prepared(
        store,
        prepared,
        run_id,
        started,
        advance_schedule,
        RUN_TIMEOUT,
    )
    .await
}

/// Queues the run of a fire. Returns its id and when it was queued.
async fn submit_prepared(
    store: Store,
    prepared: &PreparedFire,
) -> Result<(i64, i64), crate::ApiError> {
    let started = now_ms();
    let registration_id = prepared.registration.id.clone();
    db(store.clone(), move |store| {
        store.ensure_registered_workflow(&registration_id)
    })
    .await?;
    let source = prepared.registration.trigger_type.clone();
    let live = prepared.live;
    let workflow_id = prepared.workflow_id.clone();
    let registration = prepared.registration.clone();
    let input = prepared.input.clone();
    let held = prepared.held_files.clone();
    let run_id = db(store, move |store| {
        let run_id = if registration.publication_revision.is_some() {
            store.submit_published_trigger(&registration, input, live, started)?
        } else {
            store.submit_trigger_run(&workflow_id, input, &source, live, started)?
        };
        // The run has the files it was queued with: their receipts go, in
        // the call that queued it. Should that fail, recovery finds the
        // run naming them and lets them be.
        let _ = store.release_file_receipts(&held);
        Ok(run_id)
    })
    .await?;
    Ok((run_id, started))
}

/// Waits for a queued run and records how the fire ended.
async fn settle_prepared(
    store: Store,
    prepared: PreparedFire,
    run_id: i64,
    started: i64,
    advance_schedule: bool,
    patience: Duration,
) -> Result<TriggerFireResult, crate::ApiError> {
    let registration_id = prepared.registration.id.clone();
    let run = wait_for_run(store.clone(), run_id, patience).await?;
    let duration = duration_ms(&run, started);
    let status = fire_status(&run.state).to_owned();
    let ok = run.state == "succeeded";
    let outputs = if terminal_state(&run.state) {
        outputs_from_run(&run)
    } else {
        Value::Null
    };
    let preview = prepared.preview.clone();
    let registration = prepared.registration.clone();
    let error = if ok {
        None
    } else if terminal_state(&run.state) {
        Some(format!("run ended in {}", run.state))
    } else {
        Some(format!("run was still {} when the wait ended", run.state))
    };
    db(store, move |store| {
        store.record_trigger_event(
            &registration,
            TriggerEventDraft {
                status: if ok { "succeeded" } else { "failed" },
                run_id: Some(run_id),
                preview: Some(&preview),
                error: error.as_deref(),
                duration_ms: Some(duration),
            },
            now_ms(),
            advance_schedule,
        )
    })
    .await?;
    Ok(TriggerFireResult {
        ok,
        run_id,
        status,
        outputs,
        duration_ms: duration,
        registration_id,
        trigger_type: prepared.registration.trigger_type,
    })
}

async fn wait_for_run(
    store: Store,
    run_id: i64,
    patience: Duration,
) -> Result<reddington::model::RunView, crate::ApiError> {
    let begun = Instant::now();
    let deadline = begun + patience;
    loop {
        let view = db(store.clone(), move |store| {
            ExecutionQueue::run(store, run_id)
        })
        .await?;
        if terminal_state(&view.state) || Instant::now() >= deadline {
            return Ok(view);
        }
        // A long run is looked at less often than a short one.
        let pause = if begun.elapsed() < Duration::from_secs(2) {
            40
        } else {
            250
        };
        tokio::time::sleep(Duration::from_millis(pause)).await;
    }
}

async fn record_rejected(
    store: Store,
    registration: TriggerRegistration,
    reason: &str,
    preview: Option<String>,
) -> Result<(), crate::ApiError> {
    let reason = reason.to_owned();
    db(store, move |store| {
        store.record_trigger_event(
            &registration,
            TriggerEventDraft {
                status: "rejected",
                run_id: None,
                preview: preview.as_deref(),
                error: Some(&reason),
                duration_ms: Some(0),
            },
            now_ms(),
            false,
        )
    })
    .await?;
    Ok(())
}

pub async fn run_scheduler(store: Store) {
    loop {
        if let Err(_error) = tick_due(store.clone(), now_ms()).await {
            eprintln!("trigger scheduler could not fire due schedules");
        }
        tokio::time::sleep(TICK_INTERVAL).await;
    }
}

pub fn scheduler_enabled() -> bool {
    !matches!(
        std::env::var("REDDINGTON_TRIGGER_SCHEDULER").as_deref(),
        Ok("off") | Ok("0") | Ok("false")
    )
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    use crate::published_apps_api::stream_fixture::*;
    use crate::token_streams;
    use reddington::ops_guard::{self, Counter};
    use serde_json::Map;

    /// A webhook that answers as a stream, a call to it that was let in, and its run.
    async fn called(store: &Store, path: &str, run: i64) -> (String, PreparedFire, i64, i64) {
        let trigger = json!({
            "trigger_type": "webhook", "path": path, "method": "POST", "response_mode": "stream",
        });
        let workflow = publish(store, path, trigger);
        skip_to(store, path, run);
        let prepared = {
            let mut store = store.lock().unwrap();
            store
                .sync_workflow_triggers("default", &workflow, now_ms())
                .unwrap();
            let body = Value::Object(prompt());
            store
                .prepare_webhook_fire(path, "POST", Map::new(), Map::new(), body)
                .unwrap()
        };
        let Ok((run_id, started)) = submit_prepared(store.clone(), &prepared).await else {
            panic!("the call was not queued");
        };
        assert_eq!(run_id, run);
        (prepared.registration.id.clone(), prepared, run_id, started)
    }

    fn history(store: &Store, registration: &str) -> Vec<(String, Option<i64>)> {
        let store = store.lock().unwrap();
        let events = store.list_trigger_events(registration, 50).unwrap();
        events
            .into_iter()
            .map(|event| (event.status, event.run_id))
            .collect()
    }

    #[tokio::test]
    async fn a_webhook_caller_who_stays_and_reads_nothing_holds_neither_run_nor_history() {
        let _turn = STALLED_TURN.lock().await;
        let store = store();
        let (registration, prepared, run_id, started) = called(&store, "stall-hook", 21).await;
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        // The body of the response, held and never read: a caller who is
        // connected and takes nothing.
        let (outlet, body) = Outlet::open(Duration::from_millis(250));
        let writer = tokio::spawn(write_stream(
            store.clone(),
            prepared,
            run_id,
            started,
            outlet,
        ));
        // The model writes more than the queue holds.
        let steps = work(&store, run_id, words(40)).await;
        tokio::time::timeout(Duration::from_secs(20), writer)
            .await
            .expect("a caller who does not read held the stream's task")
            .unwrap();
        // The run was not stopped, and nothing in it ran twice.
        let run = store.lock().unwrap().run(run_id).unwrap();
        assert_eq!((run.state.as_str(), steps), ("succeeded", 2));
        assert!(
            store
                .lock()
                .unwrap()
                .claim("by-hand", now_ms())
                .unwrap()
                .is_none()
        );
        // The history says how the run ended, once.
        assert_eq!(
            history(&store, &registration),
            vec![("succeeded".to_owned(), Some(run_id))]
        );
        assert!(ops_guard::counted(Counter::StreamsStalled) > stalled);
        // Nothing follows the run's live text any more, and it is not kept.
        assert_eq!(token_streams::run_readers(run_id), None);
        // What was queued can be read; the stream then ends without `done`.
        let frames = read_all(body).await;
        assert_eq!(frames.len(), 8);
        assert_eq!(frames[0].name(), Some("run"));
        assert!(frames[1..].iter().all(|frame| frame.name() == Some("text")));
    }

    #[tokio::test]
    async fn a_webhook_caller_who_reads_gets_the_whole_answer_and_one_line_of_history() {
        let _turn = STALLED_TURN.lock().await;
        let store = store();
        let (registration, prepared, run_id, started) = called(&store, "read-hook", 22).await;
        let (outlet, body) = Outlet::open(Duration::from_millis(250));
        let reader = tokio::spawn(read_all(body));
        let writer = tokio::spawn(write_stream(
            store.clone(),
            prepared,
            run_id,
            started,
            outlet,
        ));
        assert_eq!(work(&store, run_id, words(40)).await, 2);
        writer.await.unwrap();
        let frames = reader.await.unwrap();
        let text: String = frames
            .iter()
            .filter(|frame| frame.name() == Some("text"))
            .map(|frame| frame.body()["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(text, words(40).concat().trim_end());
        assert_eq!(frames.first().unwrap().name(), Some("run"));
        let done = frames.last().unwrap();
        assert_eq!(
            (done.name(), &done.body()["ok"]),
            (Some("done"), &json!(true))
        );
        assert_eq!(
            history(&store, &registration),
            vec![("succeeded".to_owned(), Some(run_id))]
        );
        assert_eq!(token_streams::run_readers(run_id), None);
    }
}
