use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_failure_handler_schema};
use reddington::effects::{EffectRequest, Grant, Policy, TOOL};
use reddington::model::{Error, MAX_OPEN_RUNS, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_portability::PublicationRef;
use rusqlite::Connection;
use serde_json::json;
use std::cell::Cell;
use std::sync::Barrier;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("operator");

fn publication(workflow: &str, stamp: i64, expected_revision: Option<i64>) -> Publication {
    let doc = json!({"schema_version":1,"id":workflow,"name":"Failure fixture","nodes":[
        {"id":"start","kind":"manual"},{"id":"output","kind":"set","fields":{"stamp":stamp}}
    ],"edges":[{"from":"start","to":"output"}]});
    Publication {
        workflow: serde_json::from_value(doc).unwrap(),
        expected_revision,
    }
}

fn pin(workflow: &str, revision: i64) -> PublicationRef {
    PublicationRef {
        id: workflow.into(),
        revision,
    }
}

fn initialize(store: &mut SqliteStore) {
    for workflow in ["source", "handler", "free"] {
        store.publish(publication(workflow, 1, None)).unwrap();
    }
    store
        .configure_failure_handler(OPERATOR, pin("source", 1), pin("handler", 1), 0, true, 0)
        .unwrap();
}

fn request(workflow: &str) -> StartRun {
    StartRun {
        workflow_id: workflow.into(),
        revision: Some(1),
        idempotency_key: None,
        input: json!({"fixture_input":"private example"})
            .as_object()
            .unwrap()
            .clone(),
    }
}

fn fail(store: &mut SqliteStore, now: i64) -> i64 {
    let source = store.submit(request("source"), now).unwrap().run_id;
    let lease = store.claim("source-worker", now).unwrap().unwrap();
    assert_eq!(lease.run_id, source);
    store.fail(&lease, Failure::InvalidOutput, now + 1).unwrap();
    source
}

#[test]
fn failure_handler_pins_versions_sanitizes_input_and_protects_replay_and_effects() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    store
        .configure_failure_handler(OPERATOR, pin("handler", 1), pin("source", 1), 0, true, 0)
        .unwrap();
    assert_eq!(
        store.failure_handler_binding(SkillAccess::Profile("profile"), &pin("source", 1)),
        Err(Error::Forbidden),
    );
    assert!(matches!(
        store.configure_failure_handler(OPERATOR, pin("source", 1), pin("handler", 1), 0, true, 0),
        Err(Error::Conflict(_)),
    ));
    let source = fail(&mut store, 1);
    let pending = store.run(source).unwrap();
    assert_eq!(pending.state, "dead_letter");
    assert_eq!(pending.failure_delivery.unwrap().state, "pending");
    store.publish(publication("handler", 2, Some(1))).unwrap();
    drop(store);

    let mut store = database.open();
    for now in 4..8 {
        tick(&mut store, &PureExecutor, "handler-worker", || now).unwrap();
    }
    let receipt = store.run(source).unwrap().failure_delivery.unwrap();
    assert_eq!(receipt.target, pin("handler", 1));
    let handler = receipt.handler_run.unwrap();
    let run = store.run(handler).unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(run.failure_source, Some(source));
    assert!(run.failure_delivery.is_none());
    assert_eq!(run.output["output"]["stamp"], 1);
    assert_eq!(
        serde_json::to_value(&run.input).unwrap(),
        json!({
            "version":1,"source_run":source,"workflow":"source","revision":1,"node":"start",
            "reason":"invalid_output","failed_ms":2
        })
    );
    assert!(matches!(store.replay(handler, 9), Err(Error::Forbidden)));
    let local = Policy {
        socket: database.0.join("unused.sock"),
        replay_safe: true,
        grants: vec![Grant {
            profile: "alpha".into(),
            workflow: "handler".into(),
            revision: 1,
            tool: TOOL.into(),
            compensate: false,
        }],
    };
    let effect = EffectRequest {
        run_id: handler,
        turn_id: 1,
        request_key: "attempt".into(),
        reservation: "slot".into(),
        compensate_of: None,
    };
    assert!(matches!(
        store.request_effect(effect, &local, 9, "operator"),
        Err(Error::Forbidden)
    ));
    let history = store.events(source, 0, 200).unwrap();
    assert_eq!(
        history
            .iter()
            .filter(|event| event.kind == "handler.admitted" && event.related_run == Some(handler))
            .count(),
        1
    );
    for workflow in ["source", "handler"] {
        store
            .configure_run_retention(OPERATOR, workflow, 0, Some(1))
            .unwrap();
        let review = store
            .preview_run_retention(OPERATOR, workflow, None, 100)
            .unwrap();
        assert!(review.plan.candidates.is_empty());
        assert_eq!(review.protected, 1);
    }
}

