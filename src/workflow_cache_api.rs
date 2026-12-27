//! HTTP admission for cache node tests and the workspace TTL cache manager.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_cache::{CacheClearRequest, CacheEntry, CacheList, CacheTestRequest};
use serde_json::json;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/cache", get(list_cache))
        .route("/api/cache/clear", post(clear_cache))
        .route("/api/cache/{id}", delete(delete_cache))
        .route("/api/nodes/cache/test", post(test_cache))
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

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let name = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if name == key {
            return Some(percent_decode(&value.replace('+', " ")));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (from_hex(bytes[index + 1]), from_hex(bytes[index + 2]))
        {
            output.push((hi << 4) | lo);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

async fn list_cache(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<CacheList>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let namespace = query_value(query.as_deref(), "namespace");
    let search = query_value(query.as_deref(), "q");
    let limit = query_value(query.as_deref(), "limit").and_then(|value| value.parse().ok());
    Ok(Json(
        db(store, move |store| {
            store.list_cache(
                workspace_id.as_deref(),
                namespace.as_deref(),
                search.as_deref(),
                limit,
            )
        })
        .await?,
    ))
}

async fn test_cache(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<CacheTestRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    // The Studio names the workspace in the address. Without this the request
    // acted on the default workspace, whichever one was open.
    if request.workspace_id.is_none() {
        request.workspace_id =
            crate::studio_live_api::query_value(query.as_deref(), "workspace_id");
    }
    Ok(Json(
        db(store, move |store| {
            store
                .test_cache_node(&request)
                .map(serde_json::Value::Object)
        })
        .await?,
    ))
}

async fn delete_cache(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<CacheEntry>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.delete_cache_entry(&id)).await?,
    ))
}

async fn clear_cache(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<CacheClearRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    // The Studio names the workspace in the address. Without this the request
    // acted on the default workspace, whichever one was open.
    if request.workspace_id.is_none() {
        request.workspace_id =
            crate::studio_live_api::query_value(query.as_deref(), "workspace_id");
    }
    let deleted = db(store, move |store| {
        store.clear_cache(
            request.workspace_id.as_deref(),
            request.namespace.as_deref(),
        )
    })
    .await?;
    Ok(Json(json!({ "ok": true, "cleared": deleted })))
}
