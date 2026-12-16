use super::Database;
use reddington::model::{Error, LEASE_MS, Node, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_expressions::Assignments;
use reddington::workflow_portability::PublicationRef;
use rusqlite::Connection;
use serde_json::{Value, json};

fn input(key: &str) -> Value {
    json!({"op":"input","path":[{"key":key}]})
}
fn literal(value: impl serde::Serialize) -> Value {
    json!({"op":"literal","value":value})
}
fn assignments() -> Value {
    json!({"cost": literal(100), "total": {"op":"add","left":input("cost"),"right":literal(3)},
        "typed": input("amount"), "copy": input("large")})
}
fn body(id: &str, fields: Value) -> Value {
    json!({"schema_version":8,"id":id,"name":"Transform fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"compute","kind":"transform","assignments":fields}
    ],"edges":[{"from":"start","from_port":"main","to":"compute","to_port":"main"}]})
}
fn publish(
    store: &mut SqliteStore,
    doc: Value,
    expected_revision: Option<i64>,
) -> reddington::model::Result<()> {
    store
        .publish(Publication {
            workflow: serde_json::from_value(doc).unwrap(),
            expected_revision,
        })
        .map(|_| ())
}
fn submit(store: &mut SqliteStore, workflow_id: &str, request: Value, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                workflow_id: workflow_id.into(),
                idempotency_key: None,
                revision: Some(1),
                input: request.as_object().unwrap().clone(),
            },
            now,
        )
        .unwrap()
        .run_id
}

fn drain(store: &mut SqliteStore, start: i64, run: i64) {
    for now in start..start + 30 {
        if matches!(
            store.run(run).unwrap().state.as_str(),
            "succeeded" | "dead_letter"
        ) {
            return;
        }
        tick(store, &PureExecutor, "expression-driver", || now).unwrap();
    }
    panic!("expression fixture did not settle");
}

fn test_data() -> Value {
    serde_json::from_str(r#"{"cost":2,"amount":1e0,"large":9007199254740993}"#).unwrap()
}

#[test]
fn workflow_expressions_worker_uses_a_typed_immutable_input_snapshot() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, body("arithmetic", assignments()), None).unwrap();
    let id = submit(&mut store, "arithmetic", test_data(), 1);
    drain(&mut store, 1, id);
    let run = store.run(id).unwrap();
    let output = &run.output["compute"];
    assert_eq!(output["cost"], 100);
    assert_eq!(output["total"], 5);
    assert!(output["typed"].is_f64());
    assert_eq!(output["copy"], json!(9_007_199_254_740_993u64));
    assert_eq!(run.input["cost"], 2);
    let operator = SkillAccess::Operator("operator");
    store
        .configure_run_retention(operator, "arithmetic", 0, Some(5))
        .unwrap();
    let retention = store
        .preview_run_retention(operator, "arithmetic", None, 20)
        .unwrap();
    assert_eq!(retention.plan.candidates[0].run_id, id);
}

