//! HTTP admission for workspace variables and secret env-var status.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workspace_vars::{
    EnvStatusItem, VariableDraft, VariableUpdate, WorkspaceVariableView,
};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/variables",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/variables/env-status", get(env_status))
        .route(
            "/api/variables/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(16 * 1024)),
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

fn workspace_from_query(query: Option<&str>) -> Result<String, Error> {
    crate::studio_live_api::query_workspace(query)
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<WorkspaceVariableView>>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.public_workspace_variables(&workspace_id)
        })
        .await?,
    ))
}

async fn env_status(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<EnvStatusItem>>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.env_status(&workspace_id)).await?,
    ))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<WorkspaceVariableView>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.public_workspace_variable(&id, &workspace_id)
        })
        .await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<VariableDraft>,
) -> ApiResult<(StatusCode, Json<WorkspaceVariableView>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    let variable = db(store, move |store| {
        let variable = store.create_workspace_variable(draft, now_ms())?;
        store.public_workspace_variable(&variable.id, &variable.workspace_id)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(variable)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut update): Json<VariableUpdate>,
) -> ApiResult<Json<WorkspaceVariableView>> {
    operator(&access, &identity)?;
    if update.workspace_id.is_none() {
        update.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    Ok(Json(
        db(store, move |store| {
            let variable = store.update_workspace_variable(&id, update, now_ms())?;
            store.public_workspace_variable(&variable.id, &variable.workspace_id)
        })
        .await?,
    ))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    db(store, move |store| {
        store.delete_workspace_variable(&id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
