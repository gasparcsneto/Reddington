//! Authenticated preview through the same pure evaluator as the worker.

use crate::Store;
use crate::profile_resource_api::{HttpResult, Operator, body};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use reddington::model::Payload;
use reddington::workflow_expressions::Assignments;
use serde::{Deserialize, Serialize};
use serde_json::json;

const MAX_BODY: usize = 140 * 1024;

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/workflow-expressions/preview",
        post(preview).layer(DefaultBodyLimit::max(MAX_BODY)),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    assignments: Assignments,
    input: Payload,
}

#[derive(Serialize)]
struct Output {
    output: Payload,
}

async fn preview(
    operator: Operator,
    State(store): State<Store>,
    request: Request,
) -> HttpResult<Json<Output>> {
    let preview = body::<Preview>(request, "Invalid workflow expression preview").await?;
    let result = operator
        .run(store, move |_, _, _| {
            preview.assignments.validate()?;
            Ok(preview.assignments.evaluate(preview.input))
        })
        .await?;
    result.map(|output| Json(Output { output })).map_err(|failure| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"error": failure.code(), "message":"Workflow expression evaluation failed"})),
        ).into_response()
    })
}
