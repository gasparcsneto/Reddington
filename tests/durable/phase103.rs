//! The time ceiling of a run (`limits.max_seconds`): at the queue, and for
//! runs nobody is working on or that are in the middle of a step.
use super::Database;
use reddington::model::{Error, Publication, RunView, StartRun, StepView};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::run_limits::LimitKind;
use reddington::sqlite::SqliteStore;
use reddington::studio_dlq::DlqListQuery;
use serde_json::{Value, json};

fn edge(from: &str, to: &str) -> Value {
    json!({"from": from, "from_port": "main", "to": to, "to_port": "main"})
}

fn set(id: &str) -> Value {
    json!({"id": id, "kind": "set", "fields": {id: true}})
}

/// start → first → second, with the given ceilings (`null` for none).
fn three_steps(id: &str, limits: Value) -> Value {
    let mut workflow = json!({
        "schema_version": 26, "id": id, "name": id,
        "nodes": [{"id": "start", "kind": "manual"}, set("first"), set("second")],
        "edges": [edge("start", "first"), edge("first", "second")],
    });
    if !limits.is_null() {
        workflow["limits"] = limits;
    }
    workflow
}

fn publish(store: &mut SqliteStore, workflow: Value) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn start(store: &mut SqliteStore, workflow_id: &str, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: workflow_id.into(),
                revision: None,
                idempotency_key: None,
                input: serde_json::Map::new(),
            },
            now,
        )
        .unwrap()
        .run_id
}

fn view(store: &SqliteStore, run: i64) -> RunView {
    ExecutionQueue::run(store, run).unwrap()
}

fn step<'a>(view: &'a RunView, node: &str) -> &'a StepView {
    view.steps.iter().find(|step| step.node_id == node).unwrap()
}

fn event_kinds(path: &Database, run: i64) -> Vec<String> {
    rusqlite::Connection::open(path.0.join("ledger.sqlite"))
        .unwrap()
        .prepare("SELECT kind FROM events WHERE run_id=?1 ORDER BY sequence")
        .unwrap()
        .query_map([run], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// A run past its time is handed no further step: the step it would have got
/// carries the ceiling's code and the run is dead-lettered.
#[test]
fn a_run_past_its_time_gets_no_further_step() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, three_steps("timed", json!({"max_seconds": 5})));
    let run = start(&mut store, "timed", 1_000);
    // Within its time: steps are handed out as ever, up to the last millisecond.
    let trigger = store.claim("w", 1_100).unwrap().unwrap();
    store.finish(&trigger, &trigger.input, 1_100).unwrap();
    let first = store.claim("w", 5_999).unwrap().unwrap();
    assert_eq!(first.node.id, "first");
    store.finish(&first, &first.input, 5_999).unwrap();
    // Five seconds after it was asked for, to the millisecond.
    assert!(store.claim("w", 6_000).unwrap().is_none());
    let ended = view(&store, run);
    assert_eq!(ended.state, "dead_letter");
    assert_eq!(ended.finished_ms, Some(6_000));
    assert_eq!(step(&ended, "first").state, "succeeded");
    assert_eq!(
        step(&ended, "second").failure.as_deref(),
        Some("run_limit_time")
    );
    assert_eq!(
        store.run_limits_view(run).unwrap().stopped_by,
        Some(LimitKind::Time)
    );
    assert!(event_kinds(&path, run).contains(&"run.limit_exceeded".to_owned()));
    // The stopped run is in the dead-letter queue like any other failed run.
    let failed = store.list_dlq(&DlqListQuery::default(), 6_001).unwrap();
    assert_eq!(failed.len(), 1);
    assert_eq!(
        (failed[0].run_id, failed[0].failed_node_id.as_deref()),
        (run, Some("second"))
    );
}

