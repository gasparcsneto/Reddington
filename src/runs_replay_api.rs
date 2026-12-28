//! Several runs replayed by one call.
//!
//! Each run is replayed as `POST /api/runs/{id}/replay` replays it, on its
//! own: one that cannot be replayed is reported with its reason and does
//! not stop the others.
use crate::{ApiError, ApiResult, Store, db, identity, mcp_workflow, now_ms};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::{Admission, Error};
use reddington::ports::ExecutionQueue;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The most runs one call replays.
const MAX_RUNS: usize = 50;
/// The most bytes a call's body holds: fifty run numbers fit many times over.
const MAX_BODY: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayMany {
    run_ids: Vec<i64>,
}

#[derive(Serialize)]
struct Replayed {
    run_id: i64,
    new_run_id: i64,
    revision: i64,
}

#[derive(Serialize)]
struct Refused {
    run_id: i64,
    error: &'static str,
    message: String,
}

#[derive(Default, Serialize)]
struct Outcome {
    replayed: Vec<Replayed>,
    refused: Vec<Refused>,
}

pub fn routes() -> Router<Store> {
    Router::new().route(
        "/api/runs/replay",
        post(replay_many).layer(DefaultBodyLimit::max(MAX_BODY)),
    )
}

fn outcome(results: Vec<(i64, Result<Admission, Error>)>) -> Outcome {
    let mut outcome = Outcome::default();
    for (run_id, result) in results {
        match result {
            Ok(admission) => outcome.replayed.push(Replayed {
                run_id,
                new_run_id: admission.run_id,
                revision: admission.revision,
            }),
            Err(error) => {
                let (_, error, message) = ApiError(error).described();
                outcome.refused.push(Refused {
                    run_id,
                    error,
                    message,
                });
            }
        }
    }
    outcome
}

async fn replay_many(
    State(store): State<Store>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<identity::Access>,
    body: Bytes,
) -> ApiResult<Json<Outcome>> {
    let runs = serde_json::from_slice::<ReplayMany>(&body)
        .map_err(|_| Error::Invalid("the body must be {\"run_ids\": [run numbers]}".into()))?
        .run_ids;
    if runs.is_empty() || runs.len() > MAX_RUNS {
        return Err(Error::Invalid(format!("run_ids takes from 1 to {MAX_RUNS} runs")).into());
    }
    if runs.iter().any(|run| *run < 1) {
        return Err(Error::Invalid("run_ids takes run numbers".into()).into());
    }
    if runs.iter().collect::<BTreeSet<_>>().len() != runs.len() {
        return Err(Error::Invalid("run_ids names a run twice".into()).into());
    }
    // The same two ways as one run's replay: with MCP supervision on, as
    // the signed-in operator; without it, as any editor.
    let results = if supervisor.is_some() {
        mcp_workflow::authorized(
            store,
            supervisor,
            identity,
            access,
            move |store, authority, _| {
                Ok(runs
                    .into_iter()
                    .map(|run| (run, store.replay_mcp(run, authority.fixture, now_ms())))
                    .collect::<Vec<_>>())
            },
        )
        .await?
    } else {
        db(store, move |store| {
            Ok(runs
                .into_iter()
                .map(|run| (run, store.replay(run, now_ms())))
                .collect::<Vec<_>>())
        })
        .await?
    };
    Ok(Json(outcome(results)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_run_is_told_apart_in_the_order_asked() {
        let told = outcome(vec![
            (
                4,
                Ok(Admission {
                    run_id: 9,
                    revision: 2,
                    reused: false,
                }),
            ),
            (5, Err(Error::NotFound)),
            (6, Err(Error::Conflict("still open".into()))),
            (7, Err(Error::Capacity)),
            (
                8,
                Ok(Admission {
                    run_id: 10,
                    revision: 1,
                    reused: false,
                }),
            ),
            (11, Err(Error::Storage("disk path /secret".into()))),
        ]);
        assert_eq!(
            serde_json::to_value(&told).unwrap(),
            serde_json::json!({
                "replayed": [
                    {"run_id": 4, "new_run_id": 9, "revision": 2},
                    {"run_id": 8, "new_run_id": 10, "revision": 1},
                ],
                "refused": [
                    {"run_id": 5, "error": "not_found", "message": "Resource not found"},
                    {"run_id": 6, "error": "conflict", "message": "still open"},
                    {"run_id": 7, "error": "capacity", "message": "Execution queue is full"},
                    {"run_id": 11, "error": "storage", "message": "Local storage operation failed"},
                ],
            })
        );
    }
}
