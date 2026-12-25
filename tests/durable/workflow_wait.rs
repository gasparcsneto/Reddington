use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_wait_schema};
use reddington::model::{Claim, Error, LEASE_MS, MAX_OPEN_RUNS, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

fn document(duration: i64) -> Value {
    json!({"schema_version":4,"id":"timed","name":"Timed workflow","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"wait","kind":"wait","wait_ms":duration}
    ],"edges":[{"from":"start","from_port":"main","to":"wait"}]})
}

fn publish(store: &mut SqliteStore, document: Value, expected_revision: Option<i64>) {
    store
        .publish(publication(document, expected_revision))
        .unwrap();
}

fn publication(document: Value, expected_revision: Option<i64>) -> Publication {
    Publication {
        workflow: serde_json::from_value(document).unwrap(),
        expected_revision,
        version_note: None,
    }
}

fn queue(store: &mut SqliteStore, now: i64) -> i64 {
    store.submit(request(), now).unwrap().run_id
}

fn request() -> StartRun {
    serde_json::from_value(
        json!({"workflow_id":"timed","input":{"message":"pinned", "float": 1.0}}),
    )
    .unwrap()
}

fn tick_at(store: &mut SqliteStore, now: i64) -> bool {
    tick(store, &PureExecutor, "worker", || now).unwrap()
}

fn claim_wait(store: &mut SqliteStore, now: i64) -> Claim {
    assert!(tick_at(store, now));
    let claim = store.claim("worker", now).unwrap().unwrap();
    assert_eq!(claim.node.id, "wait");
    claim
}

fn wait_step(store: &SqliteStore, run: i64) -> Value {
    let run = store.run(run).unwrap();
    serde_json::to_value(
        run.steps
            .into_iter()
            .find(|step| step.node_id == "wait")
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn wait_store_validates_version_duration_and_ports() {
    let mut store = Database::new().open();
    for duration in [0, -1, 86_400_001] {
        assert!(matches!(
            store.publish(publication(document(duration), None)),
            Err(Error::Invalid(_))
        ));
    }
    for literal in [json!(1.0), json!("1"), json!(true)] {
        let mut invalid = document(1);
        invalid["nodes"][1]["wait_ms"] = literal;
        assert!(serde_json::from_value::<reddington::model::Workflow>(invalid).is_err());
    }
    for change in [
        "old_version",
        "missing_duration",
        "wrong_port",
        "extra_fields",
        "wrong_node",
    ] {
        let mut invalid = document(1);
        match change {
            "old_version" => invalid["schema_version"] = json!(3),
            "missing_duration" => {
                invalid["nodes"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("wait_ms");
            }
            "wrong_port" => invalid["edges"][0]["from_port"] = json!("true"),
            "extra_fields" => invalid["nodes"][1]["fields"] = json!({}),
            "wrong_node" => invalid["nodes"][0]["wait_ms"] = json!(1),
            _ => unreachable!(),
        }
        assert!(
            matches!(
                store.publish(publication(invalid, None)),
                Err(Error::Invalid(_))
            ),
            "{change}"
        );
    }
    let valid = publication(document(86_400_000), None);
    assert!(valid.workflow.validate().is_err());
    store.publish(valid).unwrap();
}

#[test]
fn wait_store_reopens_and_replays_the_pinned_duration_and_predecessor() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, document(30), None);
    let run = queue(&mut store, 10);
    let mut claim = claim_wait(&mut store, 10);
    claim.node.wait_ms = Some(1);
    store
        .finish_with_clock(&claim, &Default::default(), &|| 14)
        .unwrap();
    assert!(matches!(
        store.finish(&claim, &claim.input, 15),
        Err(Error::StaleLease)
    ));
    let step = wait_step(&store, run);
    assert_eq!(step["state"], "sleeping");
    assert_eq!(step["timer_state"], "pending");
    assert_eq!(step["wake_ms"], 44);
    drop(store);
    let mut store = database.open();
    publish(&mut store, document(80), Some(1));
    assert!(store.claim("replacement", 43).unwrap().is_none());
    assert!(store.claim("replacement", 44).unwrap().is_none());
    assert_eq!(store.run(run).unwrap().output["wait"], request().input);
    let step = wait_step(&store, run);
    assert_eq!(step["attempt"], 1);
    assert_eq!(step["timer_state"], "resumed");
    let original = store.events(run, 0, 200).unwrap();
    assert_eq!(
        original
            .iter()
            .filter(|e| e.node_id.as_deref() == Some("wait") && e.kind == "step.claimed")
            .count(),
        1
    );
    let timed: Vec<_> = original
        .iter()
        .filter(|e| e.wake_ms.is_some())
        .map(|e| (e.kind.as_str(), e.time_ms, e.wake_ms))
        .collect();
    assert_eq!(
        timed,
        [
            ("step.wait_armed", 14, Some(44)),
            ("step.wait_elapsed", 44, Some(44))
        ]
    );

    let replay = store.replay(run, 100).unwrap().run_id;
    assert!(tick_at(&mut store, 100));
    assert!(tick_at(&mut store, 100));
    assert_eq!(store.run(replay).unwrap().revision, 1);
    assert_eq!(wait_step(&store, replay)["wake_ms"], 130);
    assert!(!tick_at(&mut store, 130));
    assert_eq!(store.run(replay).unwrap().output["wait"], request().input);
    assert_eq!(store.events(run, 0, 200).unwrap().len(), original.len());
}

#[test]
fn wait_store_rolls_back_arm_and_wake_and_fences_expired_claims() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, document(30), None);
    let run = queue(&mut store, 1);
    let first = claim_wait(&mut store, 1);
    let refreshed = store
        .claim("new-worker", 1 + LEASE_MS + 1)
        .unwrap()
        .unwrap();
    assert!(matches!(
        store.finish(&first, &first.input, 2 + LEASE_MS),
        Err(Error::StaleLease)
    ));
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER fail_arm BEFORE INSERT ON events WHEN new.kind='step.wait_armed'
                           BEGIN SELECT RAISE(ABORT,'arm fault'); END;",
        )
        .unwrap();
    assert!(
        store
            .finish(&refreshed, &refreshed.input, 2 + LEASE_MS)
            .is_err()
    );
    assert_eq!(wait_step(&store, run)["state"], "leased");
    assert!(wait_step(&store, run).get("wake_ms").is_none());
    control.execute_batch("DROP TRIGGER fail_arm;").unwrap();
    store
        .finish(&refreshed, &refreshed.input, 2 + LEASE_MS)
        .unwrap();
    control.execute_batch("CREATE TRIGGER fail_resume BEFORE INSERT ON events WHEN new.kind='step.succeeded' AND new.node_id='wait'
                           BEGIN SELECT RAISE(ABORT,'resume fault'); END;").unwrap();
    let deadline = 32 + LEASE_MS;
    assert!(store.claim("worker", deadline).is_err());
    assert_eq!(wait_step(&store, run)["timer_state"], "pending");
    assert!(
        !store
            .events(run, 0, 200)
            .unwrap()
            .iter()
            .any(|e| e.kind == "step.wait_elapsed")
    );
    control.execute_batch("DROP TRIGGER fail_resume;").unwrap();
    drop(store);
    let mut store = database.open();
    assert!(!tick_at(&mut store, deadline));
    assert_eq!(wait_step(&store, run)["attempt"], 2);
    assert_eq!(store.run(run).unwrap().state, "succeeded");
}

