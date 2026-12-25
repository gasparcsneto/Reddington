//! HTTP admission for the local multi-model provider registry.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::model_providers::{ModelProvider, ProviderCheck, ProviderDraft, ProviderUpdate};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/model-providers",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/model-providers/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/model-providers/{id}/check", post(check))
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

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Vec<ModelProvider>>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, |store| store.list_model_providers()).await?))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<ModelProvider>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.model_provider(&id)).await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<ProviderDraft>,
) -> ApiResult<(StatusCode, Json<ModelProvider>)> {
    let actor = operator(&access, &identity)?;
    draft.validate()?;
    let provider = db(store, move |store| {
        store.create_model_provider(draft, &actor, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(provider)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<ProviderUpdate>,
) -> ApiResult<Json<ModelProvider>> {
    let actor = operator(&access, &identity)?;
    update.validate()?;
    Ok(Json(
        db(store, move |store| {
            store.update_model_provider(&id, update, &actor, now_ms())
        })
        .await?,
    ))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let actor = operator(&access, &identity)?;
    db(store, move |store| {
        store.delete_model_provider(&id, &actor, now_ms())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn check(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<ProviderCheck>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.check_model_provider(&id)).await?,
    ))
}