/// A run in the middle of a step is stopped by the pass over overdue runs:
/// the step in hand is settled with the ceiling's code, and the worker that
/// held it can no longer write its result.
#[test]
fn a_step_in_hand_is_settled_when_its_run_is_overdue() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, three_steps("timed", json!({"max_seconds": 3})));
    publish(&mut store, three_steps("free", Value::Null));
    let timed = start(&mut store, "timed", 1_000);
    let free = start(&mut store, "free", 1_000);
    let ended = start(&mut store, "timed", 1_000);
    // `ended` runs to its end before the time is up.
    let mut held = None;
    while let Some(claim) = store.claim("w", 1_200).unwrap() {
        if claim.run_id == timed && claim.node.id == "first" {
            // The worker keeps this one: a long call.
            held = Some(claim);
            continue;
        }
        if claim.run_id == free && claim.node.id == "first" {
            continue;
        }
        store.finish(&claim, &claim.input, 1_200).unwrap();
    }
    let held = held.unwrap();
    assert_eq!(view(&store, ended).state, "succeeded");
    assert_eq!(step(&view(&store, timed), "first").state, "leased");

    assert_eq!(store.stop_overdue_runs(3_999).unwrap(), Vec::<i64>::new());
    assert_eq!(store.stop_overdue_runs(4_000).unwrap(), vec![timed]);
    let stopped = view(&store, timed);
    assert_eq!(stopped.state, "dead_letter");
    assert_eq!(stopped.finished_ms, Some(4_000));
    assert_eq!(
        (
            step(&stopped, "first").state.as_str(),
            step(&stopped, "first").failure.as_deref()
        ),
        ("dead_letter", Some("run_limit_time"))
    );
    assert_eq!(step(&stopped, "second").state, "cancelled");
    assert_eq!(
        store.run_limits_view(timed).unwrap().stopped_by,
        Some(LimitKind::Time)
    );
    // The worker comes back with its result: too late, and nothing changes.
    assert!(matches!(
        store.finish(&held, &held.input, 4_500),
        Err(Error::StaleLease)
    ));
    assert_eq!(view(&store, timed).state, "dead_letter");
    assert!(view(&store, timed).output.is_empty());
    // Stopped once: a second pass finds nothing, and no step of it is handed out again.
    assert_eq!(
        store.stop_overdue_runs(9_000_000).unwrap(),
        Vec::<i64>::new()
    );
    assert!(
        store
            .claim("w", 9_000_000)
            .unwrap()
            .is_none_or(|claim| claim.run_id != timed)
    );
    // A run with no time ceiling is never touched, however old; nor is one that ended in time.
    assert_eq!(step(&view(&store, free), "first").state, "leased");
    assert_eq!(view(&store, free).state, "running");
    assert_eq!(view(&store, ended).state, "succeeded");
    assert_eq!(view(&store, ended).finished_ms, Some(1_200));
}

/// Time spent waiting counts: a run asleep in a wait node is stopped when its
/// time is up, and its timer never wakes it.
#[test]
fn a_run_that_only_waits_is_stopped_when_its_time_is_up() {
    let path = Database::new();
    let mut store = path.open();
    // The node after the wait sorts before it by name: the stop is still charged to the wait.
    publish(
        &mut store,
        json!({
            "schema_version": 26, "id": "patient", "name": "patient",
            "nodes": [{"id": "start", "kind": "manual"},
                      {"id": "pause", "kind": "wait", "wait_ms": 60_000}, set("after")],
            "edges": [edge("start", "pause"), edge("pause", "after")],
            "limits": {"max_seconds": 2}
        }),
    );
    let run = start(&mut store, "patient", 0);
    while let Some(claim) = store.claim("w", 100).unwrap() {
        store.finish(&claim, &claim.input, 100).unwrap();
    }
    let waiting = view(&store, run);
    assert_eq!(waiting.state, "running");
    assert_eq!(step(&waiting, "pause").state, "sleeping");
    assert_eq!(step(&waiting, "after").state, "waiting");

    assert_eq!(store.stop_overdue_runs(1_999).unwrap(), Vec::<i64>::new());
    assert_eq!(store.stop_overdue_runs(2_000).unwrap(), vec![run]);
    let stopped = view(&store, run);
    assert_eq!(stopped.state, "dead_letter");
    assert_eq!(
        (
            step(&stopped, "pause").state.as_str(),
            step(&stopped, "pause").failure.as_deref()
        ),
        ("dead_letter", Some("run_limit_time"))
    );
    assert_eq!(step(&stopped, "after").state, "cancelled");
    // Long after the wait would have ended, nothing of the run moves.
    assert!(store.claim("w", 120_000).unwrap().is_none());
    assert_eq!(view(&store, run).state, "dead_letter");
    assert_eq!(step(&view(&store, run), "after").state, "cancelled");
}

