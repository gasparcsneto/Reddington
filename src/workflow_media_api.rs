//! HTTP admission for media node extraction dry-runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_media::{MediaTestRequest, MediaTestResponse};
use reddington::workspace_files::MAX_FILE_BYTES;

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/nodes/media/test",
        post(test_media).layer(DefaultBodyLimit::max(MAX_FILE_BYTES * 2)),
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

async fn test_media(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<MediaTestRequest>,
) -> ApiResult<Json<MediaTestResponse>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            reddington::workflow_media::test_media(store, &request)
        })
        .await?,
    ))
}
