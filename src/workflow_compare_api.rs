//! Studio HTTP admission for compare / arena results and winner picks.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_compare::{CompareRunView, WinnerPick};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/comparisons", get(list_comparisons))
        .route(
            "/api/runs/{id}/comparisons/{node_id}/winner",
            post(pick_winner),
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

async fn list_comparisons(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<CompareRunView>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.compare_results(id)).await?,
    ))
}

async fn pick_winner(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, node_id)): Path<(i64, String)>,
    Json(request): Json<WinnerPick>,
) -> ApiResult<Json<CompareRunView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.pick_compare_winner(id, &node_id, &request.candidate_id, crate::now_ms())
        })
        .await?,
    ))
}
