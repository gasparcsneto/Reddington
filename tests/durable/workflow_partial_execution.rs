use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_partial_schema};
use reddington::agent::{DeterministicProvider, TurnRequest};
use reddington::effects::{EffectRequest, Grant, Policy, TOOL};
use reddington::model::{Error, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::Barrier;

fn manual() -> Value {
    json!({"schema_version":1,"id":"early","name":"Partial fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"left","kind":"set","fields":{"branch":"left"}},
        {"id":"right","kind":"set","fields":{"branch":"right"}},
        {"id":"after","kind":"set","fields":{"complete":true}}
    ],"edges":[{"from":"start","to":"left"},{"from":"start","to":"right"},{"from":"left","to":"after"}]})
}
fn conditional() -> Value {
    json!({"schema_version":3,"id":"condition","name":"Conditional fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"condition","kind":"condition","predicate":{"op":"exists","path":["flag"]}},
        {"id":"yes","kind":"set","fields":{"route":"yes"}},
        {"id":"no","kind":"set","fields":{"route":"no"}}
    ],"edges":[{"from":"start","from_port":"main","to":"condition"},
                {"from":"condition","from_port":"true","to":"yes"},
                {"from":"condition","from_port":"false","to":"no"}]})
}
fn publish(store: &mut SqliteStore, workflow: Value, expected_revision: Option<i64>) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision,
        })
        .unwrap();
}
fn request(id: &str, revision: Option<i64>, key: Option<&str>, input: Value) -> StartRun {
    StartRun {
        workflow_id: id.into(),
        revision,
        idempotency_key: key.map(str::to_owned),
        input: input.as_object().unwrap().clone(),
    }
}
fn drain(store: &mut SqliteStore, run: i64, first: i64) {
    for now in first..first + 20 {
        if matches!(
            store.run(run).unwrap().state.as_str(),
            "succeeded" | "dead_letter"
        ) {
            return;
        }
        tick(store, &PureExecutor, "partial-worker", || now).unwrap();
    }
    panic!("partial fixture did not settle");
}

#[test]
fn workflow_partial_uses_only_ancestors_and_keeps_the_legacy_publication() {
    let database = Database::new();
    let mut store = database.open();
    let original = manual();
    publish(&mut store, original.clone(), None);
    let run = store
        .submit_partial(
            request("early", Some(1), None, json!({"value":1.0})),
            "left",
            1,
        )
        .unwrap()
        .run_id;
    drain(&mut store, run, 1);
    let view = store.run(run).unwrap();
    let partial = view.partial.unwrap();
    assert_eq!(partial.plan.nodes, ["left", "start"]);
    assert_eq!(partial.plan.target, "left");
    assert_eq!(partial.target_state, "succeeded");
    assert_eq!(view.output["left"]["branch"], "left");
    assert!(view.output["left"]["value"].is_f64());
    assert_eq!(view.output.len(), 1);
    assert_eq!(
        store.runs("early", i64::MAX).unwrap()[0]
            .partial_target
            .as_deref(),
        Some("left")
    );
    assert_eq!(
        serde_json::to_value(store.revision("early", Some(1)).unwrap().workflow).unwrap(),
        original
    );
    let whole = store
        .submit(request("early", Some(1), None, json!({})), 2)
        .unwrap()
        .run_id;
    drain(&mut store, whole, 2);
    assert!(store.run(whole).unwrap().partial.is_none());
    let full_output = store.run(whole).unwrap().output;
    assert!(full_output.contains_key("after") && full_output.contains_key("right"));
}

#[test]
fn workflow_partial_condition_can_complete_with_destination_skipped() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, conditional(), None);
    let skipped = store
        .submit_partial(request("condition", Some(1), None, json!({})), "yes", 1)
        .unwrap()
        .run_id;
    drain(&mut store, skipped, 1);
    let run = store.run(skipped).unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(run.partial.unwrap().target_state, "skipped");
    assert!(run.output.is_empty());
    assert!(!run.steps.iter().any(|step| step.node_id == "no"));
    let selected = store
        .submit_partial(
            request("condition", Some(1), None, json!({"flag":null})),
            "yes",
            3,
        )
        .unwrap()
        .run_id;
    drain(&mut store, selected, 3);
    assert_eq!(store.run(selected).unwrap().output["yes"]["route"], "yes");
}

