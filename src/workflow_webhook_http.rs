//! Opt-in, loopback-only HTTP surface for local workflow webhooks.
use crate::profile_resource_api::{HttpResult, Operator, body, clock, pagination};
use crate::{ApiError, Store, db, now_ms};
use axum::body::Body;
use axum::extract::{
    ConnectInfo, DefaultBodyLimit, Path, RawQuery, Request, State, rejection::PathRejection,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Extension, Json, Router};
use futures_util::StreamExt;
use reddington::model::{Error, valid_id};
use reddington::workflow_webhook::{
    MAX_BODY_BYTES, WebhookCredential, WorkflowWebhook, WorkflowWebhookCommand, WorkflowWebhookPage,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::ffi::OsStr;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

const MAX_IN_FLIGHT: usize = 8;
const BODY_TIMEOUT: Duration = Duration::from_secs(5);
const CONFIG: &str = "REDDINGTON_WORKFLOW_WEBHOOKS";
const INVALID_MANAGEMENT: &str = "Invalid webhook management request";

pub fn load(authenticated: bool) -> Result<bool, &'static str> {
    let value = std::env::var_os(CONFIG);
    enabled(value.as_deref(), authenticated)
}

fn enabled(value: Option<&OsStr>, authenticated: bool) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value == "off" => Ok(false),
        Some(value) if value == "local" && authenticated => Ok(true),
        Some(value) if value == "local" => Err("workflow webhooks require operator authentication"),
        _ => Err("REDDINGTON_WORKFLOW_WEBHOOKS must be off or local"),
    }
}

