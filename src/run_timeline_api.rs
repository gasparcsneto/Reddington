//! HTTP admission for visual execution replay timelines.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::run_timeline::RunTimeline;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/runs/{id}/timeline", get(run_timeline))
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

async fn run_timeline(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<RunTimeline>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.run_timeline(id)).await?))
}
