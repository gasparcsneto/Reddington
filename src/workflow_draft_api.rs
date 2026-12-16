//! Authenticated draft editing and publication of explicitly reviewed generations.

use crate::Store;
use crate::profile_resource_api::{HttpResult, Operator, body, clock, invalid_page, pagination};
use axum::extract::{Path, RawQuery, Request, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::Revision;
use reddington::workflow_draft::{SaveWorkflowDraft, WorkflowDraft, WorkflowDraftPage};
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/workflow-drafts", get(list))
        .route("/api/workflows/{id}/draft", get(read).put(save))
        .route("/api/workflows/{id}/draft/publish", post(publish))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PublishDraft {
    generation: i64,
    expected_revision: Option<i64>,
}

async fn list(
    operator: Operator,
    State(store): State<Store>,
    RawQuery(query): RawQuery,
) -> HttpResult<Json<WorkflowDraftPage>> {
    let (after, limit) = pagination(query.as_deref(), "Invalid workflow draft page")?;
    let after = after.map(str::to_owned);
    operator
        .run(store, move |store, scope, _| {
            store.workflow_drafts(scope, after.as_deref(), limit)
        })
        .await
        .map(Json)
}

async fn read(
    operator: Operator,
    State(store): State<Store>,
    Path(id): Path<String>,
) -> HttpResult<Json<WorkflowDraft>> {
    operator
        .run(store, move |store, scope, _| {
            store.workflow_draft(scope, &id)
        })
        .await
        .map(Json)
}

async fn save(
    operator: Operator,
    State(store): State<Store>,
    Path(id): Path<String>,
    request: Request,
) -> HttpResult<Json<WorkflowDraft>> {
    let input = body::<SaveWorkflowDraft>(request, "Invalid workflow draft").await?;
    if input.workflow.id != id
        || input.expected_generation.is_some_and(|value| value < 1)
        || input.base_revision.is_some_and(|value| value < 1)
    {
        return Err(invalid_page(
            "Invalid workflow draft ID, generation or base revision",
        ));
    }
    operator
        .run(store, move |store, scope, access| {
            store.save_workflow_draft(scope, input, clock(access)?)
        })
        .await
        .map(Json)
}

async fn publish(
    operator: Operator,
    State(store): State<Store>,
    Path(id): Path<String>,
    request: Request,
) -> HttpResult<Json<Revision>> {
    let input = body::<PublishDraft>(request, "Invalid workflow draft publication").await?;
    if input.generation < 1 || input.expected_revision.is_some_and(|value| value < 1) {
        return Err(invalid_page(
            "Invalid workflow draft generation or published revision",
        ));
    }
    operator
        .run(store, move |store, scope, _| {
            store.publish_workflow_draft(scope, &id, input.generation, input.expected_revision)
        })
        .await
        .map(Json)
}
