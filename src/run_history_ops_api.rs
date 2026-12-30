//! Authenticated filters and owner-approved operations in the history drawer.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, mcp_workflow, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::{Error, Result};
use reddington::run_history_ops::{
    HistoryAction, HistoryActionKind, HistoryPreset, RemoveHistoryPreset, SaveHistoryPreset,
    StartHistoryAction,
};
use reddington::sqlite::SqliteStore;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/run-history/presets", get(presets))
        .route(
            "/api/run-history/presets/{id}",
            axum::routing::put(save_preset).delete(remove_preset),
        )
        .route("/api/run-history/actions", get(actions).post(start_action))
        .route(
            "/api/run-history/actions/{id}",
            get(read_action).post(advance_action),
        )
        .layer(DefaultBodyLimit::max(32 * 1024))
}

async fn authorized<T: Send + 'static>(
    store: Store,
    identity: identity::Config,
    access: Access,
    minimum: StudioRole,
    operation: impl FnOnce(&mut SqliteStore, &str) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    if access.studio_role().is_none_or(|role| role < minimum) {
        return Err(Error::Forbidden.into());
    }
    db(store, move |store| match (identity, minimum) {
        (Some(identity), StudioRole::Owner) => identity.with_live_operator(&access, |_| {
            operation(store, &format!("@{}", access.actor()))
        }),
        (Some(identity), _) => {
            identity.with_live_editor(&access, |actor| operation(store, &format!("@{actor}")))
        }
        (None, _) => operation(store, access.actor()),
    })
    .await
}

async fn presets(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<HistoryPreset>>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Editor,
        move |store, actor| store.history_presets(&workspace, actor),
    )
    .await
    .map(Json)
}

async fn save_preset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Path(id): Path<String>,
    Json(request): Json<SaveHistoryPreset>,
) -> ApiResult<Json<HistoryPreset>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Editor,
        move |store, actor| store.save_history_preset(&workspace, actor, &id, request),
    )
    .await
    .map(Json)
}

async fn remove_preset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Path(id): Path<String>,
    Json(request): Json<RemoveHistoryPreset>,
) -> ApiResult<StatusCode> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Editor,
        move |store, actor| {
            store.remove_history_preset(&workspace, actor, &id, request.expected_generation)
        },
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn actions(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<HistoryAction>>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Owner,
        move |store, actor| store.history_actions(&workspace, actor),
    )
    .await
    .map(Json)
}

async fn start_action(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    RawQuery(query): RawQuery,
    Json(request): Json<StartHistoryAction>,
) -> ApiResult<(StatusCode, Json<HistoryAction>)> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    if supervisor.is_some() && request.kind == HistoryActionKind::Replay {
        return Err(Error::Forbidden.into());
    }
    let action = authorized(
        store,
        identity,
        access,
        StudioRole::Owner,
        move |store, actor| store.start_history_action(&workspace, actor, request, now_ms()),
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(action)))
}

async fn read_action(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Path(id): Path<i64>,
) -> ApiResult<Json<HistoryAction>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Owner,
        move |store, actor| store.history_action(&workspace, actor, id),
    )
    .await
    .map(Json)
}

async fn advance_action(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    RawQuery(query): RawQuery,
    Path(id): Path<i64>,
) -> ApiResult<Json<HistoryAction>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    authorized(
        store,
        identity,
        access,
        StudioRole::Owner,
        move |store, actor| {
            store.advance_history_action(&workspace, actor, id, supervisor.is_some(), now_ms())
        },
    )
    .await
    .map(Json)
}