#[test]
fn failure_handler_leaves_transient_and_unbound_origins_out_of_terminal_dispatch() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let source = store.submit(request("source"), 1).unwrap().run_id;
    let first = store.claim("worker", 1).unwrap().unwrap();
    store.fail(&first, Failure::Transient, 2).unwrap();
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "armed"
    );
    assert!(store.claim("worker", 101).unwrap().is_none());
    let second = store.claim("worker", 102).unwrap().unwrap();
    assert_eq!(second.attempt, 2);
    store.cancel(source, 103).unwrap();
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "released"
    );
    assert!(matches!(
        store.fail(&second, Failure::InvalidOutput, 103),
        Err(Error::StaleLease)
    ));
    let partial = store
        .submit_partial(request("source"), "start", 104)
        .unwrap()
        .run_id;
    let claim = store.claim("worker", 104).unwrap().unwrap();
    assert_eq!(claim.run_id, partial);
    store.fail(&claim, Failure::InvalidOutput, 105).unwrap();
    assert!(store.run(partial).unwrap().failure_delivery.is_none());
    let replay = store.replay(source, 106).unwrap().run_id;
    let claim = store.claim("worker", 106).unwrap().unwrap();
    assert_eq!(claim.run_id, replay);
    store.fail(&claim, Failure::InvalidOutput, 107).unwrap();
    assert!(store.run(replay).unwrap().failure_delivery.is_none());
    assert!(store.claim("worker", 108).unwrap().is_none());
}

#[test]
fn failure_handler_persists_backpressure_after_restart_and_rechecks_revocation() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let source = fail(&mut store, 1);
    let holders: Vec<_> = (0..MAX_OPEN_RUNS)
        .map(|_| store.submit(request("free"), 3).unwrap().run_id)
        .collect();
    assert_eq!(store.claim("other", 4).unwrap().unwrap().run_id, holders[0]);
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().due_ms,
        Some(1004)
    );
    store.cancel(holders[0], 5).unwrap();
    drop(store);

    let mut store = database.open();
    assert_eq!(
        store.claim("other", 1003).unwrap().unwrap().run_id,
        holders[1]
    );
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "pending"
    );
    store
        .configure_failure_handler(
            OPERATOR,
            pin("source", 1),
            pin("handler", 1),
            1,
            false,
            1003,
        )
        .unwrap();
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "disarmed"
    );
    assert!(store.claim("other", 1004).unwrap().is_some());
    assert!(store.runs("handler", i64::MAX).unwrap().is_empty());
}

#[test]
fn handler_reservation_capacity_is_separate_from_the_execution_queue() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let mut reserved = Vec::new();
    for _ in 0..MAX_OPEN_RUNS {
        reserved.push(store.submit(request("source"), 1).unwrap().run_id);
    }
    let lease = store.claim("worker", 1).unwrap().unwrap();
    assert_eq!(lease.run_id, reserved[0]);
    store.fail(&lease, Failure::InvalidOutput, 2).unwrap();
    assert_eq!(store.stats().unwrap().queued, MAX_OPEN_RUNS - 1);
    assert_eq!(
        store.submit(request("source"), 3).map(|_| ()),
        Err(Error::Capacity)
    );
    let unbound = store.submit(request("free"), 3).unwrap().run_id;
    assert!(!reserved.contains(&unbound));
    store.cancel(reserved[1], 4).unwrap();
    assert!(store.submit(request("source"), 5).is_ok());
}

#[test]
fn overdue_failure_delivery_expires_before_claiming_a_handler() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let source = fail(&mut store, 1);
    drop(store);

    let mut store = database.open();
    assert!(store.claim("worker", 86_400_002).unwrap().is_none());
    let expires = store.run(source).unwrap().failure_delivery.unwrap();
    assert_eq!(expires.state, "expired");
    assert!(expires.handler_run.is_none());
    assert!(
        store
            .events(source, 0, 200)
            .unwrap()
            .iter()
            .any(|event| event.kind == "handler.expired")
    );
}

