use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_call_schema};
use reddington::model::{Error, LEASE_MS, MAX_OPEN_RUNS, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::profile_routines::{MissedOccurrencePolicy, RoutineSchedule};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_schedule::{
    WorkflowScheduleCommand, WorkflowScheduleDefinition, WorkflowScheduleOutcome,
};
use reddington::workflow_webhook::{WebhookCredential, WorkflowWebhookCommand};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

fn target(id: &str, value: Option<i64>) -> Value {
    let fields = value.map_or_else(|| json!({}), |value| json!({"child":value}));
    json!({"schema_version":5,"id":id,"name":"Child publication","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"leaf","kind":"set","fields":fields}
    ],"edges":[{"from":"start","from_port":"main","to":"leaf","to_port":"main"}]})
}

fn caller(id: &str, child: &str, revision: i64) -> Value {
    json!({"schema_version":7,"id":id,"name":"Pinned call","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"call","kind":"call","workflow_id":child,"revision":revision}
    ],"edges":[{"from":"start","from_port":"main","to":"call","to_port":"main"}]})
}

fn publication(workflow: Value, expected_revision: Option<i64>) -> Publication {
    Publication {
        workflow: serde_json::from_value(workflow).unwrap(),
        expected_revision,
    }
}

fn publish(store: &mut SqliteStore, workflow: Value, expected_revision: Option<i64>) {
    store
        .publish(publication(workflow, expected_revision))
        .unwrap();
}

fn request(workflow: &str, input: Value) -> StartRun {
    StartRun {
        workflow_id: workflow.into(),
        revision: None,
        idempotency_key: None,
        input: input.as_object().unwrap().clone(),
    }
}

fn prepared(store: &mut SqliteStore, data: Value) -> i64 {
    publish(store, target("child", None), None);
    publish(store, caller("parent", "child", 1), None);
    store.submit(request("parent", data), 1).unwrap().run_id
}

fn tick_at(store: &mut SqliteStore, now: i64) -> bool {
    tick(store, &PureExecutor, "driver", || now).unwrap()
}

fn drain(store: &mut SqliteStore, now: i64) {
    for _ in 0..260 {
        if !tick_at(store, now) {
            return;
        }
    }
    panic!("test workflow did not settle")
}

fn children(store: &SqliteStore, run: i64, event: &str) -> Vec<i64> {
    store
        .events(run, 0, 200)
        .unwrap()
        .into_iter()
        .filter(|item| item.kind == event)
        .map(|item| item.related_run.unwrap())
        .collect()
}

#[test]
fn workflow_call_requires_existing_pure_revision_and_bounded_tree() {
    let database = Database::new();
    let mut store = database.open();
    for revision in [0, -1, 1, 9_007_199_254_740_992] {
        assert!(matches!(
            store.publish(publication(caller("parent", "child", revision), None)),
            Err(Error::Invalid(_))
        ));
    }
    publish(&mut store, target("child", None), None);
    publish(&mut store, target("loop", None), None);
    assert!(matches!(
        store.publish(publication(caller("loop", "loop", 1), Some(1))),
        Err(Error::Invalid(_))
    ));
    for (name, child) in [
        ("level1", "child"),
        ("level2", "level1"),
        ("level3", "level2"),
        ("level4", "level3"),
    ] {
        publish(&mut store, caller(name, child, 1), None);
    }
    assert!(matches!(
        store.publish(publication(caller("level5", "level4", 1), None)),
        Err(Error::Invalid(_))
    ));

    let mut wide = caller("wide", "child", 1);
    for index in 0..15 {
        let id = format!("call-{index}");
        wide["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"kind":"call","workflow_id":"child","revision":1}));
        wide["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from":"start","from_port":"main","to":id,"to_port":"main"}));
    }
    assert!(matches!(
        store.publish(publication(wide, None)),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn workflow_call_reopens_awaiting_parent_and_replays_pinned_child_publication() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({"typed":1.0}));
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    let child = children(&store, root, "step.child_admitted")[0];
    assert_eq!(store.run(child).unwrap().parent_run, Some(root));
    let parent = store.run(root).unwrap();
    let invocation = parent
        .steps
        .iter()
        .find(|node| node.node_id == "call")
        .unwrap();
    assert_eq!(
        (invocation.state.as_str(), invocation.child_run),
        ("awaiting_child", Some(child))
    );
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    assert_eq!(store.run(child).unwrap().state, "succeeded");
    assert_eq!(store.run(root).unwrap().state, "running");
    drop(store);
    let mut store = database.open();
    publish(&mut store, target("child", Some(99)), Some(1));
    publish(&mut store, caller("parent", "child", 2), Some(1));
    drain(&mut store, 2);
    let expected = json!({"outputs":{"leaf":{"typed":1.0}}});
    assert_eq!(json!(store.run(root).unwrap().output["call"]), expected);
    assert_eq!(children(&store, root, "step.child_resumed"), [child]);
    let replay = store.replay(root, 3).unwrap().run_id;
    drain(&mut store, 3);
    let new_child = children(&store, replay, "step.child_admitted")[0];
    assert_ne!(child, new_child);
    assert_eq!(store.run(new_child).unwrap().revision, 1);
    assert_eq!(store.run(replay).unwrap().replay_of, Some(root));
    assert_eq!(json!(store.run(replay).unwrap().output["call"]), expected);
}

