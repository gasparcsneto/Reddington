use super::{
    CURRENT_SCHEMA_VERSION, Database, admission, publish, remove_workflow_conditions_schema,
};
use reddington::model::{Error, LEASE_MS, Publication, StartRun, Workflow};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::profile_routines::{MissedOccurrencePolicy, RoutineSchedule};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_conditions::Port;
use reddington::workflow_schedule::WorkflowScheduleDefinition;
use reddington::workflow_webhook::WebhookCredential;
use rusqlite::Connection;
use serde_json::{Value, json};

const MCP_FIXTURE: &str = "350811c5637e3e11fe34efc431e75e77c53c7dbea47f0125ebea3c5934a00b2b";

fn document(threshold: i64) -> Value {
    json!({"schema_version":3,"id":"conditional","name":"Local routing","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"test","kind":"condition","predicate":{"op":"gt","path":["value"],"value":threshold}},
        {"id":"yes","kind":"set","fields":{"routed":"yes"}},
        {"id":"keep","kind":"set","fields":{"copy":true}},
        {"id":"no","kind":"condition","predicate":{"op":"exists","path":["extra"]}},
        {"id":"fallback","kind":"set","fields":{"routed":"fallback"}},
    ],"edges":[
        {"from":"start","from_port":"main","to":"test"},
        {"from":"test","from_port":"true","to":"yes"},
        {"from":"test","from_port":"true","to":"keep"},
        {"from":"test","from_port":"false","to":"no"},
        {"from":"no","from_port":"false","to":"fallback"},
    ]})
}

fn publication(document: Value, expected_revision: Option<i64>) -> Publication {
    Publication {
        workflow: serde_json::from_value(document).unwrap(),
        expected_revision,
        version_note: None,
    }
}

fn queue(store: &mut SqliteStore, input: Value, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "conditional".into(),
                input: input.as_object().unwrap().clone(),
                idempotency_key: None,
                revision: None,
            },
            now,
        )
        .unwrap()
        .run_id
}

fn drive(store: &mut SqliteStore, now: i64) {
    for instant in now..now + 100 {
        if !tick(store, &PureExecutor, "worker", || instant).unwrap() {
            return;
        }
    }
    panic!("workflow did not settle");
}

