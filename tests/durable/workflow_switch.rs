use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_switch_schema};
use reddington::model::{Error, LEASE_MS, Payload, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use rusqlite::Connection;
use serde_json::{Value, json};

fn document() -> Value {
    json!({"schema_version":9,"id":"routing","name":"Named routes","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"gate","kind":"switch","routes":[
            {"port":"critical","predicate":{"op":"gt","path":["score"],"value":90}},
            {"port":"review","predicate":{"op":"gt","path":["score"],"value":60}}
        ],"fallback_port":"routine"},
        {"id":"urgent","kind":"set","fields":{"lane":"urgent"}},
        {"id":"staff","kind":"set","fields":{"lane":"staff"}},
        {"id":"audit","kind":"set","fields":{"lane":"audit"}},
        {"id":"join","kind":"join","inputs":["staff","express"]}
    ],"edges":[
        {"from":"start","from_port":"main","to":"gate","to_port":"main"},
        {"from":"gate","from_route":"critical","to":"urgent","to_port":"main"},
        {"from":"gate","from_route":"review","to":"staff","to_port":"main"},
        {"from":"gate","from_route":"critical","to":"audit","to_port":"main"},
        {"from":"urgent","from_port":"main","to":"join","to_port":"express"},
        {"from":"staff","from_port":"main","to":"join","to_port":"staff"}
    ]})
}

fn publication(document: Value, expected_revision: Option<i64>) -> Publication {
    Publication {
        workflow: serde_json::from_value(document).unwrap(),
        expected_revision,
    }
}

fn submit(
    store: &mut SqliteStore,
    workflow: &str,
    data: Value,
    target: Option<&str>,
    now: i64,
) -> i64 {
    let request = StartRun {
        workflow_id: workflow.into(),
        revision: Some(1),
        idempotency_key: None,
        input: data.as_object().unwrap().clone(),
    };
    match target {
        Some(target) => store.submit_partial(request, target, now),
        None => store.submit(request, now),
    }
    .unwrap()
    .run_id
}

fn drive(store: &mut SqliteStore, run: i64, start: i64) {
    for now in start..start + 50 {
        if store.run(run).unwrap().state == "succeeded" {
            return;
        }
        tick(store, &PureExecutor, "worker", || now).unwrap();
    }
    panic!("switch fixture did not settle");
}

fn outcome(store: &SqliteStore, run: i64) -> String {
    store
        .run(run)
        .unwrap()
        .steps
        .into_iter()
        .find(|step| step.node_id == "gate")
        .unwrap()
        .chosen_route
        .unwrap()
}

#[test]
fn switch_validates_version_routes_and_unambiguous_connections() {
    let database = Database::new();
    let mut store = database.open();
    for error in [
        "older",
        "future",
        "both",
        "missing",
        "unknown",
        "reserved",
        "duplicate",
        "no_rules",
        "too_many",
        "foreign_route",
        "extra_config",
        "invalid_predicate",
    ] {
        let mut spec = document();
        match error {
            "older" => spec["schema_version"] = json!(8),
            "future" => spec["schema_version"] = json!(10),
            "both" => spec["edges"][1]["from_port"] = json!("main"),
            "missing" => {
                spec["edges"][1]
                    .as_object_mut()
                    .unwrap()
                    .remove("from_route");
            }
            "unknown" => spec["edges"][1]["from_route"] = json!("mail"),
            "reserved" => spec["nodes"][1]["fallback_port"] = json!("false"),
            "duplicate" => spec["nodes"][1]["fallback_port"] = json!("critical"),
            "no_rules" => spec["nodes"][1]["routes"] = json!([]),
            "too_many" => {
                let rule = spec["nodes"][1]["routes"][0].clone();
                spec["nodes"][1]["routes"] = Value::Array(vec![rule; 9]);
            }
            "foreign_route" => spec["edges"][1]["from"] = json!("start"),
            "extra_config" => spec["nodes"][0]["fallback_port"] = json!("other"),
            "invalid_predicate" => spec["nodes"][1]["routes"][0]["predicate"]["path"] = json!([]),
            _ => unreachable!(),
        }
        assert!(
            matches!(
                store.publish(publication(spec, None)),
                Err(Error::Invalid(_))
            ),
            "{error}"
        );
    }
    store.publish(publication(document(), None)).unwrap();
}

