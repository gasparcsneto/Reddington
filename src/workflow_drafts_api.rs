//! The editor's draft buffer has its own role and workspace checks.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::{Error, Result};
use reddington::sqlite::SqliteStore;
use reddington::workflow_drafts::{BODY_LIMIT, DraftRestore, DraftSummary, DraftUpdate};
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/workflow-drafts", get(list))
        .route(
            "/api/workflow-drafts/{id}",
            get(read)
                .put(save)
                .delete(remove)
                .layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
}

async fn editor<T: Send + 'static>(
    store: Store,
    identity: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut SqliteStore, &str) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    if !matches!(
        access.studio_role(),
        Some(StudioRole::Editor | StudioRole::Owner)
    ) {
        return Err(Error::Forbidden.into());
    }
    db(store, move |store| {
        if let Some(identity) = identity {
            identity.with_live_editor(&access, |actor| operation(store, &format!("@{actor}")))
        } else {
            operation(store, access.actor())
        }
    })
    .await
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<DraftSummary>>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store, actor| {
        store.workflow_drafts(&workspace, actor)
    })
    .await
    .map(Json)
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<DraftRestore>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store, actor| {
        store.workflow_draft(&workspace, actor, &id)
    })
    .await
    .map(Json)
}

async fn save(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(update): Json<DraftUpdate>,
) -> ApiResult<Json<DraftSummary>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store, actor| {
        store.save_workflow_draft(&workspace, actor, &id, update, now_ms())
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Discard {
    expected_generation: i64,
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(discard): Json<Discard>,
) -> ApiResult<StatusCode> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    editor(store, identity, access, move |store, actor| {
        store.remove_workflow_draft(&workspace, actor, &id, discard.expected_generation)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
