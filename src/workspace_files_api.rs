//! HTTP admission for the workspace file vault.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workspace_files::{MAX_FILE_BYTES, UploadRequest, parse_multipart};
use serde_json::{Value, json};

const UPLOAD_LIMIT: usize = MAX_FILE_BYTES * 2;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/files/upload",
            post(upload).layer(DefaultBodyLimit::max(UPLOAD_LIMIT)),
        )
        .route("/api/files", get(list))
        .route("/api/files/{id}", get(read).delete(remove))
        .route("/api/files/{id}/raw", get(raw))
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

fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    reddington::studio_triggers::query_value(raw, name)
}

fn workspace_from_query(query: Option<&str>) -> Result<String, Error> {
    crate::studio_live_api::query_workspace(query)
}

async fn upload(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/json")
        .to_owned();
    let query_workspace = workspace_from_query(query.as_deref()).ok();
    let uploaded = db(store, move |store| {
        if content_type.starts_with("multipart/form-data") {
            let parsed = parse_multipart(&content_type, &body)?;
            store.upload_workspace_file(
                parsed
                    .workspace_id
                    .as_deref()
                    .or(query_workspace.as_deref()),
                &parsed.filename,
                parsed.mime_type.as_deref(),
                &parsed.bytes,
            )
        } else {
            let mut request: UploadRequest = serde_json::from_slice(&body)
                .map_err(|_| Error::Invalid("upload body must be JSON or multipart".into()))?;
            if request.workspace_id.is_none() {
                request.workspace_id = query_workspace;
            }
            store.upload_workspace_file_base64(&request)
        }
    })
    .await?;
    Ok(Json(json!({
        "file": uploaded.file,
        "preview": uploaded.preview,
        "id": uploaded.file.id,
        "filename": uploaded.file.filename,
        "kind": uploaded.file.kind,
        "extracted_text": uploaded.file.extracted_text,
        "extracted_meta": uploaded.file.extracted_meta
    })))
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    let kind = query_value(query.as_deref(), "kind");
    let files = db(store, move |store| {
        store.list_workspace_files(Some(&workspace_id), kind.as_deref())
    })
    .await?;
    Ok(Json(json!(files)))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref()).ok();
    let include = query_value(query.as_deref(), "include_data_uri")
        .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
    let payload = db(store, move |store| {
        let file = store.workspace_file(&id, workspace_id.as_deref())?;
        let mut value = serde_json::to_value(&file).unwrap_or(json!({}));
        if include
            && file.kind == "image"
            && let Ok(uri) = store.workspace_file_data_uri(&file.id, Some(&file.workspace_id))
        {
            value["base64_data_uri"] = json!(uri);
        }
        Ok(value)
    })
    .await?;
    Ok(Json(payload))
}

async fn raw(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, crate::ApiError> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref()).ok();
    let (file, bytes) = db(store, move |store| {
        store.workspace_file_bytes(&id, workspace_id.as_deref())
    })
    .await?;
    let mut response = bytes.into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&file.mime_type) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    let disposition = format!(
        "attachment; filename=\"{}\"",
        file.filename.replace('"', "")
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref()).ok();
    db(store, move |store| {
        store.delete_workspace_file(&id, workspace_id.as_deref())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