#[test]
fn wait_store_handles_branch_skip_cancel_and_parallel_failure() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = document(30);
    let nodes = spec["nodes"].as_array_mut().unwrap();
    nodes.push(
        json!({"id":"branch","kind":"condition","predicate":{"op":"exists","path":["message"]}}),
    );
    nodes.push(json!({"id":"z-parallel","kind":"set","fields":{}}));
    nodes.push(json!({"id":"skip","kind":"wait","wait_ms":10}));
    spec["edges"] = json!([
        {"from":"start","from_port":"main","to":"branch"},
        {"from":"branch","from_port":"true","to":"wait"},
        {"from":"branch","from_port":"true","to":"z-parallel"},
        {"from":"branch","from_port":"false","to":"skip"}
    ]);
    publish(&mut store, spec, None);
    for cancel in [true, false] {
        let run = queue(&mut store, 1);
        for _ in 0..3 {
            assert!(tick_at(&mut store, 1));
        }
        let steps = store.run(run).unwrap().steps;
        let skipped = steps.iter().find(|step| step.node_id == "skip").unwrap();
        assert_eq!(skipped.state, "skipped");
        assert_eq!(skipped.attempt, 0);
        assert!(skipped.wake_ms.is_none());
        if cancel {
            store.cancel(run, 31).unwrap();
            store.cancel(run, 31).unwrap();
            assert_eq!(
                store
                    .events(run, 0, 200)
                    .unwrap()
                    .iter()
                    .filter(|e| e.kind == "run.cancelled")
                    .count(),
                1
            );
        } else {
            let parallel = store.claim("worker", 30).unwrap().unwrap();
            store.fail(&parallel, Failure::InvalidOutput, 31).unwrap();
            assert_eq!(store.run(run).unwrap().state, "dead_letter");
        }
        assert!(!tick_at(&mut store, 31));
        assert_eq!(wait_step(&store, run)["timer_state"], "cancelled");
        assert!(
            !store
                .events(run, 0, 200)
                .unwrap()
                .iter()
                .any(|e| e.kind == "step.wait_elapsed")
        );
    }
}

