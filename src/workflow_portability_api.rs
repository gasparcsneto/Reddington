use crate::profile_resource_api::{HttpResult, Operator};
use crate::{ApiError, Store};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::Error;
use reddington::workflow_portability::{ImportPlan, ImportReceipt, MAX_BUNDLE, PublicationRef};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workflows/{id}/revisions/{revision}/bundle",
            get(export),
        )
        .route(
            "/api/workflow-bundles/{namespace}/preview",
            post(preview).layer(DefaultBodyLimit::max(MAX_BUNDLE)),
        )
        .route(
            "/api/workflow-bundles/{namespace}/import",
            post(import).layer(DefaultBodyLimit::max(MAX_BUNDLE)),
        )
}

async fn export(
    operator: Operator,
    State(store): State<Store>,
    Path((id, revision)): Path<(String, i64)>,
) -> HttpResult<Response> {
    operator
        .run(store, move |store, _, _| {
            store.export_workflow_bundle(PublicationRef { id, revision })
        })
        .await
        .map(|body| {
            (
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                body,
            )
                .into_response()
        })
}

async fn preview(
    operator: Operator,
    State(store): State<Store>,
    Path(namespace): Path<String>,
    body: Bytes,
) -> HttpResult<Json<ImportPlan>> {
    operator
        .run(store, move |store, _, _| {
            store.preview_workflow_bundle(&body, &namespace)
        })
        .await
        .map(Json)
}

async fn import(
    operator: Operator,
    State(store): State<Store>,
    Path(namespace): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> HttpResult<(StatusCode, Json<ImportReceipt>)> {
    let confirmation = headers
        .get(header::IF_MATCH)
        .and_then(|header| header.to_str().ok())
        .and_then(|value| value.strip_prefix('"')?.strip_suffix('"'))
        .filter(|value| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        })
        .ok_or_else(|| {
            ApiError(Error::Invalid(
                "confirm the reviewed import token with If-Match".into(),
            ))
            .into_response()
        })?
        .to_owned();
    let receipt = operator
        .run(store, move |store, _, _| {
            store.import_workflow_bundle(&body, &namespace, &confirmation)
        })
        .await?;
    let status = if receipt.reused {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(receipt)))
}
