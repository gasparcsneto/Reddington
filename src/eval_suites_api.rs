//! HTTP admission for multi-model evaluation suites and persisted run matrices.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::eval_suites::{
    EvalRun, EvalRunRequest, EvalSuite, EvalSuiteDraft, PreparedEvalRun, case_result,
    dispatch_request, summarize_run,
};
use reddington::model::Error;
use reddington::workflow_model;
use std::time::Instant;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/evals/suites",
            get(list_suites)
                .post(create_suite)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/evals/suites/{id}",
            get(read_suite).delete(remove_suite),
        )
        .route(
            "/api/evals/suites/{id}/run",
            post(run_suite).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/evals/runs", get(list_runs))
        .route("/api/evals/runs/{run_id}", get(read_run))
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

async fn list_suites(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<EvalSuite>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.list_eval_suites(&workspace_id)).await?,
    ))
}

async fn read_suite(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<EvalSuite>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.eval_suite(&id, &workspace_id)).await?,
    ))
}

async fn create_suite(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<EvalSuiteDraft>,
) -> ApiResult<(StatusCode, Json<EvalSuite>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(crate::studio_live_api::query_workspace(query.as_deref())?);
    }
    let suite = db(store, move |store| store.create_eval_suite(draft, now_ms())).await?;
    Ok((StatusCode::CREATED, Json(suite)))
}

async fn remove_suite(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| {
        store.delete_eval_suite(&id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn run_suite(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<EvalRunRequest>,
) -> ApiResult<Json<EvalRun>> {
    operator(&access, &identity)?;
    if request.workspace_id.is_none() {
        request.workspace_id = Some(crate::studio_live_api::query_workspace(query.as_deref())?);
    }
    let prepared = db(store.clone(), move |store| {
        store.prepare_eval_run(&id, request, now_ms())
    })
    .await?;
    // The run goes on if the browser goes away: tied to the request, a closed
    // tab left the run "running" for ever.
    let work = crate::spawn_as_caller(evaluate(store, prepared));
    work.await
        .map_err(|_| Error::Storage("the evaluation run was interrupted".into()))?
}

async fn evaluate(store: Store, prepared: PreparedEvalRun) -> ApiResult<Json<EvalRun>> {
    let mut results = Vec::new();
    for case in &prepared.cases {
        for target in &prepared.targets {
            let started = Instant::now();
            let reply = workflow_model::dispatch(&dispatch_request(target, &case.prompt)).await;
            let latency_ms = started.elapsed().as_millis().try_into().unwrap_or(i64::MAX);
            results.push(match reply {
                Ok(text) => case_result(case, target, Some(text), None, latency_ms),
                Err(_) => case_result(
                    case,
                    target,
                    None,
                    Some("provider request failed"),
                    latency_ms,
                ),
            });
        }
    }
    let summary = summarize_run(&prepared.suite, &results);
    let run_id = prepared.run_id.clone();
    Ok(Json(
        db(store, move |store| {
            store.finish_eval_run(&run_id, "completed", &summary, &results, now_ms())
        })
        .await?,
    ))
}

async fn list_runs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<EvalRun>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let suite_id = crate::studio_live_api::query_value(query.as_deref(), "suite_id");
    Ok(Json(
        db(store, move |store| {
            store.list_eval_runs(suite_id.as_deref(), &workspace_id)
        })
        .await?,
    ))
}

async fn read_run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(run_id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<EvalRun>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.eval_run(&run_id, Some(&workspace_id))
        })
        .await?,
    ))
}
