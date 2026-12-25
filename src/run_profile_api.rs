//! HTTP admission for canvas execution profiles.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::run_profile::RunProfile;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/runs/{id}/profile", get(run_profile))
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

async fn run_profile(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<RunProfile>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.run_profile(id)).await?))
}