#[test]
fn conditions_migrate_v21_runs_of_both_legacy_versions_without_changes() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 17, None);
    let v1 = store.submit(admission(None), 1).unwrap().run_id;
    drive(&mut store, 1);
    let doc: Workflow =
        serde_json::from_str(include_str!("../fixtures/workflow-mcp-v2.json")).unwrap();
    let workflow_id = doc.id.clone();
    store
        .publish_mcp(
            Publication {
                workflow: doc,
                expected_revision: None,
                version_note: None,
            },
            MCP_FIXTURE,
        )
        .unwrap();
    let v2 = store
        .submit_mcp(
            StartRun {
                stop_after: None,
                workflow_id,
                ..admission(None)
            },
            MCP_FIXTURE,
            10,
        )
        .unwrap()
        .run_id;
    assert!(tick(&mut store, &PureExecutor, "worker", || 10).unwrap());
    let before = [v1, v2].map(|id| {
        (
            serde_json::to_value(store.run(id).unwrap()).unwrap(),
            serde_json::to_value(store.events(id, 0, 200).unwrap()).unwrap(),
        )
    });
    assert_eq!(before[0].0["state"], "succeeded");
    assert!(
        before[1].0["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|step| step["state"] == "awaiting_approval")
    );
    drop(store);
    let previous = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_conditions_schema(&previous);
    previous.execute_batch("PRAGMA user_version=21;").unwrap();
    let mut store = database.open();
    assert_eq!(
        previous
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    for (id, old) in [v1, v2].into_iter().zip(before) {
        assert_eq!(serde_json::to_value(store.run(id).unwrap()).unwrap(), old.0);
        assert_eq!(
            serde_json::to_value(store.events(id, 0, 200).unwrap()).unwrap(),
            old.1
        );
    }
    store.publish(publication(document(5), None)).unwrap();
    let candidate = queue(&mut store, json!({"value":9}), 11);
    drive(&mut store, 11);
    assert_eq!(store.run(candidate).unwrap().state, "succeeded");
}

#[test]
fn conditions_validate_ports_predicates_and_preserve_trigger_eligibility() {
    let database = Database::new();
    let mut store = database.open();
    for port in [None, Some("main")] {
        let mut invalid = document(5);
        if let Some(port) = port {
            invalid["edges"][1]["from_port"] = json!(port);
        } else {
            invalid["edges"][1]
                .as_object_mut()
                .unwrap()
                .remove("from_port");
        }
        assert!(matches!(
            store.publish(publication(invalid, None)),
            Err(Error::Invalid(_))
        ));
    }
    for literal in [json!(1.0), json!({}), json!(9007199254740992_i64)] {
        let mut invalid = document(5);
        invalid["nodes"][1]["predicate"] = json!({"op":"eq","path":["value"],"value":literal});
        assert!(matches!(
            store.publish(publication(invalid, None)),
            Err(Error::Invalid(_))
        ));
    }
    store.publish(publication(document(5), None)).unwrap();
    let operator = SkillAccess::Operator("fixture-operator");
    let schedule = WorkflowScheduleDefinition {
        workflow_id: "conditional".into(),
        publication: 1,
        schedule: RoutineSchedule {
            anchor_ms: 500,
            interval_ms: None,
            grace_ms: 10,
            misfire: MissedOccurrencePolicy::Skip,
        },
    };
    assert!(matches!(
        store.create_workflow_schedule(operator, "entry", schedule, || Ok(1)),
        Err(Error::Invalid(_))
    ));
    let credential = WebhookCredential::parse(&format!("{}A", "C".repeat(42))).unwrap();
    assert!(matches!(
        store.create_workflow_webhook(operator, "entry", "conditional", 1, &credential, || Ok(1)),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn conditions_skip_subtrees_without_claims_and_unwired_port_is_a_leaf() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication(document(5), None)).unwrap();
    let first = queue(&mut store, json!({"value":8}), 1);
    let second = queue(&mut store, json!({"value":1,"extra":null}), 1);
    drive(&mut store, 1);
    let first_run = store.run(first).unwrap();
    assert_eq!(first_run.state, "succeeded");
    assert_eq!(
        first_run
            .output
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["keep", "yes"]
    );
    for name in ["no", "fallback"] {
        let ignored = first_run
            .steps
            .iter()
            .find(|step| step.node_id == name)
            .unwrap();
        assert_eq!(ignored.state, "skipped");
        assert_eq!(ignored.attempt, 0);
        assert_eq!(ignored.skipped_by.as_deref(), Some("test"));
        assert!(ignored.output.is_none());
    }
    let events = store.events(first, 0, 200).unwrap();
    let selection = events
        .iter()
        .position(|event| event.kind == "step.branch_selected")
        .unwrap();
    assert_eq!(events[selection].branch, Some(Port::True));
    for (offset, node) in [(1, "fallback"), (2, "no")] {
        let skip = &events[selection + offset];
        assert_eq!(skip.kind, "step.skipped");
        assert_eq!(skip.node_id.as_deref(), Some(node));
        assert_eq!(skip.decision.as_deref(), Some("test"));
        assert!(!events.iter().any(|event| event.kind == "step.claimed" && event.node_id.as_deref() == Some(node)));
    }
    let terminal = store.run(second).unwrap();
    assert_eq!(terminal.state, "succeeded");
    assert_eq!(
        serde_json::to_value(terminal.output).unwrap(),
        json!({"no":{"value":1,"extra":null}})
    );
}

#[test]
fn conditions_roll_back_and_retry_from_the_authoritative_predecessor() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication(document(5), None)).unwrap();
    let id = queue(&mut store, json!({"value":8}), 1);
    assert!(tick(&mut store, &PureExecutor, "worker", || 1).unwrap());
    let first = store.claim("worker", 2).unwrap().unwrap();
    store.fail(&first, Failure::Transient, 2).unwrap();
    assert!(store.claim("worker", 101).unwrap().is_none());
    let mut second = store.claim("worker", 102).unwrap().unwrap();
    second.input.insert("value".into(), json!(0));
    let connection = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER bad_skip BEFORE INSERT ON events WHEN NEW.kind='step.skipped'
                              BEGIN SELECT RAISE(ABORT, 'fixture'); END;",
        )
        .unwrap();
    assert!(matches!(
        store.finish(&second, &second.input, 103),
        Err(Error::Storage(_))
    ));
    let uncommitted = store.run(id).unwrap();
    assert!(
        uncommitted
            .steps
            .iter()
            .filter(|step| step.node_id != "test" && step.node_id != "start")
            .all(|step| step.state == "waiting")
    );
    assert!(
        !store
            .events(id, 0, 200)
            .unwrap()
            .iter()
            .any(|event| event.branch.is_some())
    );
    connection.execute_batch("DROP TRIGGER bad_skip;").unwrap();
    drop(store);
    let mut resumed = database.open();
    let third = resumed
        .claim("replacement", 102 + LEASE_MS)
        .unwrap()
        .unwrap();
    assert_eq!(third.epoch, 3);
    assert_eq!(
        resumed.finish(&second, &second.input, 102 + LEASE_MS),
        Err(Error::StaleLease)
    );
    resumed
        .finish(&third, &second.input, 103 + LEASE_MS)
        .unwrap();
    let checkpoint = resumed.run(id).unwrap();
    let condition = checkpoint
        .steps
        .iter()
        .find(|step| step.node_id == "test")
        .unwrap();
    assert_eq!(condition.chosen_port, Some(Port::True));
    assert_eq!(condition.output.as_ref().unwrap()["value"], 8);
    drop(resumed);
    let mut resumed = database.open();
    drive(&mut resumed, 104 + LEASE_MS);
    assert_eq!(
        resumed
            .events(id, 0, 200)
            .unwrap()
            .iter()
            .filter(|event| event.branch.is_some())
            .count(),
        1
    );
    assert_eq!(resumed.run(id).unwrap().state, "succeeded");
}

#[test]
fn conditions_replay_remains_pinned_when_a_new_publication_changes_the_predicate() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication(document(5), None)).unwrap();
    let original = queue(&mut store, json!({"value":8}), 1);
    drive(&mut store, 1);
    store.publish(publication(document(10), Some(1))).unwrap();
    let replay = store.replay(original, 100).unwrap();
    let latest = queue(&mut store, json!({"value":8}), 100);
    drive(&mut store, 100);
    let repeated = store.run(replay.run_id).unwrap();
    assert_eq!(repeated.revision, 1);
    assert_eq!(repeated.replay_of, Some(original));
    assert_eq!(repeated.output, store.run(original).unwrap().output);
    assert_eq!(store.run(latest).unwrap().revision, 2);
    assert_eq!(
        store.run(latest).unwrap().output["fallback"]["routed"],
        "fallback"
    );
}
