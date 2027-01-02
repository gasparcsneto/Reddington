//! HTTP admission for visual execution replay timelines.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::http::header::CACHE_CONTROL;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::Error;
use reddington::run_timeline::RunTimeline;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/timeline", get(run_timeline))
        .route("/api/runs/{id}/dispatch-receipts", get(dispatch_receipts))
}

async fn dispatch_receipts(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<impl IntoResponse> {
    operator(&access, &identity)?;
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden.into());
    }
    let field = |name| crate::studio_live_api::query_value(query.as_deref(), name);
    let workspace =
        field("workspace_id").ok_or_else(|| Error::Invalid("workspace_id is required".into()))?;
    let node_id = field("node_id");
    let before = field("before")
        .map(|value| value.parse::<i64>())
        .transpose()
        .map_err(|_| Error::Invalid("invalid dispatch receipt cursor".into()))?;
    let page = db(store, move |store| {
        store.dispatch_receipt_page(id, &workspace, node_id.as_deref(), before)
    })
    .await?;
    Ok(([(CACHE_CONTROL, "no-store")], Json(page)))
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

async fn run_timeline(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<RunTimeline>> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::explicit_workspace(query.as_deref())?;
    db(store, move |store| {
        store.run_timeline_in_workspace(id, workspace.as_deref())
    })
    .await
    .map(Json)
}
