//! HTTP admission for agent and crew step traces.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::run_agent_steps::AgentStepList;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/runs/{id}/agent-steps", get(list_agent_steps))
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

async fn list_agent_steps(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<AgentStepList>> {
    operator(&access, &identity)?;
    let node_id = crate::studio_live_api::query_value(query.as_deref(), "node_id");
    Ok(Json(
        db(store, move |store| {
            store.list_agent_steps(id, node_id.as_deref())
        })
        .await?,
    ))
}
