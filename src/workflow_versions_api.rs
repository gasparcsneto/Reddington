//! Studio HTTP admission for workflow version history, diffs, and restore.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_versions::{RestoreResult, WorkflowDiff, WorkflowVersionMeta};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/workflows/{id}/versions", get(list_versions))
        .route(
            "/api/workflows/{id}/versions/{version}/diff",
            get(diff_version),
        )
        .route(
            "/api/workflows/{id}/versions/{version}/restore",
            post(restore_version),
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

fn parse_version(value: &str) -> Result<i64, Error> {
    value
        .parse::<i64>()
        .ok()
        .filter(|version| *version > 0)
        .ok_or_else(|| Error::Invalid("invalid workflow version".into()))
}

async fn list_versions(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<WorkflowVersionMeta>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.list_workflow_versions(&id)).await?,
    ))
}

async fn diff_version(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, version)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<WorkflowDiff>> {
    operator(&access, &identity)?;
    let version = parse_version(&version)?;
    let compare_to = crate::studio_live_api::query_value(query.as_deref(), "compare_to");
    Ok(Json(
        db(store, move |store| {
            store.diff_workflow_version(&id, version, compare_to.as_deref())
        })
        .await?,
    ))
}

async fn restore_version(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, version)): Path<(String, String)>,
) -> ApiResult<Json<RestoreResult>> {
    operator(&access, &identity)?;
    let version = parse_version(&version)?;
    Ok(Json(
        db(store, move |store| {
            store.restore_workflow_version(&id, version)
        })
        .await?,
    ))
}
