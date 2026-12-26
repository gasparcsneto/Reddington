//! HTTP reads for run ceilings and the release gate.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::release_gate::GateStatus;
use reddington::run_limits::RunLimitsView;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/limits", get(run_limits))
        .route("/api/workflows/{id}/release-gate", get(release_gate))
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

async fn run_limits(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<RunLimitsView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.run_limits_view(id)).await?,
    ))
}

async fn release_gate(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<GateStatus>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.release_gate(&id, &workspace_id)).await?,
    ))
}