pub fn management_routes(enabled: bool) -> Router<Store> {
    let routes = Router::new().route(
        "/api/workflow-webhook-mode",
        get(move |_: Operator| async move { Json(json!({ "enabled": enabled })) }),
    );
    if !enabled {
        return routes;
    }
    routes
        .route(
            "/api/workflow-webhooks",
            get(list).post(create).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/api/workflow-webhooks/{endpoint}", get(read))
        .route(
            "/api/workflow-webhooks/{endpoint}/commands",
            post(change).layer(DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/runs/{id}/waits/{node_id}/webhook-grant",
            put(grant_wait)
                .layer(DefaultBodyLimit::max(8 * 1024))
                .merge(delete(revoke_wait).layer(DefaultBodyLimit::max(1024))),
        )
}

/// Where the deliveries of local workflow webhooks arrive. These share the
/// `/api/webhooks/` prefix with the Studio's triggers and never answer a page
/// served elsewhere: the origin guard reads this to keep them apart.
pub(crate) const DELIVERY_PREFIX: &str = "/api/webhooks/local/v1/";

pub fn delivery_routes(enabled: bool) -> Router<Store> {
    if !enabled {
        return Router::new();
    }
    Router::new()
        .route(&format!("{DELIVERY_PREFIX}{{endpoint}}"), post(deliver))
        .route(
            "/api/webhooks/local/v1/waits/{id}/{node_id}",
            post(deliver_wait),
        )
        .layer(Extension(Arc::new(Semaphore::new(MAX_IN_FLIGHT))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    endpoint: String,
    workflow_id: String,
    publication: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Command {
    Enable,
    Rotate,
    Revoke,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_generation: i64,
    command: Command,
}

#[derive(Serialize)]
struct Management {
    webhook: WorkflowWebhook,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential: Option<Box<str>>,
}

async fn list(
    operator: Operator,
    State(store): State<Store>,
    RawQuery(query): RawQuery,
) -> HttpResult<Json<WorkflowWebhookPage>> {
    let (after, limit) = pagination(query.as_deref(), "invalid webhook page")?;
    let after = after.map(str::to_owned);
    operator
        .run(store, move |store, scope, _| {
            store.workflow_webhooks(scope, after.as_deref(), limit)
        })
        .await
        .map(Json)
}

async fn create(
    operator: Operator,
    State(store): State<Store>,
    request: Request,
) -> HttpResult<(StatusCode, Json<Management>)> {
    let draft: Draft = body(request, INVALID_MANAGEMENT).await?;
    operator
        .run(store, move |store, scope, access| {
            let credential = WebhookCredential::issue()?;
            let webhook = store.create_workflow_webhook(
                scope,
                &draft.endpoint,
                &draft.workflow_id,
                draft.publication,
                &credential,
                || clock(access),
            )?;
            Ok(Management {
                webhook,
                credential: Some(credential.into_token()),
            })
        })
        .await
        .map(|created| (StatusCode::CREATED, Json(created)))
}

async fn read(
    operator: Operator,
    State(store): State<Store>,
    Path(endpoint): Path<String>,
) -> HttpResult<Json<Management>> {
    operator
        .run(store, move |store, scope, _| {
            let webhook = store.workflow_webhook(scope, &endpoint)?;
            Ok(Management {
                webhook,
                credential: None,
            })
        })
        .await
        .map(Json)
}

async fn change(
    operator: Operator,
    State(store): State<Store>,
    Path(endpoint): Path<String>,
    request: Request,
) -> HttpResult<Json<Management>> {
    let update: Update = body(request, INVALID_MANAGEMENT).await?;
    operator
        .run(store, move |store, scope, access| {
            let mut apply = |command| {
                store.change_workflow_webhook(
                    scope,
                    &endpoint,
                    update.expected_generation,
                    command,
                    || clock(access),
                )
            };
            let (webhook, credential) = match update.command {
                Command::Enable => (apply(WorkflowWebhookCommand::Enable)?, None),
                Command::Revoke => (apply(WorkflowWebhookCommand::Revoke)?, None),
                Command::Rotate => {
                    let issued = WebhookCredential::issue()?;
                    let webhook = apply(WorkflowWebhookCommand::Rotate(&issued))?;
                    (webhook, Some(issued.into_token()))
                }
            };
            Ok(Management {
                webhook,
                credential,
            })
        })
        .await
        .map(Json)
}

struct Rejected(StatusCode, &'static str);

impl IntoResponse for Rejected {
    fn into_response(self) -> Response {
        (
            self.0,
            [(header::CONNECTION, HeaderValue::from_static("close"))],
            Json(json!({"error":self.1})),
        )
            .into_response()
    }
}

const INVALID: Rejected = Rejected(StatusCode::BAD_REQUEST, "invalid_webhook_request");
const UNAUTHENTICATED: Rejected = Rejected(StatusCode::UNAUTHORIZED, "webhook_unauthenticated");
const UNAVAILABLE: Rejected = Rejected(StatusCode::NOT_FOUND, "webhook_unavailable");
const TOO_LARGE: Rejected = Rejected(StatusCode::PAYLOAD_TOO_LARGE, "webhook_body_limit");
const STORAGE: Rejected = Rejected(
    StatusCode::INTERNAL_SERVER_ERROR,
    "webhook_storage_unavailable",
);

fn field<'a>(
    headers: &'a HeaderMap,
    name: &str,
    rejection: Rejected,
) -> Result<Option<&'a str>, Rejected> {
    let values = headers.get_all(name);
    let mut entries = values.iter();
    match (entries.next(), entries.next()) {
        (Some(value), None) => value.to_str().map(Some).map_err(|_| rejection),
        (None, _) => Ok(None),
        _ => Err(rejection),
    }
}

fn request_credential(headers: &HeaderMap) -> Result<(&str, WebhookCredential), Rejected> {
    field(headers, "host", INVALID)?.ok_or(INVALID)?;
    field(headers, "origin", INVALID)?;
    if [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
    ]
    .iter()
    .any(|name| headers.contains_key(*name))
    {
        return Err(INVALID);
    }
    let media = field(headers, "content-type", INVALID)?;
    if !media.is_some_and(|media| media.eq_ignore_ascii_case("application/json"))
        || headers.contains_key(header::CONTENT_ENCODING)
    {
        return Err(Rejected(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "webhook_media_type",
        ));
    }
    if let Some(length) = field(headers, "content-length", INVALID)? {
        let length: u64 = length.parse().map_err(|_| INVALID)?;
        if length > MAX_BODY_BYTES as u64 {
            return Err(TOO_LARGE);
        }
    }
    let header = field(headers, "authorization", UNAUTHENTICATED)?.ok_or(UNAUTHENTICATED)?;
    let (scheme, token) = header.split_once(' ').ok_or(UNAUTHENTICATED)?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return Err(UNAUTHENTICATED);
    }
    let credential = WebhookCredential::parse(token).map_err(|_| UNAUTHENTICATED)?;
    Ok((token, credential))
}

fn request_metadata(headers: &HeaderMap) -> Result<(&str, WebhookCredential), Rejected> {
    let (token, credential) = request_credential(headers)?;
    let key = field(headers, "idempotency-key", INVALID)?
        .filter(|key| valid_id(key) && !key.contains(token))
        .ok_or(INVALID)?;
    Ok((key, credential))
}

async fn read_event(body: Body) -> Result<Vec<u8>, Rejected> {
    let mut stream = body.into_data_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| INVALID)?;
        if chunk.len() > MAX_BODY_BYTES - bytes.len() {
            return Err(TOO_LARGE);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn check_peer(request: &Request) -> Result<(), Rejected> {
    if request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|peer| peer.0.ip().is_loopback())
    {
        Ok(())
    } else {
        Err(UNAVAILABLE)
    }
}

async fn deliver(
    State(store): State<Store>,
    Extension(slots): Extension<Arc<Semaphore>>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Response, Rejected> {
    check_peer(&request)?;
    let Path(endpoint) = path.map_err(|_| INVALID)?;
    if request.uri().query().is_some() || !valid_id(&endpoint) {
        return Err(INVALID);
    }
    let (key, credential) = request_metadata(request.headers())?;
    let key = key.to_owned();
    let permit = slots
        .try_acquire_owned()
        .map_err(|_| Rejected(StatusCode::TOO_MANY_REQUESTS, "webhook_capacity"))?;
    let (authorization, permit) = db(store.clone(), move |store| {
        let authorization = store.authorize_workflow_webhook(true, &endpoint, credential)?;
        Ok((authorization, permit))
    })
    .await
    .map_err(|ApiError(error)| match error {
        Error::Forbidden => UNAUTHENTICATED,
        _ => STORAGE,
    })?;
    let bytes = tokio::time::timeout(BODY_TIMEOUT, read_event(request.into_body()))
        .await
        .map_err(|_| Rejected(StatusCode::REQUEST_TIMEOUT, "webhook_body_timeout"))??;
    let receipt = db(store, move |store| {
        let _permit = permit;
        store.admit_workflow_webhook(true, &authorization, &key, &bytes, || Ok(now_ms()))
    })
    .await
    .map_err(|ApiError(error)| match error {
        Error::Forbidden => UNAUTHENTICATED,
        Error::Conflict(_) => Rejected(StatusCode::CONFLICT, "webhook_idempotency_conflict"),
        Error::Capacity => Rejected(StatusCode::TOO_MANY_REQUESTS, "workflow_capacity"),
        Error::Invalid(reason) if reason == "payload exceeds 64 KiB" => TOO_LARGE,
        Error::Invalid(_) => Rejected(StatusCode::BAD_REQUEST, "invalid_webhook_event"),
        _ => STORAGE,
    })?;
    let status = if receipt.reused {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((status, Json(receipt)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitGrant {
    workspace_id: String,
    verifier: String,
    ttl_ms: i64,
    #[serde(default)]
    response: reddington::workflow_wait_webhook::WaitWebhookReply,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitRevocation {
    workspace_id: String,
}

fn parse_verifier(text: &str) -> Result<[u8; 32], Error> {
    let invalid = || Error::Invalid("invalid wait webhook verifier".into());
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let mut decoded = [0; 32];
    for (index, byte) in decoded.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).map_err(|_| invalid())?;
    }
    Ok(decoded)
}

async fn grant_wait(
    operator: Operator,
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    request: Request,
) -> HttpResult<impl IntoResponse> {
    let grant: WaitGrant = body(request, "invalid wait webhook grant").await?;
    let verifier =
        parse_verifier(&grant.verifier).map_err(|error| ApiError(error).into_response())?;
    operator
        .run(store, move |store, _, access| {
            store.grant_wait_webhook(
                run,
                &node,
                &grant.workspace_id,
                &verifier,
                reddington::workflow_wait_webhook::WaitWebhookOptions {
                    ttl_ms: grant.ttl_ms,
                    response: grant.response,
                },
                || clock(access),
            )
        })
        .await
        .map(|grant| {
            (
                StatusCode::CREATED,
                [(header::CACHE_CONTROL, "no-store")],
                Json(grant),
            )
        })
}

async fn revoke_wait(
    operator: Operator,
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    request: Request,
) -> HttpResult<StatusCode> {
    let revoke: WaitRevocation = body(request, "invalid wait webhook revocation").await?;
    operator
        .run(store, move |store, _, access| {
            clock(access)?;
            store.revoke_wait_webhook(run, &node, &revoke.workspace_id)
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn deliver_wait(
    State(store): State<Store>,
    Extension(slots): Extension<Arc<Semaphore>>,
    path: Result<Path<(i64, String)>, PathRejection>,
    request: Request,
) -> Result<Response, Rejected> {
    check_peer(&request)?;
    if !crate::trusted_origin(request.headers()) {
        return Err(UNAVAILABLE);
    }
    let Path((run, node)) = path.map_err(|_| INVALID)?;
    if run <= 0 || request.uri().query().is_some() || !valid_id(&node) {
        return Err(INVALID);
    }
    let (_, credential) = request_credential(request.headers())?;
    let permit = slots
        .try_acquire_owned()
        .map_err(|_| Rejected(StatusCode::TOO_MANY_REQUESTS, "webhook_capacity"))?;
    let (node, credential, permit) = db(store.clone(), move |store| {
        store.authorize_wait_webhook(run, &node, &credential, now_ms())?;
        Ok((node, credential, permit))
    })
    .await
    .map_err(wait_rejection)?;
    let bytes = tokio::time::timeout(BODY_TIMEOUT, read_event(request.into_body()))
        .await
        .map_err(|_| Rejected(StatusCode::REQUEST_TIMEOUT, "webhook_body_timeout"))??;
    let reply = db(store, move |store| {
        let _permit = permit;
        store.deliver_wait_webhook(run, &node, &credential, &bytes, now_ms)
    })
    .await
    .map_err(wait_rejection)?;
    let status = StatusCode::from_u16(reply.status).map_err(|_| STORAGE)?;
    let cache = [(header::CACHE_CONTROL, "no-store")];
    Ok(match reply.body {
        Some(body) => (status, cache, Json(body)).into_response(),
        None => (status, cache).into_response(),
    })
}

fn wait_rejection(ApiError(error): ApiError) -> Rejected {
    match error {
        Error::Forbidden | Error::NotFound | Error::Conflict(_) => UNAUTHENTICATED,
        Error::Invalid(_) => INVALID,
        _ => STORAGE,
    }
}