#[test]
fn switch_keeps_types_fans_out_and_produces_a_fallback_leaf() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication(document(), None)).unwrap();
    let run = submit(
        &mut store,
        "routing",
        json!({"score":95,"decimal":1.0}),
        None,
        1,
    );
    drive(&mut store, run, 1);
    assert_eq!(outcome(&store, run), "critical");
    let result = store.run(run).unwrap();
    assert_eq!(result.output["audit"]["lane"], "audit");
    assert_eq!(
        result.output["join"]["inputs"][0],
        json!({"port":"staff","state":"skipped"})
    );
    assert_eq!(
        result.output["join"]["inputs"][1]["value"]["lane"],
        "urgent"
    );
    assert!(result.output["audit"]["decimal"].is_f64());

    let events = store.events(run, 0, 200).unwrap();
    let named = events
        .iter()
        .find(|event| event.kind == "step.route_selected")
        .unwrap();
    assert_eq!(named.route.as_deref(), Some("critical"));
    assert!(named.branch.is_none());
    assert_eq!(
        events.iter().filter(|event| event.route.is_some()).count(),
        1
    );
    for (value, expected) in [
        (json!(65), "review"),
        (json!(95.0), "routine"),
        (Value::Null, "routine"),
        (json!(false), "routine"),
    ] {
        let run = submit(&mut store, "routing", json!({"score":value}), None, 20);
        drive(&mut store, run, 20);
        assert_eq!(outcome(&store, run), expected);
        let result = store.run(run).unwrap();
        if expected == "review" {
            assert_eq!(result.output["join"]["inputs"][1]["state"], "skipped");
        } else {
            assert_eq!(result.output.len(), 1);
            assert_eq!(result.output["gate"]["score"], value);
        }
    }
}

#[test]
fn switch_partial_plan_survives_restart_and_replay_pins_rule_priority() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = document();
    store.publish(publication(spec.clone(), None)).unwrap();
    let original = submit(&mut store, "routing", json!({"score":95}), Some("staff"), 1);
    drive(&mut store, original, 1);
    let previous = store.run(original).unwrap();
    assert!(previous.output.is_empty());
    let scope = previous.partial.unwrap();
    assert_eq!(scope.target_state, "skipped");
    assert_eq!(scope.plan.nodes, ["gate", "staff", "start"]);
    assert_eq!(scope.plan.edges[0].from_route, None);
    assert_eq!(scope.plan.edges[1].from_route.as_deref(), Some("review"));
    assert_eq!(scope.plan.edges[1].from_port, None);
    spec["nodes"][1]["routes"].as_array_mut().unwrap().reverse();
    store.publish(publication(spec, Some(1))).unwrap();
    drop(store);

    let mut store = database.open();
    let repeated = store.replay(original, 10).unwrap().run_id;
    drive(&mut store, repeated, 10);
    assert_eq!(outcome(&store, repeated), "critical");
    let replayed = store.run(repeated).unwrap();
    assert_eq!(replayed.revision, 1);
    assert_eq!(replayed.replay_of, Some(original));
    assert!(replayed.output.is_empty());
    assert_eq!(replayed.partial.unwrap().plan, scope.plan);
    let whole = store
        .submit(
            StartRun {
                workflow_id: "routing".into(),
                revision: Some(2),
                idempotency_key: None,
                input: json!({"score":95}).as_object().unwrap().clone(),
            },
            20,
        )
        .unwrap()
        .run_id;
    drive(&mut store, whole, 20);
    assert_eq!(outcome(&store, whole), "review");
}

#[test]
fn switch_rolls_back_output_and_dispatch_before_fenced_recovery() {
    let database = Database::new();
    let mut store = database.open();
    store.publish(publication(document(), None)).unwrap();
    let run = submit(&mut store, "routing", json!({"score":95}), None, 1);
    assert!(tick(&mut store, &PureExecutor, "old", || 1).unwrap());
    let stale = store.claim("old", 1).unwrap().unwrap();
    let connection = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_route BEFORE INSERT ON events WHEN NEW.kind='step.route_selected'
         BEGIN SELECT raise(ABORT,'controlled route event failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        store.finish(&stale, &Payload::new(), 2),
        Err(Error::Storage(_))
    ));
    let check = store.run(run).unwrap();
    let gate = check
        .steps
        .iter()
        .find(|step| step.node_id == "gate")
        .unwrap();
    assert_eq!(gate.state, "leased");
    assert!(gate.chosen_route.is_none() && gate.output.is_none());
    let pending: u32 = connection.query_row(
        "SELECT count(*) FROM workflow_inputs WHERE run_id=?1 AND source_id='gate' AND state='pending'",
        [run], |row| row.get(0),
    ).unwrap();
    assert_eq!(pending, 3);
    connection.execute_batch("DROP TRIGGER fail_route").unwrap();
    drop(store);

    let mut store = database.open();
    let now = 1 + LEASE_MS;
    let restarted = store.claim("new", now).unwrap().unwrap();
    assert_eq!(restarted.epoch, stale.epoch + 1);
    assert_eq!(
        store.finish(&stale, &Payload::new(), now),
        Err(Error::StaleLease)
    );
    store.finish(&restarted, &Payload::new(), now).unwrap();
    drive(&mut store, run, now);
    assert_eq!(outcome(&store, run), "critical");
    assert_eq!(store.run(run).unwrap().output["audit"]["score"], 95);
    assert_eq!(
        store
            .events(run, 0, 200)
            .unwrap()
            .iter()
            .filter(|event| event.route.is_some())
            .count(),
        1
    );
}

