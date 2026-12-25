//! HTTP admission for the visual multi-model Arena.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_arena::{
    ArenaRun, ArenaRunRequest, ArenaVoteRequest, dispatch_request, reject_secret_payload,
    score_result,
};
use reddington::workflow_model;
use serde_json::Value;
use std::time::Instant;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/arena/run",
            post(run_arena).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route("/api/arena/runs", get(list_runs))
        .route(
            "/api/arena/runs/{id}/vote",
            post(vote_run).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/arena/runs/{id}", get(read_run).delete(delete_run))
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

async fn run_arena(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(raw): Json<Value>,
) -> ApiResult<(StatusCode, Json<ArenaRun>)> {
    operator(&access, &identity)?;
    reject_secret_payload(&raw)?;
    let mut request: ArenaRunRequest = serde_json::from_value(raw)
        .map_err(|_| Error::Invalid("invalid arena run payload".into()))?;
    if request.workspace_id.is_none() {
        request.workspace_id = Some(crate::studio_live_api::query_workspace(query.as_deref())?);
    }
    let (workspace_id, prompt, system_prompt, prepared) =
        db(store.clone(), move |store| store.prepare_arena_run(request)).await?;
    let mut results = Vec::new();
    let mut candidates = Vec::new();
    for (index, item) in prepared.iter().enumerate() {
        candidates.push(item.candidate.clone());
        let started = Instant::now();
        let reply = workflow_model::dispatch(&dispatch_request(item)).await;
        let latency_ms = started.elapsed().as_millis().try_into().unwrap_or(i64::MAX);
        results.push(match reply {
            Ok(text) => score_result(index, item, Some(text), None, latency_ms),
            Err(_) => score_result(
                index,
                item,
                None,
                Some("provider request failed"),
                latency_ms,
            ),
        });
    }
    let saved = db(store, move |store| {
        store.save_arena_run(
            &workspace_id,
            &prompt,
            &system_prompt,
            &candidates,
            &results,
            now_ms(),
        )
    })
    .await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn list_runs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<ArenaRun>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let limit = query_limit(query.as_deref());
    Ok(Json(
        db(store, move |store| {
            store.list_arena_runs(&workspace_id, limit)
        })
        .await?,
    ))
}

async fn read_run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<ArenaRun>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.arena_run(&id, &workspace_id)).await?,
    ))
}

async fn vote_run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(vote): Json<ArenaVoteRequest>,
) -> ApiResult<Json<ArenaRun>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.vote_arena_run(&id, &workspace_id, vote)
        })
        .await?,
    ))
}

async fn delete_run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| {
        store.delete_arena_run(&id, &workspace_id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