#[test]
fn wait_store_batch_is_bounded_and_concurrent_workers_resume_once() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, document(50), None);
    let runs: Vec<_> = (0..MAX_OPEN_RUNS).map(|_| queue(&mut store, 1)).collect();
    for _ in 0..2 * MAX_OPEN_RUNS {
        assert!(tick_at(&mut store, 1));
    }
    assert_eq!(store.stats().unwrap().running, MAX_OPEN_RUNS);
    assert!(store.submit(request(), 2).is_err());
    assert!(store.claim("original", 51).unwrap().is_none());
    assert_eq!(store.stats().unwrap().succeeded, 32);
    for (index, run) in runs.iter().enumerate() {
        assert_eq!(
            wait_step(&store, *run)["timer_state"],
            if index < 32 { "resumed" } else { "pending" }
        );
    }
    let barrier = Arc::new(Barrier::new(3));
    std::thread::scope(|creator| {
        for worker in ["one", "two", "three"] {
            let mut independent = database.open();
            let barrier = barrier.clone();
            creator.spawn(move || {
                barrier.wait();
                assert!(independent.claim(worker, 51).unwrap().is_none());
            });
        }
    });
    assert_eq!(store.stats().unwrap().succeeded, MAX_OPEN_RUNS);
    for run in runs {
        assert_eq!(
            store
                .events(run, 0, 200)
                .unwrap()
                .iter()
                .filter(|event| event.kind == "step.wait_elapsed")
                .count(),
            1
        );
    }
}

#[test]
fn wait_store_migrates_v22_with_preserved_decisions() {
    let database = Database::new();
    let mut store = database.open();
    let mut old_document = document(10);
    old_document["schema_version"] = json!(3);
    old_document["nodes"][1] =
        json!({"id":"wait","kind":"condition","predicate":{"op":"exists","path":["message"]}});
    publish(&mut store, old_document, None);
    let run = queue(&mut store, 1);
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    let old_run = serde_json::to_value(store.run(run).unwrap()).unwrap();
    let old_events = serde_json::to_value(store.events(run, 0, 200).unwrap()).unwrap();
    drop(store);
    let previous = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_wait_schema(&previous);
    previous.execute_batch("PRAGMA user_version=22").unwrap();
    let mut store = database.open();
    assert_eq!(
        previous
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        serde_json::to_value(store.run(run).unwrap()).unwrap(),
        old_run
    );
    assert_eq!(
        serde_json::to_value(store.events(run, 0, 200).unwrap()).unwrap(),
        old_events
    );
    publish(&mut store, document(30), Some(1));
    let candidate = queue(&mut store, 10);
    let claim = claim_wait(&mut store, 10);
    // Move the persisted lease forward so the clock bound is exercised after fencing.
    let max = 253_402_300_799_999_i64;
    previous
        .execute(
            "UPDATE steps SET deadline_ms=?1 WHERE run_id=?2 AND node_id='wait'",
            [max, candidate],
        )
        .unwrap();
    assert!(matches!(
        store.finish(&claim, &claim.input, max - 20),
        Err(Error::Invalid(_))
    ));
    assert!(wait_step(&store, candidate).get("wake_ms").is_none());
    store.finish(&claim, &claim.input, max - 30).unwrap();
    assert_eq!(wait_step(&store, candidate)["wake_ms"], max);
}

#[test]
fn wait_store_cancel_and_due_scan_serialize_the_terminal_transition() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, document(30), None);
    for _ in 0..4 {
        let run = queue(&mut store, 1);
        assert!(tick_at(&mut store, 1));
        assert!(tick_at(&mut store, 1));
        let mut worker = database.open();
        let mut operator = database.open();
        let barrier = Barrier::new(2);
        let cancelled = std::thread::scope(|creator| {
            creator.spawn(|| {
                barrier.wait();
                assert!(worker.claim("resolver", 31).unwrap().is_none());
            });
            barrier.wait();
            operator.cancel(run, 31)
        });
        let step = wait_step(&store, run);
        let events = store.events(run, 0, 200).unwrap();
        let elapsed = events
            .iter()
            .filter(|event| event.kind == "step.wait_elapsed")
            .count();
        match cancelled {
            Ok(run) => {
                assert_eq!(run.state, "cancelled");
                assert_eq!(step["timer_state"], "cancelled");
                assert_eq!(elapsed, 0);
            }
            Err(Error::Conflict(_)) => {
                assert_eq!(store.run(run).unwrap().state, "succeeded");
                assert_eq!(step["timer_state"], "resumed");
                assert_eq!(elapsed, 1);
            }
            Err(other) => panic!("unexpected cancellation failure: {other:?}"),
        }
    }
}
