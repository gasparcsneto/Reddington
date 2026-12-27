//! HTTP admission for live webhook/schedule triggers and run history.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::published_apps::{duration_ms, terminal_state};
use reddington::studio_triggers::{
    PreparedFire, RunHistoryItem, TriggerEvent, TriggerEventDraft, TriggerFireResult, TriggerPatch,
    TriggerRegisterRequest, TriggerRegistration, TriggerSyncRequest, TriggerTestRequest,
    TriggerTickRequest, TriggerTickResult, authorize_webhook, fire_status, history_filters,
    outputs_from_run, parse_body, parse_query, query_limit, query_workspace_optional,
    sanitize_headers, schedule_payload,
};
use reddington::webhook_response::{Reply, ResponseMode, reply_from};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const RUN_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a run is followed after its webhook has already answered.
const FOLLOW_TIMEOUT: Duration = Duration::from_secs(600);
const TICK_INTERVAL: Duration = Duration::from_secs(1);

pub fn management_routes() -> Router<Store> {
    Router::new()
        .route("/api/triggers", get(list_triggers).post(register_or_sync))
        .route(
            "/api/triggers/sync",
            post(sync_triggers).layer(DefaultBodyLimit::max(256 * 1024)),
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
        .route("/api/runs/history", get(run_history))
}

pub fn public_routes() -> Router<Store> {
    Router::new().route(
        "/api/webhooks/{*webhook_path}",
        get(deliver_webhook_get)
            .post(deliver_webhook_post)
            .put(deliver_webhook_put)
            .patch(deliver_webhook_patch)
            .delete(deliver_webhook_delete)
            .layer(DefaultBodyLimit::max(64 * 1024)),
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
    let (workspace_id, status, trigger_type, limit) =
        history_filters(query.as_deref()).map_err(crate::ApiError::from)?;
    Ok(Json(
        db(store, move |store| {
            store.run_history(
                workspace_id.as_deref(),
                status.as_deref(),
                trigger_type.as_deref(),
                limit,
            )
        })
        .await?,
    ))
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

async fn deliver_webhook_get(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    deliver_webhook(
        store,
        webhook_path,
        Method::GET,
        query,
        headers,
        Bytes::new(),
    )
    .await
}

async fn deliver_webhook_post(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    deliver_webhook(store, webhook_path, Method::POST, query, headers, body).await
}

async fn deliver_webhook_put(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    deliver_webhook(store, webhook_path, Method::PUT, query, headers, body).await
}

async fn deliver_webhook_patch(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    deliver_webhook(store, webhook_path, Method::PATCH, query, headers, body).await
}

async fn deliver_webhook_delete(
    State(store): State<Store>,
    Path(webhook_path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    deliver_webhook(store, webhook_path, Method::DELETE, query, headers, body).await
}

async fn deliver_webhook(
    store: Store,
    webhook_path: String,
    method: Method,
    query: Option<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = webhook_path.trim_matches('/').to_owned();
    let registration = match db(store.clone(), {
        let path = path.clone();
        move |store| store.trigger_registration_by_path(&path)
    })
    .await
    {
        Ok(item) => item,
        Err(error) => return error.into_response(),
    };
    if !registration.enabled {
        let _ = record_rejected(store, registration, "trigger is paused", None).await;
        return json_error(StatusCode::CONFLICT, "paused", "Trigger is paused");
    }
    let secret = headers
        .get("x-reddington-secret")
        .and_then(|value| value.to_str().ok());
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    if authorize_webhook(&registration, secret, authorization).is_err() {
        let _ = record_rejected(store, registration, "unauthorized", None).await;
        return json_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Valid webhook secret required",
        );
    }
    let header_pairs = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|text| (name.as_str().to_owned(), text.to_owned()))
        })
        .collect::<Vec<_>>();
    let prepared = {
        let path = path.clone();
        let method_name = method.as_str().to_owned();
        let sanitized = sanitize_headers(&header_pairs);
        let query_map = parse_query(query.as_deref());
        let body_value = parse_body(&body);
        db(store.clone(), move |store| {
            store.prepare_webhook_fire(&path, &method_name, sanitized, query_map, body_value)
        })
        .await
    };
    match prepared {
        Ok(prepared) => match prepared.response_mode {
            ResponseMode::RunSummary => match execute_prepared(store, prepared, true).await {
                Ok(result) => Json(result).into_response(),
                Err(error) => error.into_response(),
            },
            ResponseMode::Immediately => answer_at_once(store, prepared).await,
            ResponseMode::RespondNode => answer_from_step(store, prepared).await,
        },
        Err(error) => {
            if matches!(error.0, Error::Conflict(_)) {
                return json_error(StatusCode::CONFLICT, "paused", "Trigger is paused");
            }
            error.into_response()
        }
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
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

/// The reply of the first `respond` step that has finished, in document order.
fn first_reply(run: &reddington::model::RunView, respond_nodes: &[String]) -> Option<Reply> {
    respond_nodes.iter().find_map(|node| {
        run.steps
            .iter()
            .find(|step| &step.node_id == node && step.state == "succeeded")
            .and_then(|step| step.output.as_ref())
            .and_then(reply_from)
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

async fn answer_from_step(store: Store, prepared: PreparedFire) -> Response {
    let (run_id, started) = match submit_prepared(store.clone(), &prepared).await {
        Ok(queued) => queued,
        Err(error) => return error.into_response(),
    };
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
        if let Some(reply) = first_reply(&view, &prepared.respond_nodes) {
            // The workflow may go on after it has answered.
            follow(store, prepared, run_id, started);
            return reply_response(reply);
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
            response_mode: ResponseMode::RunSummary,
            respond_nodes: Vec::new(),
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
    let workflow_id = prepared.workflow_id.clone();
    let input = prepared.input.clone();
    let run_id = db(store, move |store| {
        store.submit_trigger_run(&workflow_id, input, &source, started)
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
