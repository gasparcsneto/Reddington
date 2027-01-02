//! A waiting workflow step resumed by an editor's call.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::{Error, RunView};
use serde_json::Value;

/// The most a call that ends a wait may hand on, as JSON text.
const MAX_RESUME_BODY: usize = 64 * 1024;

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/runs/{id}/waits/{node_id}/resume",
        post(resume_wait).layer(DefaultBodyLimit::max(MAX_RESUME_BODY)),
    )
}

/// The body is handed on as it is sent: any JSON, or nothing at all.
async fn resume_wait(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, node)): Path<(i64, String)>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> ApiResult<Json<RunView>> {
    let body = if body.iter().all(u8::is_ascii_whitespace) {
        None
    } else {
        Some(
            serde_json::from_slice::<Value>(&body)
                .map_err(|_| Error::Invalid("the body must be JSON, or empty".into()))?,
        )
    };
    let workspace = crate::studio_live_api::explicit_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| match (workspace, identity) {
            (Some(workspace), Some(identity)) => identity.with_live_editor(&access, |_| {
                store.resume_wait_in_workspace(id, &node, body, Some(&workspace), now_ms())
            }),
            (Some(workspace), None) => {
                store.resume_wait_in_workspace(id, &node, body, Some(&workspace), now_ms())
            }
            (None, _) => store.resume_wait(id, &node, body, now_ms()),
        })
        .await?,
    ))
}
