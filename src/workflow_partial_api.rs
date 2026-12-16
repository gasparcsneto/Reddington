//! Authenticated manual partial workflow admission.

use crate::Store;
use crate::profile_resource_api::{HttpResult, Operator, body, clock};
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use reddington::model::{Admission, Payload, StartRun};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AdmissionRequest {
    revision: i64,
    target: String,
    idempotency_key: Option<String>,
    input: Payload,
}

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/workflows/{id}/partial-runs",
        post(submit).layer(DefaultBodyLimit::max(72 * 1024)),
    )
}

async fn submit(
    operator: Operator,
    State(store): State<Store>,
    Path(workflow_id): Path<String>,
    request: Request,
) -> HttpResult<(StatusCode, Json<Admission>)> {
    let requested = body::<AdmissionRequest>(request, "Invalid partial workflow request").await?;
    let run = StartRun {
        workflow_id,
        revision: Some(requested.revision),
        idempotency_key: requested.idempotency_key,
        input: requested.input,
    };
    operator
        .run(store, move |store, _, access| {
            store.submit_partial(run, &requested.target, clock(access)?)
        })
        .await
        .map(|admitted| {
            let status = if admitted.reused {
                StatusCode::OK
            } else {
                StatusCode::ACCEPTED
            };
            (status, Json(admitted))
        })
}