#[test]
fn workflow_expressions_validate_configuration_and_syntax_budget() {
    let database = Database::new();
    let mut store = database.open();
    let mut legacy = body("legacy", assignments());
    legacy["schema_version"] = json!(7);
    assert!(matches!(
        publish(&mut store, legacy, None),
        Err(Error::Invalid(_))
    ));
    let mut wrong_node = body("legacy", assignments());
    wrong_node["nodes"][1]["kind"] = json!("set");
    assert!(matches!(
        publish(&mut store, wrong_node, None),
        Err(Error::Invalid(_))
    ));
    let mut expression = literal(0);
    for _ in 0..16 {
        expression = json!({"op":"add","left":literal(0),"right":expression});
    }
    assert!(matches!(
        publish(
            &mut store,
            body("too-deep", json!({"value":expression})),
            None
        ),
        Err(Error::Invalid(_))
    ));
    assert!(
        serde_json::from_str::<Assignments>(
            r#"{"x":{"op":"literal","value":1},"x":{"op":"literal","value":2}}"#
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<Assignments>(
            json!({"x":{"op":"input","path":[{"key":"x","index":1}]}})
        )
        .is_err()
    );
    assert!(serde_json::from_value::<Assignments>(json!({"x":{"op":"eval","code":"42"}})).is_err());
}

#[test]
fn workflow_expressions_short_circuit_and_report_only_sanitized_failure() {
    let database = Database::new();
    let mut store = database.open();
    let add = json!({"op":"add","left":input("amount"),"right":literal(1)});
    publish(
        &mut store,
        body(
            "check",
            json!({"result":{
                "op":"if","test": input("use_it"),"then":add,
                "otherwise":{"op":"default","value":input("missing"),"fallback":literal("other")}
            }}),
        ),
        None,
    )
    .unwrap();
    let ok = submit(
        &mut store,
        "check",
        json!({"use_it":false,"amount":"private fixture"}),
        1,
    );
    drain(&mut store, 1, ok);
    assert_eq!(store.run(ok).unwrap().output["compute"]["result"], "other");
    for (amount, expected) in [
        (json!("private fixture"), "expression_type"),
        (json!(9_007_199_254_740_991i64), "expression_range"),
    ] {
        let failed = submit(
            &mut store,
            "check",
            json!({"use_it":true,"amount":amount}),
            40,
        );
        drain(&mut store, 40, failed);
        let run = store.run(failed).unwrap();
        assert_eq!(run.state, "dead_letter");
        assert!(run.output.is_empty());
        let step = run
            .steps
            .iter()
            .find(|step| step.node_id == "compute")
            .unwrap();
        assert_eq!(step.failure.as_deref(), Some(expected));
        assert_eq!(step.attempt, 1);
        let events = store.events(failed, 0, 20).unwrap();
        assert!(
            !serde_json::to_string(&events)
                .unwrap()
                .contains("private fixture")
        );
    }
}

#[test]
fn workflow_expressions_rollback_fences_old_worker_and_replays_the_pinned_graph() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, body("pinned", assignments()), None).unwrap();
    let id = submit(&mut store, "pinned", test_data(), 1);
    assert!(tick(&mut store, &PureExecutor, "driver", || 1).unwrap());
    let old = store.claim("first", 1).unwrap().unwrap();
    let output = PureExecutor.execute(&old.node, old.input.clone()).unwrap();
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_transform BEFORE INSERT ON events
        WHEN NEW.kind='step.succeeded' AND NEW.node_id='compute'
        BEGIN SELECT RAISE(ABORT,'controlled expression failure'); END;",
    )
    .unwrap();
    let view_before = serde_json::to_value(store.run(id).unwrap()).unwrap();
    let events_before = serde_json::to_value(store.events(id, 0, 50).unwrap()).unwrap();
    assert!(store.finish(&old, &output, 1).is_err());
    assert_eq!(
        serde_json::to_value(store.run(id).unwrap()).unwrap(),
        view_before
    );
    assert_eq!(
        serde_json::to_value(store.events(id, 0, 50).unwrap()).unwrap(),
        events_before
    );
    db.execute_batch("DROP TRIGGER fail_transform").unwrap();
    drop(store);
    let mut store = database.open();
    publish(
        &mut store,
        body("pinned", json!({"total":literal(999)})),
        Some(1),
    )
    .unwrap();
    let now = LEASE_MS + 2;
    let fresh = store.claim("second", now).unwrap().unwrap();
    assert!(matches!(
        store.finish(&old, &output, now),
        Err(Error::StaleLease)
    ));
    let fresh_output = PureExecutor
        .execute(&fresh.node, fresh.input.clone())
        .unwrap();
    assert_eq!(fresh_output, output);
    store.finish(&fresh, &fresh_output, now).unwrap();
    let replay = store.replay(id, now + 1).unwrap().run_id;
    drain(&mut store, now + 1, replay);
    let repeated = store.run(replay).unwrap();
    assert_eq!(repeated.revision, 1);
    assert_eq!(repeated.output["compute"], output);
}

