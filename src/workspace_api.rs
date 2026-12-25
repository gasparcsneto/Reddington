//! Studio HTTP admission for autonomous routines and workspace memory.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::{Error, Payload};
use reddington::workspace_memory::{MemoryDraft, MemoryEntry, MemoryQuery, MemoryUpdate};
use reddington::workspace_routines::{
    RoutineDraft, RoutineRunResult, RoutineRunView, RoutineUpdate, RoutineView,
    verify_webhook_secret,
};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/routines",
            get(list_routines)
                .post(create_routine)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/routines/{id}",
            get(read_routine)
                .put(update_routine)
                .delete(delete_routine)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/routines/{id}/enable", post(enable_routine))
        .route("/api/routines/{id}/disable", post(disable_routine))
        .route(
            "/api/routines/{id}/run",
            post(run_routine).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/routines/{id}/plan", post(plan_routine))
        .route("/api/routines/{id}/runs", get(routine_runs))
        .route(
            "/api/workspace-memory",
            get(list_memory)
                .post(create_memory)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/workspace-memory/search",
            post(search_memory).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/workspace-memory/{id}",
            get(read_memory)
                .put(update_memory)
                .delete(delete_memory)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
}

pub fn webhook_routes() -> Router<Store> {
    Router::new().route(
        "/hooks/routines/{*path}",
        get(deliver_webhook)
            .post(deliver_webhook)
            .put(deliver_webhook)
            .patch(deliver_webhook)
            .delete(deliver_webhook)
            .layer(DefaultBodyLimit::max(32 * 1024)),
    )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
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
    Ok(actor.to_owned())
}

async fn list_routines(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<RoutineView>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_workspace_routines_in(&workspace_id)
        })
        .await?,
    ))
}

async fn read_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<RoutineView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.workspace_routine(&id)).await?,
    ))
}

async fn create_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<RoutineDraft>,
) -> ApiResult<(StatusCode, Json<RoutineView>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let created = db(store, move |store| {
        store.create_workspace_routine_in(draft, &workspace_id, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<RoutineUpdate>,
) -> ApiResult<Json<RoutineView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_workspace_routine(&id, update, now_ms())
        })
        .await?,
    ))
}

async fn delete_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_workspace_routine(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn enable_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<RoutineView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.set_workspace_routine_enabled(&id, true, now_ms())
        })
        .await?,
    ))
}

async fn disable_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<RoutineView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.set_workspace_routine_enabled(&id, false, now_ms())
        })
        .await?,
    ))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRequest {
    #[serde(default)]
    input: Payload,
}

async fn run_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<RunRequest>,
) -> ApiResult<Json<RoutineRunResult>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.run_workspace_routine(&id, "manual", request.input, now_ms())
        })
        .await?,
    ))
}

async fn plan_routine(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<RoutineRunResult>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.plan_workspace_routine(&id, now_ms())
        })
        .await?,
    ))
}

async fn routine_runs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<RoutineRunView>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.list_workspace_routine_runs(&id, 50, now_ms())
        })
        .await?,
    ))
}

async fn list_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<MemoryEntry>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_workspace_memory(&MemoryQuery {
                limit: Some(100),
                workspace_id: Some(workspace_id),
                ..MemoryQuery::default()
            })
        })
        .await?,
    ))
}

async fn search_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(raw): RawQuery,
    Json(mut query): Json<MemoryQuery>,
) -> ApiResult<Json<Vec<MemoryEntry>>> {
    operator(&access, &identity)?;
    if query.workspace_id.is_none() {
        query.workspace_id = Some(crate::studio_live_api::query_workspace(raw.as_deref())?);
    }
    Ok(Json(
        db(store, move |store| store.list_workspace_memory(&query)).await?,
    ))
}

async fn read_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<MemoryEntry>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.workspace_memory(&id)).await?,
    ))
}

async fn create_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<MemoryDraft>,
) -> ApiResult<(StatusCode, Json<MemoryEntry>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let created = db(store, move |store| {
        store.upsert_workspace_memory_in(draft, &workspace_id, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<MemoryUpdate>,
) -> ApiResult<Json<MemoryEntry>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_workspace_memory(&id, update, now_ms())
        })
        .await?,
    ))
}

async fn delete_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_workspace_memory(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn deliver_webhook(
    State(store): State<Store>,
    Path(path): Path<String>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    let method_name = method.as_str().to_owned();
    let secret = headers
        .get("x-reddington-secret")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let extra = match body {
        Some(Json(Value::Object(map))) => map,
        Some(Json(_)) => {
            return Err(Error::Invalid("webhook body must be a JSON object".into()).into());
        }
        None => Payload::new(),
    };
    let result = db(store, move |store| {
        let routine = store.webhook_routine(&path, &method_name)?;
        verify_webhook_secret(&routine, secret.as_deref())?;
        store.run_workspace_routine(&routine.id, "webhook", extra, now_ms())
    })
    .await?;
    Ok(Json(json!({
        "routine_id": result.routine.id,
        "run_id": result.run_id,
        "status": result.history.status,
    })))
}