#[test]
fn workflow_call_rolls_back_dispatch_and_rejects_the_old_epoch() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({}));
    assert!(tick_at(&mut store, 1));
    let old = store.claim("old", 1).unwrap().unwrap();
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control.execute_batch("CREATE TRIGGER bad_admission BEFORE INSERT ON events WHEN NEW.kind='step.child_admitted'
                           BEGIN SELECT RAISE(ABORT,'child event fault'); END;").unwrap();
    assert!(store.finish(&old, &old.input, 1).is_err());
    assert!(children(&store, root, "step.child_admitted").is_empty());
    assert_eq!(store.stats().unwrap().running, 1);
    assert_eq!(store.stats().unwrap().queued, 0);
    control
        .execute_batch("DROP TRIGGER bad_admission;")
        .unwrap();
    let now = 2 + LEASE_MS;
    let fresh = store.claim("fresh", now).unwrap().unwrap();
    assert!(matches!(
        store.finish(&old, &old.input, now),
        Err(Error::StaleLease)
    ));
    store.finish(&fresh, &fresh.input, now).unwrap();
    drain(&mut store, now);
    assert_eq!(children(&store, root, "step.child_admitted").len(), 1);
    assert_eq!(children(&store, root, "step.child_resumed").len(), 1);
}

#[test]
fn workflow_call_rollback_and_competing_worker_resume_produce_one_completion() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({}));
    for _ in 0..4 {
        assert!(tick_at(&mut store, 1));
    }
    let child = children(&store, root, "step.child_admitted")[0];
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER bad_resume BEFORE INSERT ON events WHEN NEW.kind='step.child_resumed'
                           BEGIN SELECT RAISE(ABORT,'resume event fault'); END;",
        )
        .unwrap();
    assert!(store.claim("worker", 1).is_err());
    assert_eq!(store.run(child).unwrap().state, "succeeded");
    assert_eq!(store.run(root).unwrap().state, "running");
    assert!(children(&store, root, "step.child_resumed").is_empty());
    control.execute_batch("DROP TRIGGER bad_resume").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    std::thread::scope(|creator| {
        for name in ["one", "two"] {
            let mut worker = database.open();
            let barrier = barrier.clone();
            creator.spawn(move || {
                barrier.wait();
                assert!(worker.claim(name, 1).unwrap().is_none());
            });
        }
    });
    assert_eq!(children(&store, root, "step.child_resumed"), [child]);
    assert_eq!(store.run(root).unwrap().state, "succeeded");
}

#[test]
fn workflow_call_cancellation_fences_a_child_and_blocks_direct_controls() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({}));
    for _ in 0..2 {
        assert!(tick_at(&mut store, 1));
    }
    let child = children(&store, root, "step.child_admitted")[0];
    let leased = store.claim("child-worker", 1).unwrap().unwrap();
    assert_eq!(leased.run_id, child);
    assert!(matches!(store.cancel(child, 2), Err(Error::Conflict(_))));
    assert!(matches!(store.replay(child, 2), Err(Error::Conflict(_))));
    store.cancel(root, 2).unwrap();
    assert!(matches!(
        store.finish(&leased, &leased.input, 2),
        Err(Error::StaleLease)
    ));
    assert_eq!(store.run(child).unwrap().state, "cancelled");
    assert_eq!(store.run(root).unwrap().state, "cancelled");
    assert!(children(&store, root, "step.child_resumed").is_empty());
}

#[test]
fn workflow_call_propagates_a_nested_terminal_failure() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, target("child", None), None);
    publish(&mut store, caller("middle", "child", 1), None);
    publish(&mut store, caller("parent", "middle", 1), None);
    let root = store
        .submit(request("parent", json!({})), 1)
        .unwrap()
        .run_id;
    for _ in 0..5 {
        assert!(tick_at(&mut store, 1));
    }
    let child = children(&store, root, "step.child_admitted")[0];
    let grandchild = children(&store, child, "step.child_admitted")[0];
    let leased = store.claim("faulty", 1).unwrap().unwrap();
    assert_eq!(leased.run_id, grandchild);
    store.fail(&leased, Failure::InvalidOutput, 1).unwrap();
    drain(&mut store, 1);
    for run in [root, child, grandchild] {
        assert_eq!(store.run(run).unwrap().state, "dead_letter");
    }
    assert_eq!(children(&store, root, "step.child_failed"), [child]);
    assert_eq!(children(&store, child, "step.child_failed"), [grandchild]);
}