#[test]
fn workflow_expressions_compose_with_ir8_wait_batch_and_condition() {
    let database = Database::new();
    let mut store = database.open();
    let workflow = json!({"schema_version":8,"id":"composed","name":"Composed fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"wait","kind":"wait","wait_ms":1},
        {"id":"batch","kind":"batch","item_path":["items"],"batch_size":1},
        {"id":"transform","kind":"transform","assignments":{"first":{
            "op":"input","path":[{"key":"batches"},{"index":0},{"index":0}]
        }}},
        {"id":"route","kind":"condition","predicate":{"op":"eq","path":["first"],"value":8}},
        {"id":"done","kind":"set","fields":{"done":true}}
    ],"edges":[
        {"from":"start","from_port":"main","to":"wait","to_port":"main"},
        {"from":"wait","from_port":"main","to":"batch","to_port":"main"},
        {"from":"batch","from_port":"main","to":"transform","to_port":"main"},
        {"from":"transform","from_port":"main","to":"route","to_port":"main"},
        {"from":"route","from_port":"true","to":"done","to_port":"main"}
    ]});
    publish(&mut store, workflow, None).unwrap();
    let run = submit(&mut store, "composed", json!({"items":[8,9]}), 1);
    drain(&mut store, 1, run);
    assert_eq!(store.run(run).unwrap().output["done"]["first"], 8);
    let events = store.events(run, 0, 200).unwrap();
    for kind in [
        "step.wait_armed",
        "step.batch_checkpoint",
        "step.branch_selected",
    ] {
        assert!(
            events.iter().any(|event| event.kind == kind),
            "missing {kind}"
        );
    }
}

#[test]
fn workflow_expressions_calls_and_portability_preserve_v8_pins() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        body("child", json!({"value":literal(314)})),
        None,
    )
    .unwrap();
    let mut parent = json!({"schema_version":7,"id":"root","name":"Call transform","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"call","kind":"call","workflow_id":"child","revision":1}
    ],"edges":[{"from":"start","from_port":"main","to":"call","to_port":"main"}]});
    assert!(matches!(
        publish(&mut store, parent.clone(), None),
        Err(Error::Invalid(_))
    ));
    parent["schema_version"] = json!(8);
    publish(&mut store, parent, None).unwrap();
    let bytes = store
        .export_workflow_bundle(PublicationRef {
            id: "root".into(),
            revision: 1,
        })
        .unwrap();
    let plan = store.preview_workflow_bundle(&bytes, "v8").unwrap();
    let receipt = store
        .import_workflow_bundle(&bytes, "v8", &plan.confirmation)
        .unwrap();
    publish(
        &mut store,
        body("child", json!({"value":literal(999)})),
        Some(1),
    )
    .unwrap();
    let run = submit(&mut store, &receipt.plan.root_id, json!({}), 1);
    drain(&mut store, 1, run);
    assert_eq!(
        store.run(run).unwrap().output["call"]["outputs"]["compute"]["value"],
        314
    );
}

#[test]
fn workflow_expressions_caps_fuel_and_output_size() {
    let failure = |fields: Value, input: Value| {
        let node = serde_json::from_value::<Node>(
            json!({"id":"test","kind":"transform","assignments":fields}),
        )
        .unwrap();
        let assignments = node.assignments.as_ref().unwrap();
        assignments.validate().unwrap();
        PureExecutor
            .execute(&node, input.as_object().unwrap().clone())
            .unwrap_err()
            .code()
    };
    let mut source = json!(1);
    for _ in 0..16 {
        source = json!({"k":source});
    }
    let path = vec![json!({"key":"k"}); 16];
    let many: serde_json::Map<String, Value> = (0..32)
        .map(|i| (i.to_string(), json!({"op":"input","path":path})))
        .collect();
    assert_eq!(failure(Value::Object(many), source), "expression_budget");
    let source = json!({"text":"é".repeat(20_000)});
    assert_eq!(
        failure(json!({"copy":input("text")}), source),
        "payload_too_large"
    );
}
