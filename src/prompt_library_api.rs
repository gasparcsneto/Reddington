//! HTTP admission for the workspace prompt template registry.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::prompt_library::{
    PromptDraft, PromptRenderRequest, PromptRenderResult, PromptTemplate, PromptUpdate,
};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/prompts",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/prompts/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/prompts/{id}/render",
            post(render).layer(DefaultBodyLimit::max(32 * 1024)),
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
) -> ApiResult<Json<Vec<PromptTemplate>>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_prompt_templates(&workspace_id)
        })
        .await?,
    ))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<PromptTemplate>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.prompt_template(&id, &workspace_id)
        })
        .await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<PromptDraft>,
) -> ApiResult<(StatusCode, Json<PromptTemplate>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    let template = db(store, move |store| {
        store.create_prompt_template(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(template)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut update): Json<PromptUpdate>,
) -> ApiResult<Json<PromptTemplate>> {
    operator(&access, &identity)?;
    if update.workspace_id.is_none() {
        update.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    Ok(Json(
        db(store, move |store| {
            store.update_prompt_template(&id, update, now_ms())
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
        store.delete_prompt_template(&id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn render(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<PromptRenderRequest>,
) -> ApiResult<Json<PromptRenderResult>> {
    operator(&access, &identity)?;
    if request.workspace_id.is_none() {
        request.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    Ok(Json(
        db(store, move |store| {
            store.render_prompt_template(&id, request)
        })
        .await?,
    ))
}
