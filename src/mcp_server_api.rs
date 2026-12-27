//! Published workflows over the Model Context Protocol (Streamable HTTP).
//!
//! Two endpoints, each answered with one plain JSON message per POST:
//! - `POST /mcp` lists every published workflow of a workspace as a tool.
//!   It is part of the Studio's own API: with sign-in on it needs an editor,
//!   a person's session or an API key.
//! - `POST /mcp/{slug}` serves one published workflow to a caller from
//!   outside, under the key of that publication, like `/api/run/{slug}`.
//!
//! No stream is offered (GET answers 405) and no session is kept.
use crate::identity::{self, Access};
use crate::{Store, db, now_ms};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::mcp_server::{
    self as mcp, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, Incoming, METHOD_NOT_FOUND,
    RUN_RESULT_TOOL, RpcError,
};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::published_apps::{PublishedApp, authorize_published_app, normalize_run_payload};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// How long a tool call waits for its run. Under the minute after which
/// common clients give a request up, so the caller gets a reference to the run
/// instead of a timeout of its own.
const CALL_WAIT: Duration = Duration::from_secs(50);
const BODY_LIMIT: usize = 64 * 1024;

pub fn management_routes() -> Router<Store> {
    Router::new().route(
        "/mcp",
        post(workspace_endpoint)
            .get(no_stream)
            .delete(no_stream)
            .layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
}

pub fn public_routes() -> Router<Store> {
    Router::new().route(
        "/mcp/{slug}",
        post(app_endpoint)
            .get(no_stream)
            .delete(no_stream)
            .layer(DefaultBodyLimit::max(BODY_LIMIT)),
    )
}

/// GET would open a stream and DELETE would end a session; there is neither.
async fn no_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

fn rpc(status: StatusCode, body: Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}

fn refused(status: StatusCode, error: &RpcError) -> Response {
    rpc(status, mcp::refusal(&Value::Null, error))
}

fn unauthorized() -> Response {
    let mut response = refused(
        StatusCode::UNAUTHORIZED,
        &RpcError::new(INVALID_REQUEST, "a valid bearer token is required"),
    );
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, "Bearer".parse().unwrap());
    response
}

/// Every published workflow of a workspace, for a member of the Studio.
async fn workspace_endpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    // An agent profile's session is not a member of the Studio.
    if !access.operator() || (identity.is_some() && !access.authenticated_operator()) {
        return crate::ApiError::from(Error::Forbidden).into_response();
    }
    let workspace = match crate::studio_live_api::query_workspace(query.as_deref()) {
        Ok(workspace) => workspace,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    let apps = db(store.clone(), move |store| {
        store.list_published_apps(&workspace)
    })
    .await;
    match apps {
        Ok(apps) => serve(store, apps, &headers, &body).await,
        Err(error) => error.into_response(),
    }
}

/// One published workflow, for whoever holds its key.
async fn app_endpoint(
    State(store): State<Store>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let app = match db(store.clone(), move |store| {
        store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(error) => return error.into_response(),
    };
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if authorize_published_app(&app, authorization).is_err() {
        return unauthorized();
    }
    serve(store, vec![app], &headers, &body).await
}

/// Answers one message for the published workflows the endpoint serves.
async fn serve(
    store: Store,
    apps: Vec<PublishedApp>,
    headers: &HeaderMap,
    body: &[u8],
) -> Response {
    let version = headers
        .get("mcp-protocol-version")
        .map(|value| value.to_str().unwrap_or(""));
    if !mcp::header_version_ok(version) {
        return refused(
            StatusCode::BAD_REQUEST,
            &RpcError::new(
                INVALID_REQUEST,
                format!(
                    "unsupported MCP-Protocol-Version; this server answers {}",
                    mcp::VERSIONS.join(", ")
                ),
            ),
        );
    }
    let (id, method, params) = match mcp::parse(body) {
        Ok(Incoming::Request { id, method, params }) => (id, method, params),
        // Nothing to answer: accepted, with no body.
        Ok(Incoming::Notification { .. } | Incoming::Response) => {
            return StatusCode::ACCEPTED.into_response();
        }
        Err(error) => return refused(StatusCode::BAD_REQUEST, &error),
    };
    let result = match method.as_str() {
        "initialize" => Ok(mcp::initialize(&params, env!("CARGO_PKG_VERSION"))),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(mcp::tool_list(&apps)),
        "tools/call" => call(store, &apps, &params).await,
        _ => Err(RpcError::new(
            METHOD_NOT_FOUND,
            format!("this server has no method {method}"),
        )),
    };
    rpc(
        StatusCode::OK,
        match result {
            Ok(result) => mcp::answer(&id, result),
            Err(error) => mcp::refusal(&id, &error),
        },
    )
}

fn storage(error: crate::ApiError) -> RpcError {
    match error.0 {
        Error::Invalid(message) => RpcError::new(INVALID_PARAMS, message),
        _ => RpcError::new(INTERNAL_ERROR, "the server could not do this"),
    }
}

/// `tools/call`: runs a published workflow and waits for it, or reads the
/// result of a run an earlier call started.
async fn call(store: Store, apps: &[PublishedApp], params: &Value) -> Result<Value, RpcError> {
    let (name, arguments) = mcp::call_params(params)?;
    if name == RUN_RESULT_TOOL {
        let run_ref = mcp::run_ref_argument(&arguments)?;
        let workflows: Vec<String> = apps.iter().map(|app| app.workflow_id.clone()).collect();
        return match db(store, {
            let run_ref = run_ref.clone();
            move |store| store.mcp_started_run(&run_ref, &workflows)
        })
        .await
        {
            Ok(run) => Ok(mcp::run_result(&run, &run_ref, None)),
            Err(error) if matches!(error.0, Error::NotFound) => Ok(mcp::tool_error(
                "No run of a tool of this server has this run_ref.",
            )),
            Err(error) => Err(storage(error)),
        };
    }
    let Some(app) = apps.iter().find(|app| app.slug == name).cloned() else {
        return Err(RpcError::new(
            INVALID_PARAMS,
            format!("Unknown tool: {name}"),
        ));
    };
    let payload = normalize_run_payload(arguments)
        .map_err(|error| RpcError::new(INVALID_PARAMS, error.to_string()))?;
    let started = now_ms();
    let run_ref = mcp::fresh_run_ref()
        .map_err(|_| RpcError::new(INTERNAL_ERROR, "the server could not do this"))?;
    let admission = db(store.clone(), {
        let app = app.clone();
        let run_ref = run_ref.clone();
        move |store| store.submit_mcp_run(&app, payload, started, &run_ref)
    })
    .await;
    let run_id = match admission {
        Ok(admission) => admission.run_id,
        // The tool is there and the arguments are fine; it cannot run now
        // (held to tests that no revision passed, or the queue is full).
        Err(error) if matches!(error.0, Error::Conflict(_) | Error::Capacity) => {
            return Ok(mcp::tool_error(format!(
                "The workflow was not run: {}.",
                error.0
            )));
        }
        Err(error) => return Err(storage(error)),
    };
    let deadline = Instant::now() + CALL_WAIT;
    let run = loop {
        let run = db(store.clone(), move |store| store.run(run_id))
            .await
            .map_err(storage)?;
        if !mcp::worth_waiting(&run.state) || Instant::now() >= deadline {
            break run;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    };
    // The count of the publication; a failure to count does not undo the run.
    let slug = app.slug.clone();
    let _ = db(store, move |store| {
        store.record_published_invocation(&slug, now_ms())
    })
    .await;
    Ok(mcp::run_result(&run, &run_ref, Some(CALL_WAIT.as_secs())))
}
