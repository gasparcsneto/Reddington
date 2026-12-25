//! HTTP admission for model endpoint discovery and one-click import.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::model_discovery::{
    DiscoverRequest, DiscoverResponse, ImportRequest, ImportResponse, discover, import_drafts,
};
use reddington::studio_workspaces::resolve_workspace_id;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/providers/discover",
            post(discover_models).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/providers/discover/import",
            post(import_models).layer(DefaultBodyLimit::max(16 * 1024)),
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

fn workspace_id(query: Option<&str>, body: Option<&str>) -> Result<String, Error> {
    if let Some(value) = body {
        return resolve_workspace_id(Some(value));
    }
    crate::studio_live_api::query_workspace(query)
}

async fn discover_models(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(request): Json<DiscoverRequest>,
) -> ApiResult<Json<DiscoverResponse>> {
    operator(&access, &identity)?;
    request.validate()?;
    let workspace = workspace_id(query.as_deref(), request.workspace_id.as_deref())?;
    let providers = db(store, {
        let workspace = workspace.clone();
        move |store| {
            store.require_workspace(&workspace)?;
            store.list_model_providers()
        }
    })
    .await?;
    Ok(Json(discover(&request, &workspace, &providers).await?))
}

async fn import_models(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(request): Json<ImportRequest>,
) -> ApiResult<(StatusCode, Json<ImportResponse>)> {
    let actor = operator(&access, &identity)?;
    request.validate()?;
    let workspace = workspace_id(query.as_deref(), request.workspace_id.as_deref())?;
    let imported = db(store, move |store| {
        store.require_workspace(&workspace)?;
        let existing = store.list_model_providers()?;
        let (drafts, skipped) = import_drafts(&request, &existing)?;
        let mut created = Vec::new();
        for draft in drafts {
            created.push(store.create_model_provider(draft, &actor, now_ms())?);
        }
        Ok(ImportResponse {
            workspace_id: workspace,
            imported: created,
            skipped,
        })
    })
    .await?;
    let status = if imported.imported.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(imported)))
}