#[test]
fn failure_binding_update_rolls_back_if_authority_expires_before_commit() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let source = fail(&mut store, 1);
    let checks = Cell::new(0);
    let rejected = store.configure_failure_handler_with_clock(
        OPERATOR,
        pin("source", 1),
        pin("handler", 1),
        1,
        false,
        || {
            let checked = checks.get();
            checks.set(checked + 1);
            if checked == 0 {
                Ok(3)
            } else {
                Err(Error::Forbidden)
            }
        },
    );
    assert_eq!(rejected, Err(Error::Forbidden));
    assert_eq!(checks.get(), 2);
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "pending"
    );
    let binding = store
        .failure_handler_binding(OPERATOR, &pin("source", 1))
        .unwrap()
        .unwrap();
    assert!(binding.enabled);
    assert_eq!(binding.generation, 1);
    let audit = store
        .failure_handler_binding_events(OPERATOR, &pin("source", 1), 0, 50)
        .unwrap();
    assert_eq!(audit.items.len(), 1);
}

#[test]
fn failure_handler_rolls_back_terminalization_and_handler_admission_on_audit_errors() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    let source = store.submit(request("source"), 1).unwrap().run_id;
    let lease = store.claim("worker", 1).unwrap().unwrap();
    let connection = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_pending BEFORE INSERT ON events WHEN NEW.kind='handler.pending'
         BEGIN SELECT raise(ABORT,'controlled checkpoint failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        store.fail(&lease, Failure::InvalidOutput, 2),
        Err(Error::Storage(_))
    ));
    let run = store.run(source).unwrap();
    assert_eq!(run.state, "running");
    assert_eq!(run.failure_delivery.unwrap().state, "armed");
    connection
        .execute_batch("DROP TRIGGER fail_pending")
        .unwrap();
    store.fail(&lease, Failure::InvalidOutput, 2).unwrap();

    connection
        .execute_batch(
            "CREATE TRIGGER fail_admit BEFORE INSERT ON events WHEN NEW.kind='handler.admitted'
         BEGIN SELECT raise(ABORT,'controlled admission failure'); END;",
        )
        .unwrap();
    assert!(matches!(store.claim("worker", 3), Err(Error::Storage(_))));
    assert_eq!(
        store.run(source).unwrap().failure_delivery.unwrap().state,
        "pending"
    );
    assert!(store.runs("handler", i64::MAX).unwrap().is_empty());
    connection.execute_batch("DROP TRIGGER fail_admit").unwrap();
    let claim = store.claim("worker", 4).unwrap().unwrap();
    assert_eq!(
        store
            .run(source)
            .unwrap()
            .failure_delivery
            .unwrap()
            .handler_run,
        Some(claim.run_id)
    );
}

#[test]
fn concurrent_workers_admit_one_handler_and_cannot_create_a_failure_cascade() {
    let database = Database::new();
    let mut store = database.open();
    initialize(&mut store);
    store
        .configure_failure_handler(OPERATOR, pin("handler", 1), pin("source", 1), 0, true, 0)
        .unwrap();
    let source = fail(&mut store, 1);
    let mut other = database.open();
    let barrier = Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let job = scope.spawn(|| {
            barrier.wait();
            other.claim("other", 5).unwrap()
        });
        barrier.wait();
        (store.claim("worker", 5).unwrap(), job.join().unwrap())
    });
    let (actual, owner) = match (first, second) {
        (Some(claim), None) => (claim, &mut store),
        (None, Some(claim)) => (claim, &mut other),
        result => panic!("unexpected claims: {result:?}"),
    };
    assert_eq!(
        owner
            .run(source)
            .unwrap()
            .failure_delivery
            .unwrap()
            .handler_run,
        Some(actual.run_id)
    );
    owner.fail(&actual, Failure::InvalidOutput, 6).unwrap();
    assert!(owner.run(actual.run_id).unwrap().failure_delivery.is_none());
    assert!(owner.claim("worker", 7).unwrap().is_none());
}

#[test]
fn failure_handler_migration_keeps_unbound_v31_runs_unchanged() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication("source", 1, None)).unwrap();
    let source = store.submit(request("source"), 1).unwrap().run_id;
    let claim = store.claim("worker", 1).unwrap().unwrap();
    store.fail(&claim, Failure::InvalidOutput, 2).unwrap();
    let old = serde_json::to_value(store.run(source).unwrap()).unwrap();
    drop(store);
    let connection = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_failure_handler_schema(&connection);
    connection.pragma_update(None, "user_version", 31).unwrap();

    let store = database.open();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!(
        serde_json::to_value(store.run(source).unwrap()).unwrap(),
        old
    );
}
