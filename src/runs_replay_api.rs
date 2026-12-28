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
    use reddington::model::{Publication, StartRun};
    use reddington::ports::WorkflowStore;
    use reddington::sqlite::SqliteStore;
    use std::sync::{Arc, Mutex};

    /// Run 1 of a plain workflow and run 2 of one that only MCP supervision
    /// admits, both ended. Run 3 would be the first replay.
    #[cfg(unix)]
    fn two_ended_runs() -> Store {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let plain = serde_json::json!({
            "schema_version": 1, "id": "plain", "name": "Plain",
            "nodes": [{"id": "start", "kind": "manual"}], "edges": []
        });
        store
            .publish(Publication {
                workflow: serde_json::from_value(plain).unwrap(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let supervised =
            serde_json::from_str(include_str!("../tests/fixtures/workflow-mcp-v2.json")).unwrap();
        store
            .publish_mcp(
                Publication {
                    workflow: supervised,
                    expected_revision: None,
                    version_note: None,
                },
                mcp_workflow::FIXTURE,
            )
            .unwrap();
        let start = |workflow_id: &str| StartRun {
            stop_after: None,
            workflow_id: workflow_id.into(),
            input: Default::default(),
            idempotency_key: None,
            revision: None,
        };
        let one = store.submit(start("plain"), now_ms()).unwrap().run_id;
        let two = store
            .submit_mcp(start("approved_preview"), mcp_workflow::FIXTURE, now_ms())
            .unwrap()
            .run_id;
        assert_eq!((one, two), (1, 2));
        for run in [one, two] {
            store.cancel(run, now_ms()).unwrap();
        }
        Arc::new(Mutex::new(store))
    }

    /// The call as the route makes it, for runs 1 and 2.
    #[cfg(unix)]
    async fn asked(
        store: &Store,
        supervisor: mcp_workflow::Config,
        identity: identity::Config,
        access: identity::Access,
    ) -> ApiResult<serde_json::Value> {
        replay_many(
            State(store.clone()),
            Extension(supervisor),
            Extension(identity),
            Extension(access),
            Bytes::from_static(br#"{"run_ids":[1,2]}"#),
        )
        .await
        .map(|Json(outcome)| serde_json::to_value(&outcome).unwrap())
    }

    /// How many runs the store holds: a replay adds one.
    #[cfg(unix)]
    fn runs_held(store: &Store) -> i64 {
        let store = store.lock().unwrap();
        (1..).take_while(|run| store.run(*run).is_ok()).count() as i64
    }

    // Under MCP supervision the whole call is the signed-in owner's, as one
    // run's replay is. These tests switch supervision on without the sandbox
    // it needs to dispatch a tool: they show who is let in and by which way
    // a run is admitted, not a supervised step carried out.
    #[cfg(unix)]
    #[tokio::test]
    async fn under_supervision_the_owner_replays_each_run_the_supervised_way() {
        use identity::test_members::{OWNER, identity, signed_in};

        let store = two_ended_runs();
        let members = identity();
        let owner = signed_in(&members, OWNER);
        let told = asked(
            &store,
            mcp_workflow::Supervisor::on_for_tests(),
            Some(members),
            owner,
        )
        .await
        .ok()
        .unwrap();
        // Run 2's workflow is admitted only with the supervised fixture:
        // that it was replayed is the supervised way taken.
        assert_eq!(
            told,
            serde_json::json!({
                "replayed": [
                    {"run_id": 1, "new_run_id": 3, "revision": 1},
                    {"run_id": 2, "new_run_id": 4, "revision": 1},
                ],
                "refused": [],
            })
        );
        assert_eq!(runs_held(&store), 4);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn under_supervision_nobody_else_replays_and_nothing_is_admitted() {
        use identity::test_members::{EDITOR, OWNER, identity, nobody, sign_out, signed_in};

        let store = two_ended_runs();
        let members = identity();
        let editor = signed_in(&members, EDITOR);
        let left = signed_in(&members, OWNER);
        // An owner of another sign-in than the one the server holds, and
        // one whose server has no sign-in set up at all.
        let elsewhere = identity();
        let stranger = signed_in(&elsewhere, OWNER);
        let alone = identity();
        let unset = signed_in(&alone, OWNER);
        // A member's next sign-in ends and clears away their earlier
        // session. This one is ended with nothing after it, so it is
        // refused for having ended, not for being gone.
        sign_out(&left);
        let callers = [
            ("an editor", Some(members.clone()), editor),
            ("an owner who signed out", Some(members.clone()), left),
            ("no session", Some(members.clone()), nobody()),
            (
                "an owner of another sign-in",
                Some(members.clone()),
                stranger,
            ),
            ("an owner, with no sign-in set up", None, unset),
        ];
        for (who, identity, access) in callers {
            let told = asked(
                &store,
                mcp_workflow::Supervisor::on_for_tests(),
                identity,
                access,
            )
            .await;
            assert!(
                matches!(told, Err(ApiError(Error::Forbidden))),
                "{who} was not refused"
            );
            // Refused whole: the plain run is not replayed the plain way
            // instead, and the supervised one is not admitted.
            assert_eq!(runs_held(&store), 2, "{who} had a run admitted");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn without_supervision_a_supervised_run_is_refused_alone_and_not_admitted() {
        use identity::test_members::{EDITOR, identity, signed_in};

        let store = two_ended_runs();
        let members = identity();
        let editor = signed_in(&members, EDITOR);
        let told = asked(&store, None, Some(members), editor)
            .await
            .ok()
            .unwrap();
        assert_eq!(
            told,
            serde_json::json!({
                "replayed": [{"run_id": 1, "new_run_id": 3, "revision": 1}],
                "refused": [{"run_id": 2, "error": "forbidden", "message": told["refused"][0]["message"]}],
            })
        );
        assert_eq!(runs_held(&store), 3);
    }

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
