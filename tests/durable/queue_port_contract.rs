//! Core execution scenarios against the workflow, queue and event ports.
//!
//! A factory opens independent connections to the same fixture store. The
//! caller supplies a fresh store for each case. Time is controlled through
//! the queue contract so deadline boundaries remain deterministic.

use reddington::model::{
    Error, LEASE_MS, MAX_ATTEMPTS, MAX_OPEN_RUNS, Publication, StartRun, Workflow,
};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, NodeExecutor, WorkflowStore};
use reddington::worker::{PureExecutor, tick};
use serde_json::json;
use std::sync::Barrier;

pub(super) fn workflow(value: i64) -> Workflow {
    serde_json::from_value(json!({
        "schema_version":1,"id":"demo","name":"Counter",
        "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"value":value}}],
        "edges":[{"from":"start","to":"set"}]
    }))
    .unwrap()
}

pub(super) fn admission(key: Option<&str>) -> StartRun {
    StartRun {
        workflow_id: "demo".into(),
        input: serde_json::from_value(json!({"origin":"fixture"})).unwrap(),
        idempotency_key: key.map(str::to_owned),
        revision: None,
    }
}

pub(super) fn publish(store: &mut impl WorkflowStore, value: i64, expected_revision: Option<i64>) {
    store
        .publish(Publication {
            workflow: workflow(value),
            expected_revision,
        })
        .unwrap();
}

pub(super) fn restart_after_checkpoint_uses_pinned_revision_and_ordered_events<S>(
    open: impl Fn() -> S,
) where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents,
{
    let mut db = open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(Some("once")), 100).unwrap();
    assert!(tick(&mut db, &PureExecutor, "w1", || 100).unwrap());
    publish(&mut db, 9, Some(1));
    assert!(matches!(
        db.publish(Publication {
            workflow: workflow(11),
            expected_revision: Some(1)
        }),
        Err(Error::Conflict(_))
    ));
    drop(db);

    let mut db = open();
    let reused = db.submit(admission(Some("once")), 110).unwrap();
    assert!(reused.reused);
    assert_eq!(reused.run_id, run.run_id);
    assert!(tick(&mut db, &PureExecutor, "w2", || 111).unwrap());
    assert!(!tick(&mut db, &PureExecutor, "w2", || 112).unwrap());
    let view = db.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.revision, 1);
    assert_eq!(view.output["set"]["value"], json!(7));
    assert_eq!(view.output["set"]["origin"], json!("fixture"));
    assert_eq!(
        view.steps
            .iter()
            .find(|s| s.node_id == "start")
            .unwrap()
            .attempt,
        1
    );

    let events = db.events(run.run_id, 0, 100).unwrap();
    assert_eq!(events.first().unwrap().kind, "run.queued");
    assert_eq!(events.last().unwrap().kind, "run.succeeded");
    assert_eq!(
        events.iter().filter(|e| e.kind == "step.succeeded").count(),
        2
    );
    assert!(
        events
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    let tail = db.events(run.run_id, events[0].sequence, 100).unwrap();
    assert_eq!(
        tail.iter().map(|event| event.sequence).collect::<Vec<_>>(),
        events[1..]
            .iter()
            .map(|event| event.sequence)
            .collect::<Vec<_>>()
    );
}

pub(super) fn heartbeat_and_fencing_prevent_a_stale_completion<S>(open: impl Fn() -> S)
where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents,
{
    let mut first = open();
    let mut second = open();
    publish(&mut first, 5, None);
    let run = first.submit(admission(None), 1_000).unwrap();
    let claim = first.claim("w1", 1_000).unwrap().unwrap();
    assert!(second.claim("w2", 1_001).unwrap().is_none());
    let forged = reddington::model::Claim {
        worker: "w2".into(),
        ..claim.clone()
    };
    assert_eq!(second.heartbeat(&forged, 1_002), Err(Error::StaleLease));
    assert_eq!(
        second.finish(&forged, &claim.input, 1_002),
        Err(Error::StaleLease)
    );
    assert_eq!(
        second.fail(&forged, Failure::Transient, 1_002),
        Err(Error::StaleLease)
    );
    let renewed = first.heartbeat(&claim, 1_030).unwrap();
    assert_eq!(renewed, 1_030 + LEASE_MS);
    assert!(second.claim("w2", renewed - 1).unwrap().is_none());
    let recovered = second.claim("w2", renewed).unwrap().unwrap();
    assert_eq!(recovered.run_id, run.run_id);
    assert!(recovered.epoch > claim.epoch);
    assert_eq!(recovered.attempt, 2);
    assert_eq!(first.heartbeat(&claim, renewed), Err(Error::StaleLease));
    assert_eq!(
        first.finish(&claim, &claim.input, renewed),
        Err(Error::StaleLease)
    );
    second
        .finish(&recovered, &recovered.input, renewed + 1)
        .unwrap();
    assert!(
        second
            .events(run.run_id, 0, 30)
            .unwrap()
            .iter()
            .any(|e| e.kind == "step.lease_expired")
    );
}

pub(super) fn concurrent_connections_issue_one_claim<S>(open: impl Fn() -> S)
where
    S: WorkflowStore + ExecutionQueue + Send,
{
    let mut store = open();
    publish(&mut store, 8, None);
    store.submit(admission(None), 10).unwrap();
    let mut first = open();
    let mut second = open();
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| first.claim("w1", 10).unwrap());
        let b = scope.spawn(|| second.claim("w2", 10).unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        usize::from(first.is_some()) + usize::from(second.is_some()),
        1
    );
}