/// The ceiling is checked when the workflow is saved, is optional, and a new
/// revision's ceiling holds for the runs of that revision only.
#[test]
fn the_time_ceiling_is_validated_and_belongs_to_the_revision() {
    let path = Database::new();
    let mut store = path.open();
    for bad in [json!({"max_seconds": 0}), json!({"max_seconds": 604_801})] {
        let workflow: reddington::model::Workflow =
            serde_json::from_value(three_steps("timed", bad.clone())).unwrap();
        assert!(
            matches!(
                store.publish(Publication {
                    workflow,
                    expected_revision: None,
                    version_note: None
                }),
                Err(Error::Invalid(_))
            ),
            "{bad}"
        );
    }
    for unreadable in [json!({"max_seconds": 1.5}), json!({"max_seconds": -1})] {
        assert!(
            serde_json::from_value::<reddington::model::Workflow>(three_steps("timed", unreadable))
                .is_err()
        );
    }
    publish(
        &mut store,
        three_steps("timed", json!({"max_seconds": 604_800})),
    );
    let saved = WorkflowStore::revision(&store, "timed", None)
        .unwrap()
        .workflow;
    assert_eq!(saved.limits.unwrap().max_seconds, Some(604_800));
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["limits"],
        json!({"max_seconds": 604_800})
    );

    // A run of the first revision, then a second revision with a short ceiling.
    let old = start(&mut store, "timed", 0);
    let mut short = three_steps("timed", json!({"max_seconds": 1}));
    short["name"] = json!("timed again");
    store
        .publish(Publication {
            workflow: serde_json::from_value(short).unwrap(),
            expected_revision: Some(1),
            version_note: None,
        })
        .unwrap();
    let new = start(&mut store, "timed", 0);
    assert_eq!(store.stop_overdue_runs(5_000).unwrap(), vec![new]);
    assert_eq!(view(&store, old).state, "queued");
    assert_eq!(
        store.run_limits_view(old).unwrap().limits.max_seconds,
        Some(604_800)
    );
    assert_eq!(
        store.run_limits_view(new).unwrap().limits.max_seconds,
        Some(1)
    );
    // The same pass again, with the ceilings now remembered, changes nothing.
    assert_eq!(store.stop_overdue_runs(5_001).unwrap(), Vec::<i64>::new());
}

#[test]
fn corrupt_revision_cannot_starve_other_due_runs() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        three_steps("damaged", json!({"max_seconds": 2})),
    );
    publish(
        &mut store,
        three_steps("healthy", json!({"max_seconds": 2})),
    );
    let damaged = start(&mut store, "damaged", 1_000);
    let healthy = start(&mut store, "healthy", 1_000);
    // A malformed on-disk document simulates an unreadable revision.
    // Never write invalid data through the real publication API.
    let raw = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    raw.execute(
        "UPDATE revisions SET document='not-json' WHERE workflow_id='damaged'",
        [],
    )
    .unwrap();
    let report = store.stop_overdue_runs_report(4_000).unwrap();
    assert_eq!(report.failures, 1);
    assert_eq!(report.stopped, vec![healthy]);
    assert_eq!(view(&store, healthy).state, "dead_letter");
    let unresolved: String = raw
        .query_row("SELECT state FROM runs WHERE id=?1", [damaged], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(unresolved, "queued");
    assert!(store.stop_overdue_runs(5_000).is_err());
}
