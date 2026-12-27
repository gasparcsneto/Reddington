//! Deactivated nodes: a run skips them and hands on what they received.
use super::Database;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::{Value, json};

fn edge(from: &str, to: &str) -> Value {
    json!({"from": from, "from_port": "main", "to": to, "to_port": "main"})
}

fn set(id: &str, off: bool) -> Value {
    let mut node = json!({"id": id, "kind": "set", "fields": {id: true}});
    if off {
        node["disabled"] = json!(true);
    }
    node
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

fn start(store: &mut SqliteStore, workflow_id: &str, input: Value) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: workflow_id.into(),
                revision: None,
                idempotency_key: None,
                input: input.as_object().unwrap().clone(),
            },
            10,
        )
        .unwrap()
        .run_id
}

fn run_out(store: &mut SqliteStore) {
    for now in 11..80 {
        if !tick(store, &PureExecutor, "worker", || now).unwrap() {
            break;
        }
    }
}

#[test]
fn a_deactivated_node_hands_on_what_it_received() {
    let path = Database::new();
    let mut store = SqliteStore::open(path.0.join("ledger.sqlite")).unwrap();
    // start → a → (off) b → (off) c → d, with c pinned and b in plan mode:
    // being deactivated comes before being pinned or planned.
    let mut b = set("b", true);
    b["permission_mode"] = json!("plan");
    let mut c = set("c", true);
    c["pin_enabled"] = json!(true);
    c["pinned_output"] = json!({"mock": 1});
    publish(
        &mut store,
        json!({"schema_version": 31, "id": "skips", "name": "Skips",
            "nodes": [{"id": "start", "kind": "manual"}, set("a", false), b, c, set("d", false)],
            "edges": [edge("start", "a"), edge("a", "b"), edge("b", "c"), edge("c", "d")]}),
    );
    let run = start(&mut store, "skips", json!({"n": 1}));
    run_out(&mut store);
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "succeeded", "{view:?}");
    let output = |id: &str| {
        view.steps
            .iter()
            .find(|step| step.node_id == id)
            .and_then(|step| step.output.clone())
            .map(Value::Object)
            .unwrap()
    };
    assert_eq!(output("a"), json!({"n": 1, "a": true}));
    assert_eq!(output("b"), output("a"));
    assert_eq!(output("c"), output("a"));
    assert_eq!(output("d"), json!({"n": 1, "a": true, "d": true}));
    let kinds: Vec<(String, String)> = store
        .events(run, 0, 100)
        .unwrap()
        .into_iter()
        .filter_map(|event| Some((event.node_id?, event.kind)))
        .collect();
    for node in ["b", "c"] {
        assert!(
            kinds.contains(&(node.to_owned(), "step.deactivated".to_owned())),
            "{kinds:?}"
        );
        for other in ["step.claimed", "step.planned", "step.pinned"] {
            assert!(
                !kinds.contains(&(node.to_owned(), other.to_owned())),
                "{node} {other}"
            );
        }
    }
}

#[test]
fn a_deactivated_last_node_and_first_node_leave_the_run_whole() {
    let path = Database::new();
    let mut store = SqliteStore::open(path.0.join("ledger.sqlite")).unwrap();
    publish(
        &mut store,
        json!({"schema_version": 31, "id": "ends", "name": "Ends",
            "nodes": [{"id": "start", "kind": "manual"}, set("first", true), set("last", true)],
            "edges": [edge("start", "first"), edge("first", "last")]}),
    );
    let run = start(&mut store, "ends", json!({"kept": "as sent"}));
    run_out(&mut store);
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "succeeded", "{view:?}");
    for step in &view.steps {
        assert_eq!(step.state, "succeeded", "{}", step.node_id);
        assert_eq!(
            step.output.clone().map(Value::Object),
            Some(json!({"kept": "as sent"})),
            "{}",
            step.node_id
        );
    }
}

#[test]
fn what_cannot_be_skipped_is_refused_when_the_workflow_is_saved() {
    let path = Database::new();
    let mut store = SqliteStore::open(path.0.join("ledger.sqlite")).unwrap();
    let refused = |store: &mut SqliteStore, workflow: Value| {
        store
            .publish(Publication {
                workflow: serde_json::from_value(workflow).unwrap(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap_err()
            .to_string()
    };
    let older = refused(
        &mut store,
        json!({"schema_version": 30, "id": "older", "name": "Older",
            "nodes": [{"id": "start", "kind": "manual"}, set("a", true)],
            "edges": [edge("start", "a")]}),
    );
    assert!(older.contains("schema_version 31"), "{older}");
    let root = refused(
        &mut store,
        json!({"schema_version": 31, "id": "root", "name": "Root",
            "nodes": [{"id": "start", "kind": "manual", "disabled": true}, set("a", false)],
            "edges": [edge("start", "a")]}),
    );
    assert!(root.contains("cannot be deactivated"), "{root}");
    let choice = refused(
        &mut store,
        json!({"schema_version": 31, "id": "choice", "name": "Choice",
            "nodes": [{"id": "start", "kind": "manual"},
                {"id": "check", "kind": "condition", "disabled": true,
                 "predicate": {"op": "exists", "path": ["n"]}},
                set("yes", false), set("no", false)],
            "edges": [edge("start", "check"),
                {"from": "check", "from_port": "true", "to": "yes", "to_port": "main"},
                {"from": "check", "from_port": "false", "to": "no", "to_port": "main"}]}),
    );
    assert!(choice.contains("cannot be deactivated"), "{choice}");
}