pub(super) fn exhausted_attempts_move_to_dead_letter_and_retry_has_a_delay<S>(open: impl Fn() -> S)
where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents,
{
    let mut db = open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(None), 0).unwrap();
    let first = db.claim("w1", 0).unwrap().unwrap();
    db.fail(&first, Failure::Transient, 10).unwrap();
    assert!(db.claim("w1", 109).unwrap().is_none());
    let mut clock = 110;
    for attempt in 2..=MAX_ATTEMPTS {
        let lease = db.claim("w2", clock).unwrap().unwrap();
        assert_eq!(lease.attempt, attempt);
        clock = lease.deadline_ms;
    }
    assert!(db.claim("w3", clock).unwrap().is_none());
    assert_eq!(db.run(run.run_id).unwrap().state, "dead_letter");
    assert!(
        db.events(run.run_id, 0, 30)
            .unwrap()
            .iter()
            .any(|e| e.kind == "step.dead_letter")
    );
}

pub(super) fn admission_backpressure_keeps_known_idempotency_keys_retrievable<S>(
    open: impl Fn() -> S,
) where
    S: WorkflowStore + ExecutionQueue,
{
    let mut db = open();
    publish(&mut db, 7, None);
    let mut request = admission(Some("repeat"));
    request.input.insert("number".into(), json!(1.0));
    let accepted = db.submit(request.clone(), 0).unwrap();
    for _ in 1..MAX_OPEN_RUNS {
        db.submit(admission(None), 0).unwrap();
    }
    assert!(matches!(
        db.submit(admission(None), 1),
        Err(Error::Capacity)
    ));
    let receipt = db.submit(request.clone(), 1).unwrap();
    assert_eq!(receipt.run_id, accepted.run_id);
    assert_eq!(receipt.revision, accepted.revision);
    assert!(receipt.reused);
    let mut different = request.clone();
    different.input.clear();
    assert!(matches!(db.submit(different, 1), Err(Error::Conflict(_))));
    request.input.insert("number".into(), json!(1));
    assert!(matches!(db.submit(request, 1), Err(Error::Conflict(_))));
}

pub(super) fn cancel_fences_leased_work_and_replay_preserves_source_revision<S>(
    open: impl Fn() -> S,
) where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents,
{
    let mut db = open();
    publish(&mut db, 7, None);
    let first = db.submit(admission(None), 1).unwrap();
    let lease = db.claim("w1", 1).unwrap().unwrap();
    assert!(matches!(
        db.replay(first.run_id, 2),
        Err(Error::Conflict(_))
    ));
    assert_eq!(db.cancel(first.run_id, 2).unwrap().state, "cancelled");
    assert_eq!(db.cancel(first.run_id, 3).unwrap().state, "cancelled");
    assert_eq!(db.finish(&lease, &lease.input, 3), Err(Error::StaleLease));
    assert_eq!(db.stats().unwrap().cancelled, 1);
    publish(&mut db, 42, Some(1));
    let second = db.replay(first.run_id, 4).unwrap();
    assert_ne!(first.run_id, second.run_id);
    assert_eq!(second.revision, 1);
    assert!(tick(&mut db, &PureExecutor, "w2", || 5).unwrap());
    assert!(tick(&mut db, &PureExecutor, "w2", || 6).unwrap());
    let replayed = db.run(second.run_id).unwrap();
    assert_eq!(replayed.output["set"]["value"], json!(7));
    assert_eq!(replayed.replay_of, Some(first.run_id));
    assert_eq!(db.stats().unwrap().succeeded, 1);
    assert!(
        db.events(second.run_id, 0, 20)
            .unwrap()
            .iter()
            .any(|event| event.kind == "run.replayed")
    );
}

pub(super) fn concurrent_cancel_and_finish_commit_one_terminal_outcome<S>(open: impl Fn() -> S)
where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents + Send,
{
    let mut worker = open();
    let mut operator = open();
    publish(&mut worker, 7, None);
    let run = worker.submit(admission(None), 1).unwrap().run_id;
    assert!(tick(&mut worker, &PureExecutor, "worker", || 1).unwrap());
    let claim = worker.claim("worker", 2).unwrap().unwrap();
    let output = PureExecutor
        .execute(&claim.node, claim.input.clone())
        .unwrap();
    let barrier = Barrier::new(2);
    let (finished, cancelled) = std::thread::scope(|scope| {
        let finishing = scope.spawn(|| {
            barrier.wait();
            worker.finish(&claim, &output, 3)
        });
        let cancelling = scope.spawn(|| {
            barrier.wait();
            operator.cancel(run, 3)
        });
        (finishing.join().unwrap(), cancelling.join().unwrap())
    });
    let view = worker.run(run).unwrap();
    let set = view
        .steps
        .iter()
        .find(|step| step.node_id == "set")
        .unwrap();
    match view.state.as_str() {
        "succeeded" => {
            assert_eq!(finished, Ok(()));
            assert!(matches!(cancelled, Err(Error::Conflict(_))));
            assert_eq!(set.output.as_ref(), Some(&output));
        }
        "cancelled" => {
            assert_eq!(finished, Err(Error::StaleLease));
            assert_eq!(cancelled.unwrap().state, "cancelled");
            assert!(set.output.is_none());
        }
        state => panic!("unexpected run state {state}"),
    }
    let events = worker.events(run, 0, 50).unwrap();
    let terminals: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.kind.as_str(), "run.cancelled" | "run.succeeded"))
        .collect();
    assert_eq!(terminals.len(), 1);
    assert_eq!(terminals[0].kind, format!("run.{}", view.state));
}
