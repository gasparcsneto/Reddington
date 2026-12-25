//! HTTP admission for portable workspace bundle export and import.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workspace_bundle::{ImportRequest, ImportSummary, WorkspaceBundle};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/workspaces/{id}/bundle", get(export_bundle))
        .route(
            "/api/workspaces/{id}/bundle/import",
            post(import_bundle).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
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

async fn export_bundle(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceBundle>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.export_workspace_bundle(&id)).await?,
    ))
}

async fn import_bundle(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<ImportRequest>,
) -> ApiResult<(StatusCode, Json<ImportSummary>)> {
    let actor = operator(&access, &identity)?;
    let summary = db(store, move |store| {
        store.import_workspace_bundle(&id, request, &actor, now_ms())
    })
    .await?;
    Ok((StatusCode::OK, Json(summary)))
}
