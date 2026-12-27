//! HTTP admission for workflow test cases and regression runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use reddington::model::{Error, StartRun};
use reddington::ports::ExecutionQueue;
use reddington::workflow_tests::{
    WorkflowTestCase, WorkflowTestCaseResult, WorkflowTestDraft, WorkflowTestList, WorkflowTestRun,
    WorkflowTestRunRequest, WorkflowTestUpdate, evaluate_assertions,
};
use serde_json::json;
use std::time::{Duration, Instant};

const RUN_TIMEOUT: Duration = Duration::from_secs(20);

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workflows/{workflow_id}/tests",
            get(list_tests)
                .post(create_test)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/workflows/{workflow_id}/tests/run",
            post(run_tests).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/workflows/{workflow_id}/tests/{test_id}",
            patch(update_test)
                .delete(delete_test)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/workflows/{workflow_id}/test-runs",
            get(list_test_runs),
        )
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

fn query_limit(query: Option<&str>) -> usize {
    crate::studio_live_api::query_value(query, "limit")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(20)
}

async fn list_tests(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(workflow_id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<WorkflowTestList>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_workflow_tests(&workflow_id, &workspace_id)
        })
        .await?,
    ))
}

async fn create_test(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(workflow_id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<WorkflowTestDraft>,
) -> ApiResult<(StatusCode, Json<WorkflowTestCase>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(crate::studio_live_api::query_workspace(query.as_deref())?);
    }
    let created = db(store, move |store| {
        store.create_workflow_test(&workflow_id, draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn update_test(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((workflow_id, test_id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    Json(update): Json<WorkflowTestUpdate>,
) -> ApiResult<Json<WorkflowTestCase>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.update_workflow_test(&workflow_id, &test_id, &workspace_id, update, now_ms())
        })
        .await?,
    ))
}

async fn delete_test(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((workflow_id, test_id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| {
        store.delete_workflow_test(&workflow_id, &test_id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn wait_for_run(store: Store, run_id: i64) -> ApiResult<reddington::model::RunView> {
    let deadline = Instant::now() + RUN_TIMEOUT;
    loop {
        let view = db(store.clone(), move |store| store.run(run_id)).await?;
        if matches!(
            view.state.as_str(),
            "succeeded" | "dead_letter" | "cancelled" | "failed"
        ) || Instant::now() >= deadline
        {
            return Ok(view);
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

async fn run_tests(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(workflow_id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<WorkflowTestRunRequest>,
) -> ApiResult<Json<WorkflowTestRun>> {
    operator(&access, &identity)?;
    if request.workspace_id.is_none() {
        request.workspace_id = Some(crate::studio_live_api::query_workspace(query.as_deref())?);
    }
    let workspace_id = request
        .workspace_id
        .clone()
        .unwrap_or_else(|| "default".into());
    let tests = db(store.clone(), {
        let workflow_id = workflow_id.clone();
        let workspace_id = workspace_id.clone();
        let test_ids = request.test_ids.clone();
        move |store| store.selected_workflow_tests(&workflow_id, &workspace_id, &test_ids)
    })
    .await?;
    // Every case runs the revision that is current now, so the result says
    // which revision passed even if the workflow is saved meanwhile.
    let revision = db(store.clone(), {
        let workflow_id = workflow_id.clone();
        move |store| {
            Ok(reddington::ports::WorkflowStore::revision(store, &workflow_id, None)?.revision)
        }
    })
    .await?;
    let started = Instant::now();
    let mut results = Vec::new();
    for case in tests {
        let case_started = Instant::now();
        let admission = db(store.clone(), {
            let workflow_id = workflow_id.clone();
            let input = case.input_payload.clone();
            move |store| {
                store.submit(
                    StartRun {
                        stop_after: None,
                        workflow_id,
                        input,
                        idempotency_key: None,
                        revision: Some(revision),
                    },
                    now_ms(),
                )
            }
        })
        .await;
        let latency_placeholder = || {
            case_started
                .elapsed()
                .as_millis()
                .try_into()
                .unwrap_or(i64::MAX)
        };
        match admission {
            Ok(admission) => {
                let view = wait_for_run(store.clone(), admission.run_id).await?;
                if !matches!(
                    view.state.as_str(),
                    "succeeded" | "dead_letter" | "cancelled" | "failed"
                ) {
                    // Still running when the wait ended: there is no result
                    // to score yet, and scoring what exists so far would let
                    // a case pass on a run that never finished.
                    let unfinished = "workflow run did not finish in time";
                    let latency_ms = latency_placeholder();
                    results.push(WorkflowTestCaseResult {
                        test_id: case.id,
                        name: case.name,
                        passed: false,
                        run_id: Some(view.id),
                        latency_ms,
                        assertions: evaluate_assertions(
                            &case.assertions,
                            None,
                            latency_ms,
                            Some(unfinished),
                        ),
                        error: Some(unfinished.into()),
                    });
                    continue;
                }
                let latency_ms = view
                    .finished_ms
                    .map(|finished| finished.saturating_sub(view.created_ms))
                    .unwrap_or_else(latency_placeholder);
                let assertions =
                    evaluate_assertions(&case.assertions, Some(&view), latency_ms, None);
                let passed = assertions.iter().all(|item| item.passed);
                results.push(WorkflowTestCaseResult {
                    test_id: case.id,
                    name: case.name,
                    passed,
                    run_id: Some(view.id),
                    latency_ms,
                    assertions,
                    error: None,
                });
            }
            Err(_) => {
                let latency_ms = latency_placeholder();
                let assertions = evaluate_assertions(
                    &case.assertions,
                    None,
                    latency_ms,
                    Some("workflow run failed"),
                );
                results.push(WorkflowTestCaseResult {
                    test_id: case.id,
                    name: case.name,
                    passed: false,
                    run_id: None,
                    latency_ms,
                    assertions,
                    error: Some("workflow run failed".into()),
                });
            }
        }
    }
    let duration_ms = started.elapsed().as_millis().try_into().unwrap_or(i64::MAX);
    Ok(Json(
        db(store, move |store| {
            store.save_workflow_test_run(
                &workspace_id,
                &workflow_id,
                &results,
                duration_ms,
                Some(revision),
                now_ms(),
            )
        })
        .await?,
    ))
}

async fn list_test_runs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(workflow_id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let limit = query_limit(query.as_deref());
    let format = crate::studio_live_api::query_value(query.as_deref(), "format");
    let runs = db(store, move |store| {
        store.list_workflow_test_runs(&workflow_id, &workspace_id, limit)
    })
    .await?;
    if format.as_deref() == Some("json") {
        let body = serde_json::to_vec_pretty(&json!({ "runs": runs }))
            .map_err(|_| Error::Storage("could not encode test report".into()))?;
        let mut response = Response::new(body.into());
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"workflow-test-report.json\""),
        );
        return Ok(response);
    }
    Ok(Json(json!({ "runs": runs })).into_response())
}