#[test]
fn switch_migrates_v30_and_preserves_binary_partial_runs() {
    let database = Database::new();
    let mut store = database.open();
    let prior = json!({"schema_version":5,"id":"legacy","name":"Binary","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"condition","kind":"condition","predicate":{"op":"exists","path":["ok"]}},
        {"id":"legacy-output","kind":"set","fields":{"legacy":true}}
    ],"edges":[
        {"from":"start","from_port":"main","to":"condition","to_port":"main"},
        {"from":"condition","from_port":"true","to":"legacy-output","to_port":"main"}
    ]});
    store.publish(publication(prior, None)).unwrap();
    let legacy = submit(
        &mut store,
        "legacy",
        json!({"ok":true}),
        Some("legacy-output"),
        1,
    );
    drive(&mut store, legacy, 1);
    let prior_view = serde_json::to_value(store.run(legacy).unwrap()).unwrap();
    let prior_events = serde_json::to_value(store.events(legacy, 0, 200).unwrap()).unwrap();
    drop(store);
    let connection = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_switch_schema(&connection);
    connection.pragma_update(None, "user_version", 30).unwrap();

    let mut store = database.open();
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!(
        serde_json::to_value(store.run(legacy).unwrap()).unwrap(),
        prior_view
    );
    assert_eq!(
        serde_json::to_value(store.events(legacy, 0, 200).unwrap()).unwrap(),
        prior_events
    );
    store.publish(publication(document(), None)).unwrap();
    let run = submit(&mut store, "routing", json!({"score":70}), None, 10);
    drive(&mut store, run, 10);
    assert_eq!(outcome(&store, run), "review");
}

#[test]
fn switch_composes_with_v9_wait_batch_transform_and_retention() {
    let database = Database::new();
    let mut store = database.open();
    let spec = json!({"schema_version":9,"id":"pipeline","name":"Composed routes","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"binary","kind":"condition","predicate":{"op":"exists","path":["items"]}},
        {"id":"gate","kind":"switch","routes":[{"port":"work","predicate":{"op":"exists","path":["items"]}}],
         "fallback_port":"idle"},
        {"id":"pause","kind":"wait","wait_ms":5},
        {"id":"batch","kind":"batch","item_path":["items"],"batch_size":1},
        {"id":"compute","kind":"transform","assignments":{"complete":{"op":"literal","value":true}}}
    ],"edges":[
        {"from":"start","from_port":"main","to":"binary","to_port":"main"},
        {"from":"binary","from_port":"true","to":"gate","to_port":"main"},
        {"from":"gate","from_route":"work","to":"pause","to_port":"main"},
        {"from":"pause","from_port":"main","to":"batch","to_port":"main"},
        {"from":"batch","from_port":"main","to":"compute","to_port":"main"}
    ]});
    store.publish(publication(spec, None)).unwrap();
    let run = submit(&mut store, "pipeline", json!({"items":[1,2]}), None, 1);
    drive(&mut store, run, 1);
    assert_eq!(outcome(&store, run), "work");
    assert_eq!(store.run(run).unwrap().output["compute"]["complete"], true);
    let events = store.events(run, 0, 200).unwrap();
    for expected in [
        "step.branch_selected",
        "step.route_selected",
        "step.wait_armed",
        "step.wait_elapsed",
        "step.batch_checkpoint",
    ] {
        assert!(
            events.iter().any(|event| event.kind == expected),
            "{expected}"
        );
    }
    let operator = SkillAccess::Operator("operator");
    store
        .configure_run_retention(operator, "pipeline", 0, Some(5))
        .unwrap();
    let review = store
        .preview_run_retention(operator, "pipeline", None, 100)
        .unwrap();
    assert_eq!(review.plan.candidates[0].run_id, run);
    assert_eq!(review.protected, 0);
}
