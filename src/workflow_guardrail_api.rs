//! HTTP admission for guardrail policy dry-runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_guardrail::{GuardrailTestRequest, GuardrailTestResponse};

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/nodes/guardrail/test",
        post(test_guardrail).layer(DefaultBodyLimit::max(64 * 1024)),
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

async fn test_guardrail(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<GuardrailTestRequest>,
) -> ApiResult<Json<GuardrailTestResponse>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            reddington::workflow_guardrail::test_policy(store, &request)
        })
        .await?,
    ))
}
