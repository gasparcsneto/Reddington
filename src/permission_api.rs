//! Studio HTTP admission for permission modes, dry-run plans, and the visual navigator.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms, query_integer};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::permission::{
    ExecutionPlan, NavigatorCatalog, PermissionGate, PermissionModeUpdate, PermissionModeView,
};
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/navigator", get(navigator))
        .route(
            "/api/workflows/{id}/permission-mode",
            get(read_mode)
                .put(update_mode)
                .layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/api/workflows/{id}/plan",
            post(plan).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/runs/{id}/permission-gates", get(gates))
        .route(
            "/api/runs/{id}/steps/{node}/permission-approval",
            post(approve),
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

async fn navigator(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<NavigatorCatalog>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.navigator_catalog_in(&workspace_id)
        })
        .await?,
    ))
}

async fn read_mode(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<PermissionModeView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.permission_mode(&id)).await?,
    ))
}

async fn update_mode(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<PermissionModeUpdate>,
) -> ApiResult<Json<PermissionModeView>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_permission_mode(&id, update, &actor, now_ms())
        })
        .await?,
    ))
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRequest {
    #[serde(default)]
    revision: Option<i64>,
}

async fn plan(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(request): Json<PlanRequest>,
) -> ApiResult<Json<ExecutionPlan>> {
    operator(&access, &identity)?;
    let revision = match request.revision {
        Some(revision) => Some(revision),
        None => query_integer(query, "revision")?,
    };
    Ok(Json(
        db(store, move |store| store.plan_workflow(&id, revision)).await?,
    ))
}

async fn gates(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<PermissionGate>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.permission_gates(id)).await?,
    ))
}

async fn approve(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, node)): Path<(i64, String)>,
) -> ApiResult<(StatusCode, Json<PermissionGate>)> {
    let actor = operator(&access, &identity)?;
    let gate = db(store, move |store| {
        store.approve_permission_gate(id, &node, &actor, now_ms())
    })
    .await?;
    Ok((StatusCode::OK, Json(gate)))
}