#[test]
fn workflow_call_reservation_allows_child_admission_at_shared_capacity() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({}));
    publish(&mut store, target("independent", None), None);
    for _ in 0..(MAX_OPEN_RUNS - 2) {
        store.submit(request("independent", json!({})), 2).unwrap();
    }
    assert!(matches!(
        store.submit(request("independent", json!({})), 2),
        Err(Error::Capacity)
    ));
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    let child = children(&store, root, "step.child_admitted")[0];
    assert_eq!(store.run(child).unwrap().state, "queued");
    assert!(matches!(
        store.submit(request("independent", json!({})), 2),
        Err(Error::Capacity)
    ));
    store.cancel(root, 2).unwrap();
    assert_eq!(store.run(child).unwrap().state, "cancelled");
    for _ in 0..2 {
        store.submit(request("independent", json!({})), 2).unwrap();
    }
    assert!(matches!(
        store.submit(request("independent", json!({})), 2),
        Err(Error::Capacity)
    ));
}

#[test]
fn workflow_call_reservation_is_charged_to_schedule_and_webhook_admission() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({}));
    super::publish(&mut store, 11, None);
    for _ in 0..(MAX_OPEN_RUNS - 2) {
        store.submit(super::admission(None), 100).unwrap();
    }
    let operator = SkillAccess::Operator("fixture-operator");
    let schedule = WorkflowScheduleDefinition {
        workflow_id: "demo".into(),
        publication: 1,
        schedule: RoutineSchedule {
            anchor_ms: 120_000,
            interval_ms: None,
            grace_ms: 1_000,
            misfire: MissedOccurrencePolicy::Skip,
        },
    };
    store
        .create_workflow_schedule(operator, "once", schedule, || Ok(90_000))
        .unwrap();
    store
        .change_workflow_schedule(operator, "once", 1, WorkflowScheduleCommand::Enable, || {
            Ok(100_000)
        })
        .unwrap();
    let credential = WebhookCredential::parse(&format!("{}A", "B".repeat(42))).unwrap();
    store
        .create_workflow_webhook(operator, "entry", "demo", 1, &credential, || Ok(100_000))
        .unwrap();
    store
        .change_workflow_webhook(operator, "entry", 1, WorkflowWebhookCommand::Enable, || {
            Ok(101_000)
        })
        .unwrap();
    let auth = store
        .authorize_workflow_webhook(true, "entry", credential)
        .unwrap();
    let decisions = store
        .plan_workflow_schedules(true, 32, || Ok(120_000))
        .unwrap();
    assert_eq!(decisions[0].outcome, WorkflowScheduleOutcome::Capacity);
    let body = br#"{"event":7}"#;
    assert!(matches!(
        store.admit_workflow_webhook(true, &auth, "event", body, || Ok(120_000)),
        Err(Error::Capacity)
    ));
    store.cancel(root, 120_001).unwrap();
    let decisions = store
        .plan_workflow_schedules(true, 32, || Ok(120_001))
        .unwrap();
    assert_eq!(decisions[0].outcome, WorkflowScheduleOutcome::Scheduled);
    assert!(
        !store
            .admit_workflow_webhook(true, &auth, "event", body, || Ok(120_001))
            .unwrap()
            .reused
    );
}

#[test]
fn workflow_call_does_not_publish_an_oversized_child_envelope() {
    let database = Database::new();
    let mut store = database.open();
    let root = prepared(&mut store, json!({"large":"x".repeat(65_518)}));
    drain(&mut store, 1);
    let child = children(&store, root, "step.child_admitted")[0];
    assert_eq!(store.run(child).unwrap().state, "succeeded");
    let parent = store.run(root).unwrap();
    assert_eq!(parent.state, "dead_letter");
    assert!(parent.output.is_empty());
    assert_eq!(
        parent
            .steps
            .iter()
            .find(|step| step.node_id == "call")
            .unwrap()
            .failure
            .as_deref(),
        Some("invalid_output")
    );
}

#[test]
fn workflow_call_migrates_v25_and_keeps_an_armed_timer_unchanged() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version":6,"id":"old","name":"Old timed revision",
            "nodes":[{"kind":"manual","id":"start"},{"kind":"wait","id":"deadline","wait_ms":20}],
            "edges":[{"from":"start","from_port":"main","to":"deadline","to_port":"main"}]
        }),
        None,
    );
    let old = store.submit(request("old", json!({})), 1).unwrap().run_id;
    drain(&mut store, 1);
    let snapshot = serde_json::to_value(store.run(old).unwrap()).unwrap();
    let events = serde_json::to_value(store.events(old, 0, 200).unwrap()).unwrap();
    drop(store);
    let prior = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_call_schema(&prior);
    prior.execute_batch("PRAGMA user_version=25").unwrap();
    let mut store = database.open();
    assert_eq!(
        prior
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        serde_json::to_value(store.run(old).unwrap()).unwrap(),
        snapshot
    );
    assert_eq!(
        serde_json::to_value(store.events(old, 0, 200).unwrap()).unwrap(),
        events
    );
    let newest = prepared(&mut store, json!({}));
    drain(&mut store, 21);
    assert_eq!(store.run(old).unwrap().state, "succeeded");
    assert_eq!(store.run(newest).unwrap().state, "succeeded");
}
