//! Explicit inspection and use of compatible input from one saved run.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::{Admission, Error, Result};
use reddington::sqlite::SqliteStore;
use reddington::workflow_partial_run::{PartialRequest, PartialRunPlan, RunPartialRequest};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/partial-preview", post(preview))
        .route("/api/runs/{id}/partial-run", post(execute))
        .layer(DefaultBodyLimit::max(80 * 1024))
}

async fn editor<T: Send + 'static>(
    store: Store,
    identity: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut SqliteStore) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    if !matches!(
        access.studio_role(),
        Some(StudioRole::Editor | StudioRole::Owner)
    ) {
        return Err(Error::Forbidden.into());
    }
    db(store, move |store| {
        if let Some(identity) = identity {
            identity.with_live_editor(&access, |_| operation(store))
        } else {
            operation(store)
        }
    })
    .await
}

async fn preview(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(source): Path<i64>,
    RawQuery(query): RawQuery,
    Json(request): Json<PartialRequest>,
) -> ApiResult<Json<PartialRunPlan>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store| {
        store.preview_partial_run(source, &workspace, request)
    })
    .await
    .map(Json)
}

async fn execute(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(source): Path<i64>,
    RawQuery(query): RawQuery,
    Json(request): Json<RunPartialRequest>,
) -> ApiResult<(StatusCode, Json<Admission>)> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store| {
        store.execute_partial_run(source, &workspace, request, now_ms())
    })
    .await
    .map(|admission| (StatusCode::ACCEPTED, Json(admission)))
}
