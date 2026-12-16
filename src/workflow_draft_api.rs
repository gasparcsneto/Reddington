//! Authenticated draft editing and publication of explicitly reviewed generations.

use crate::Store;
use crate::profile_resource_api::{
    HttpResult, Operator, body, clock, integer, invalid_page, pagination,
};
use axum::extract::{Path, RawQuery, Request, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::Revision;
use reddington::workflow_draft::{
    RestoreWorkflowDraft, SaveWorkflowDraft, WorkflowDraft, WorkflowDraftPage,
    WorkflowDraftRestoration,
};
use reddington::workflow_revision_comparison::{Comparison, Selector};
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/workflow-drafts", get(list))
        .route("/api/workflows/{id}/draft", get(read).put(save))
        .route("/api/workflows/{id}/draft/publish", post(publish))
        .route("/api/workflows/{id}/draft/restore", post(restore))
        .route(
            "/api/workflows/{id}/draft/{generation}/comparison/{revision}",
            get(compare),
        )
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

async fn compare(
    operator: Operator,
    State(store): State<Store>,
    Path((id, generation, revision)): Path<(String, i64, i64)>,
    RawQuery(query): RawQuery,
) -> HttpResult<Json<Comparison>> {
    const INVALID: &str = "Invalid workflow comparison page";
    let (after, limit) = pagination(query.as_deref(), INVALID)?;
    let after = after
        .map(|after| integer::<usize>(after, INVALID))
        .transpose()?
        .unwrap_or_default();
    operator
        .run(store, move |store, scope, _| {
            store.compare_workflow_draft(
                scope,
                Selector {
                    workflow: &id,
                    generation,
                    revision,
                    after,
                    limit: limit as usize,
                },
            )
        })
        .await
        .map(Json)
}
async fn restore(
    operator: Operator,
    State(store): State<Store>,
    Path(id): Path<String>,
    request: Request,
) -> HttpResult<Json<WorkflowDraftRestoration>> {
    let input = body::<RestoreWorkflowDraft>(request, "Invalid workflow draft restoration").await?;
    operator
        .run(store, move |store, scope, access| {
            store.restore_workflow_draft(scope, &id, input, clock(access)?)
        })
        .await
        .map(Json)
}
