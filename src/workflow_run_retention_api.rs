//! Authenticated operator management of bounded workflow run retention.

use crate::profile_resource_api::{HttpResult, Operator, body, clock, confirmed_sha256};
use crate::{ApiError, Store};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::Error;
use reddington::workflow_run_retention::{
    RetentionCursor, RetentionPage, RetentionPlan, RetentionPolicy, RetentionReceipt,
};
use serde::Deserialize;

const INVALID_REQUEST: &str = "Invalid workflow retention request";
const MAX_BODY: usize = 8 * 1024;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workflows/{id}/retention",
            get(policy)
                .put(configure)
                .layer(DefaultBodyLimit::max(MAX_BODY)),
        )
        .route(
            "/api/workflows/{id}/retention/preview",
            post(preview).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
        .route(
            "/api/workflows/{id}/retention/apply",
            post(apply).layer(DefaultBodyLimit::max(MAX_BODY)),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Configuration {
    expected_revision: i64,
    retention: Retention,
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
enum Retention {
    Disabled {},
    After { age_ms: i64 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    after: Option<RetentionCursor>,
}

async fn policy(
    operator: Operator,
    State(store): State<Store>,
    Path(workflow): Path<String>,
) -> HttpResult<Json<RetentionPolicy>> {
    operator
        .run(store, move |store, scope, _| {
            store.run_retention_policy(scope, &workflow)
        })
        .await
        .map(Json)
}

async fn configure(
    operator: Operator,
    State(store): State<Store>,
    Path(workflow): Path<String>,
    request: Request,
) -> HttpResult<Json<RetentionPolicy>> {
    let update = body::<Configuration>(request, INVALID_REQUEST).await?;
    let age_ms = match update.retention {
        Retention::Disabled {} => None,
        Retention::After { age_ms } => Some(age_ms),
    };
    operator
        .run(store, move |store, scope, _| {
            store.configure_run_retention(scope, &workflow, update.expected_revision, age_ms)
        })
        .await
        .map(Json)
}

async fn preview(
    operator: Operator,
    State(store): State<Store>,
    Path(workflow): Path<String>,
    request: Request,
) -> HttpResult<Json<RetentionPage>> {
    let preview = body::<Preview>(request, INVALID_REQUEST).await?;
    operator
        .run(store, move |store, _, access| {
            let scope = access.approval_scope().ok_or(Error::Forbidden)?;
            store.issue_run_retention_review(&scope, &workflow, preview.after, clock(access)?)
        })
        .await
        .map(Json)
}

async fn apply(
    operator: Operator,
    State(store): State<Store>,
    Path(workflow): Path<String>,
    headers: HeaderMap,
    request: Request,
) -> HttpResult<(StatusCode, Json<RetentionReceipt>)> {
    let confirmation = confirmed_sha256(
        &headers,
        "confirm the reviewed retention token with If-Match",
    )?;
    let plan = body::<RetentionPlan>(request, INVALID_REQUEST).await?;
    if plan.workflow_id != workflow {
        return Err(ApiError(Error::Invalid(
            "workflow does not match the reviewed retention plan".into(),
        ))
        .into_response());
    }
    operator
        .run(store, move |store, _, access| {
            let scope = access.approval_scope().ok_or(Error::Forbidden)?;
            store.apply_issued_run_retention(&scope, &plan, &confirmation, || clock(access))
        })
        .await
        .map(|receipt| {
            let status = if receipt.reused {
                StatusCode::OK
            } else {
                StatusCode::CREATED
            };
            (status, Json(receipt))
        })
}
