//! HTTP admission for the Studio dead-letter queue.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::studio_dlq::{DlqEntry, DlqListQuery, ReplayRequest, ReplayResponse};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const REPLAY_TIMEOUT: Duration = Duration::from_secs(16);
/// How long a replay that outlasted its request is watched to settle its entry.
const REPLAY_WATCH: Duration = Duration::from_secs(6 * 60 * 60);

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/dlq", get(list_dlq))
        .route("/api/dlq/{id}", get(read_dlq).delete(delete_dlq))
        .route("/api/dlq/{id}/replay", post(replay_dlq))
        .route("/api/dlq/{id}/dismiss", post(dismiss_dlq))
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

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let name = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if name == key {
            return Some(value.replace('+', " "));
        }
    }
    None
}

async fn list_dlq(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let list = DlqListQuery {
        workspace_id: query_value(query.as_deref(), "workspace_id"),
        status: query_value(query.as_deref(), "status"),
        workflow_id: query_value(query.as_deref(), "workflow_id"),
        limit: query_value(query.as_deref(), "limit").and_then(|value| value.parse().ok()),
    };
    let entries = db(store, move |store| store.list_dlq(&list, now_ms())).await?;
    let open = entries
        .iter()
        .filter(|entry| entry.status == "open")
        .count();
    Ok(Json(json!({ "entries": entries, "open": open })))
}

async fn read_dlq(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<DlqEntry>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.get_dlq(&id, now_ms())).await?,
    ))
}

async fn dismiss_dlq(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<DlqEntry>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.dismiss_dlq(&id, now_ms())).await?,
    ))
}

async fn delete_dlq(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_dlq(&id, now_ms())).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn replay_dlq(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    body: Option<Json<ReplayRequest>>,
) -> ApiResult<Json<ReplayResponse>> {
    operator(&access, &identity)?;
    let request = body.map(|Json(value)| value).unwrap_or_default();
    let started = db(store.clone(), {
        let id = id.clone();
        move |store| store.replay_dlq(&id, request, now_ms())
    })
    .await?;
    let run_id = started.1;
    let deadline = Instant::now() + REPLAY_TIMEOUT;
    loop {
        let view = db(store.clone(), move |store| store.run(run_id)).await?;
        if terminal(&view.state) || Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let outcome = db(store.clone(), {
        let id = id.clone();
        move |store| store.settle_dlq_replay(&id, run_id, now_ms())
    })
    .await?;
    if !terminal(&outcome.state) {
        // The run outlasted this request. Its entry is settled when it ends:
        // it used to be reported as failed and left open even when the run
        // then succeeded.
        crate::spawn_as_caller(async move {
            let deadline = Instant::now() + REPLAY_WATCH;
            while Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let Ok(view) = db(store.clone(), move |store| store.run(run_id)).await else {
                    return;
                };
                if terminal(&view.state) {
                    let _ = db(store, move |store| {
                        store.settle_dlq_replay(&id, run_id, now_ms())
                    })
                    .await;
                    return;
                }
            }
        });
    }
    Ok(Json(outcome))
}

fn terminal(state: &str) -> bool {
    matches!(state, "succeeded" | "dead_letter" | "cancelled" | "failed")
}
