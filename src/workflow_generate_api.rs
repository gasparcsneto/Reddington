//! HTTP admission for natural-language workflow generation.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_generate::{
    GenerateRequest, GenerateResponse, dispatch_request, normalize_provider_graph,
    planner_response, provider_prompt, provider_reachable,
};
use reddington::workflow_model;

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/workflows/generate",
        post(generate_workflow).layer(DefaultBodyLimit::max(256 * 1024)),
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

async fn generate_workflow(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<GenerateRequest>,
) -> ApiResult<Json<GenerateResponse>> {
    operator(&access, &identity)?;
    request.validate()?;
    let workspace_id = request.workspace_id.clone();
    let provider_id = request.provider_id.clone();
    let prepared = db(store.clone(), move |store| {
        store.require_workspace(&workspace_id)?;
        let providers = store.list_model_providers()?;
        let provider = match provider_id.as_deref() {
            Some(id) => store.model_provider(id).ok(),
            None => None,
        };
        Ok((providers, provider))
    })
    .await?;
    let (providers, provider) = prepared;
    if let Some(provider) = provider.filter(provider_reachable) {
        let prompt = provider_prompt(&request.prompt, &providers);
        if let Ok(reply) = workflow_model::dispatch(&dispatch_request(&provider, &prompt)).await
            && let Ok(generated) = normalize_provider_graph(&reply, &request, &providers)
        {
            return Ok(Json(generated));
        }
    }
    Ok(Json(planner_response(&request, &providers)?))
}