#[test]
fn workflow_partial_retains_named_join_order_after_wait_restart() {
    let database = Database::new();
    let mut store = database.open();
    let mut doc = conditional();
    doc["schema_version"] = json!(5);
    let nodes = doc["nodes"].as_array_mut().unwrap();
    nodes.push(json!({"id":"wait","kind":"wait","wait_ms":4}));
    nodes.push(json!({"id":"join","kind":"join","inputs":["second","first"]}));
    nodes.push(json!({"id":"after","kind":"set","fields":{"complete":true}}));
    let edges = doc["edges"].as_array_mut().unwrap();
    for edge in edges.iter_mut() {
        edge["to_port"] = json!("main");
    }
    edges.extend([
        json!({"from":"yes","from_port":"main","to":"wait","to_port":"main"}),
        json!({"from":"wait","from_port":"main","to":"join","to_port":"first"}),
        json!({"from":"no","from_port":"main","to":"join","to_port":"second"}),
        json!({"from":"join","from_port":"main","to":"after","to_port":"main"}),
    ]);
    publish(&mut store, doc, None);
    let id = store
        .submit_partial(
            request("condition", Some(1), None, json!({"flag":true})),
            "join",
            1,
        )
        .unwrap()
        .run_id;
    for _ in 0..4 {
        assert!(tick(&mut store, &PureExecutor, "before-restart", || 1).unwrap());
    }
    assert!(
        store
            .run(id)
            .unwrap()
            .steps
            .iter()
            .any(|step| step.state == "sleeping")
    );
    drop(store);
    let mut store = database.open();
    drain(&mut store, id, 5);
    let view = store.run(id).unwrap();
    assert_eq!(
        view.output["join"]["inputs"],
        json!([
            {"port":"second","state":"skipped"},{"port":"first","state":"produced","value":{"flag":true,"route":"yes"}}
        ])
    );
    assert!(!view.steps.iter().any(|step| step.node_id == "after"));
    assert_eq!(
        store
            .events(id, 0, 200)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "step.wait_elapsed")
            .count(),
        1
    );
}

#[test]
fn workflow_partial_pins_replay_and_rejects_changed_idempotency_scope() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, manual(), None);
    let data = json!({"typed":1.0});
    let run = store
        .submit_partial(
            request("early", Some(1), Some("scope"), data.clone()),
            "left",
            1,
        )
        .unwrap()
        .run_id;
    assert!(
        store
            .submit_partial(
                request("early", Some(1), Some("scope"), data.clone()),
                "left",
                1
            )
            .unwrap()
            .reused
    );
    assert!(matches!(
        store.submit(request("early", Some(1), Some("scope"), data.clone()), 1),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.submit_partial(
            request("early", Some(1), Some("scope"), data.clone()),
            "right",
            1
        ),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.submit_partial(request("early", None, None, data.clone()), "left", 1),
        Err(Error::Invalid(_))
    ));
    drain(&mut store, run, 1);
    let mut updated = manual();
    updated["nodes"][1]["fields"]["branch"] = json!("new");
    publish(&mut store, updated, Some(1));
    drop(store);
    let mut store = database.open();
    let copy = store.replay(run, 4).unwrap().run_id;
    drain(&mut store, copy, 4);
    let view = store.run(copy).unwrap();
    assert_eq!(view.revision, 1);
    assert_eq!(view.replay_of, Some(run));
    assert_eq!(
        view.partial.unwrap().plan,
        store.run(run).unwrap().partial.unwrap().plan
    );
    assert_eq!(view.output["left"]["branch"], "left");
}

