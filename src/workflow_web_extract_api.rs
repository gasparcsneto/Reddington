//! HTTP admission for web_extract node dry-runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::State;
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_web_extract::{self, WebExtractTestRequest};
use serde_json::json;
use std::time::Instant;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/nodes/web_extract/test", post(test_web_extract))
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

async fn test_web_extract(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<WebExtractTestRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    let started = Instant::now();
    let prepared = {
        let request_for_prepare = request.clone();
        match db(store.clone(), move |store| {
            store.prepare_web_extract_test(&request_for_prepare)
        })
        .await
        {
            Ok(prepared) => prepared,
            Err(error) => {
                return Ok(Json(json!({
                    "ok": false,
                    "error": error.0.to_string(),
                    "duration_ms": started.elapsed().as_millis() as u64,
                })));
            }
        }
    };
    match workflow_web_extract::dispatch(&prepared).await {
        Ok(extracted) => {
            let mut body = db(store, move |store| {
                store.finish_web_extract_test(&request, &prepared, &extracted)
            })
            .await?;
            if let Some(object) = body.as_object_mut() {
                object.insert(
                    "duration_ms".into(),
                    json!(started.elapsed().as_millis() as u64),
                );
            }
            Ok(Json(body))
        }
        Err(_) => Ok(Json(json!({
            "ok": false,
            "error": "web_extract failed or was blocked by SSRF policy",
            "duration_ms": started.elapsed().as_millis() as u64,
        }))),
    }
}
