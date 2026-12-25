//! HTTP admission for workflow preflight health checks.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_preflight::{PreflightReport, PreflightRequest};

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/workflows/preflight",
        post(preflight).layer(DefaultBodyLimit::max(256 * 1024)),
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

async fn preflight(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<PreflightRequest>,
) -> ApiResult<Json<PreflightReport>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.preflight_workflow(&request)).await?,
    ))
}