#[test]
fn workflow_partial_refuses_a_call_ancestor_and_any_effect_binding() {
    let database = Database::new();
    let mut store = database.open();
    let pure_child = json!({"schema_version":5,"id":"child","name":"Child fixture",
                            "nodes":[{"id":"start","kind":"manual"}],"edges":[]});
    let caller = json!({"schema_version":7,"id":"caller","name":"Call fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"local","kind":"set","fields":{"value":42}},
        {"id":"call","kind":"call","workflow_id":"child","revision":1}
    ],"edges":[{"from":"start","from_port":"main","to":"local","to_port":"main"},
               {"from":"local","from_port":"main","to":"call","to_port":"main"}]});
    publish(&mut store, pure_child, None);
    publish(&mut store, caller, None);
    assert!(matches!(
        store.submit_partial(request("caller", Some(1), None, json!({})), "call", 1),
        Err(Error::Invalid(_))
    ));
    let id = store
        .submit_partial(request("caller", Some(1), None, json!({})), "local", 1)
        .unwrap()
        .run_id;
    drain(&mut store, id, 1);
    assert_eq!(store.run(id).unwrap().output["local"]["value"], 42);
    let turn = store
        .agent_turn(
            "alpha",
            "partial",
            TurnRequest {
                request_key: "op".into(),
                input: "Request a scope check".into(),
                recall_key: None,
                tool: None,
                skill: None,
            },
            &DeterministicProvider,
            4,
        )
        .unwrap();
    let policy = Policy {
        socket: "/tmp/unused-partial-fixture.sock".into(),
        replay_safe: true,
        grants: vec![Grant {
            profile: "alpha".into(),
            workflow: "caller".into(),
            revision: 1,
            tool: TOOL.into(),
            compensate: false,
        }],
    };
    let effect = EffectRequest {
        run_id: id,
        turn_id: turn.id,
        request_key: "op".into(),
        reservation: "reserve".into(),
        compensate_of: None,
    };
    assert!(matches!(
        store.request_effect(effect, &policy, 4, "operator"),
        Err(Error::Forbidden)
    ));
}

#[test]
fn workflow_partial_rolls_back_plan_and_grants_one_concurrent_admission() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, manual(), None);
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_partial_plan BEFORE INSERT ON workflow_partial_runs
        BEGIN SELECT RAISE(ABORT,'controlled admission failure'); END;",
    )
    .unwrap();
    let submit = |store: &mut SqliteStore| {
        store.submit_partial(
            request("early", Some(1), Some("shared"), json!({})),
            "left",
            1,
        )
    };
    assert!(submit(&mut store).is_err());
    assert!(store.runs("early", i64::MAX).unwrap().is_empty());
    db.execute_batch("DROP TRIGGER fail_partial_plan").unwrap();
    let mut other = database.open();
    let barrier = Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let job = scope.spawn(|| {
            barrier.wait();
            submit(&mut other).unwrap()
        });
        barrier.wait();
        (submit(&mut store).unwrap(), job.join().unwrap())
    });
    assert_eq!(first.run_id, second.run_id);
    assert_ne!(first.reused, second.reused);
    assert_eq!(store.runs("early", i64::MAX).unwrap().len(), 1);
}

#[test]
fn workflow_partial_migrates_v29_and_preserves_full_history() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, manual(), None);
    let old = store
        .submit(request("early", Some(1), None, json!({})), 1)
        .unwrap()
        .run_id;
    drain(&mut store, old, 1);
    drop(store);
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_partial_schema(&db);
    db.pragma_update(None, "user_version", 29).unwrap();
    let mut store = database.open();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert!(store.run(old).unwrap().partial.is_none());
    assert!(store.run(old).unwrap().output.contains_key("after"));
    let new = store
        .submit_partial(request("early", Some(1), None, json!({})), "start", 4)
        .unwrap()
        .run_id;
    drain(&mut store, new, 4);
    assert_eq!(store.run(new).unwrap().steps.len(), 1);
}
