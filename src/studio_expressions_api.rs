//! HTTP admission for expression preview and upstream field discovery.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_expressions::{
    PreviewRequest, PreviewResponse, UpstreamFields, UpstreamSample,
};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/expressions/preview", post(preview_expression))
        .route("/api/expressions/functions", get(functions))
        .route(
            "/api/workflows/{workflow_id}/nodes/{node_id}/upstream-fields",
            get(upstream_fields),
        )
        .route(
            "/api/workflows/{workflow_id}/nodes/{node_id}/upstream-sample",
            get(upstream_sample),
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

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let name = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if name == key {
            return Some(value.replace('+', " "));
        }
    }
    None
}

/// The functions a token can take (`{{input.name | upper}}`), for the picker.
async fn functions(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    Ok(Json(serde_json::json!({
        "functions": reddington::expression_filters::catalog(),
        "max_per_token": reddington::expression_filters::MAX_CALLS,
        "clock": ["$now", "$today"],
    })))
}

async fn preview_expression(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<PreviewRequest>,
) -> ApiResult<Json<PreviewResponse>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.preview_expression(&request)).await?,
    ))
}

async fn upstream_fields(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((workflow_id, node_id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<UpstreamFields>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    Ok(Json(
        db(store, move |store| {
            store.upstream_fields(&workflow_id, &node_id, workspace_id.as_deref())
        })
        .await?,
    ))
}

async fn upstream_sample(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((workflow_id, node_id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<UpstreamSample>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let source_node = query_value(query.as_deref(), "source_node");
    Ok(Json(
        db(store, move |store| {
            store.upstream_sample(
                &workflow_id,
                &node_id,
                workspace_id.as_deref(),
                source_node.as_deref(),
            )
        })
        .await?,
    ))
}
