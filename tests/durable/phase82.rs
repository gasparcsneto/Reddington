//! A run that stops after one node: it and what leads to it run, and every
//! other step hands on what it received without running.
use super::Database;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::{Value, json};

fn edge(from: &str, port: &str, to: &str) -> Value {
    json!({"from": from, "from_port": port, "to": to, "to_port": "main"})
}

fn set(id: &str) -> Value {
    json!({"id": id, "kind": "set", "fields": {id: true}})
}

fn start(store: &mut SqliteStore, stop_after: Option<&str>) -> reddington::model::Result<i64> {
    Ok(store
        .submit(
            StartRun {
                stop_after: stop_after.map(str::to_owned),
                workflow_id: "partial".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"n": 1}).as_object().unwrap().clone(),
            },
            10,
        )?
        .run_id)
}

fn run_out(store: &mut SqliteStore) {
    for now in 11..80 {
        if !tick(store, &PureExecutor, "worker", || now).unwrap() {
            break;
        }
    }
}

#[test]
fn a_run_stops_after_the_node_it_was_asked_for() {
    let path = Database::new();
    let mut store = SqliteStore::open(path.0.join("ledger.sqlite")).unwrap();
    // start → a → b → check → (true) c / (false) d, and start → side.
    store
        .publish(Publication {
            workflow: serde_json::from_value(json!({"schema_version": 26, "id": "partial", "name": "Partial",
                "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    set("a"), set("b"), set("c"), set("d"), set("side"),
                    {"id": "check", "kind": "condition", "predicate": {"op": "exists", "path": ["n"]}}],
                "edges": [edge("start", "main", "a"), edge("a", "main", "b"), edge("b", "main", "check"),
                    edge("check", "true", "c"), edge("check", "false", "d"), edge("start", "main", "side")]}))
            .unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();

    let run = start(&mut store, Some("a")).unwrap();
    run_out(&mut store);
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.state, "succeeded", "{view:?}");
    assert_eq!(view.stop_after.as_deref(), Some("a"));
    let step = |id: &str| view.steps.iter().find(|step| step.node_id == id).unwrap();
    // The node ran; what follows handed on what `a` wrote, unchanged.
    assert!(!step("a").not_run && !step("start").not_run);
    assert_eq!(
        step("a").output.as_ref().unwrap().get("a"),
        Some(&json!(true))
    );
    for id in ["b", "c", "side"] {
        assert!(step(id).not_run, "{id}");
        assert_eq!(step(id).state, "succeeded");
        assert!(
            step(id).output.as_ref().unwrap().get(id).is_none(),
            "{id} ran"
        );
    }
    // A condition still decides: its other branch is skipped, as in any run.
    assert!(!step("check").not_run);
    assert_eq!(step("d").state, "skipped");
    // The run's output is the node's own.
    assert_eq!(view.output.keys().collect::<Vec<_>>(), ["a"]);
    let events = store.events(run, 0, 200).unwrap();
    let kinds = |node: &str| {
        events
            .iter()
            .filter(|event| event.node_id.as_deref() == Some(node))
            .map(|event| event.kind.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds("a").first(), Some(&"run.stop_after"));
    assert!(kinds("b").contains(&"step.not_run") && !kinds("b").contains(&"step.claimed"));
    assert!(!kinds("a").contains(&"step.not_run"));

    // A replay stops where its source stopped.
    let replay = store.replay(run, 90).unwrap().run_id;
    for now in 91..160 {
        if !tick(&mut store, &PureExecutor, "worker", || now).unwrap() {
            break;
        }
    }
    let replayed = ExecutionQueue::run(&store, replay).unwrap();
    assert_eq!(replayed.stop_after.as_deref(), Some("a"));
    assert!(
        replayed
            .steps
            .iter()
            .any(|step| step.node_id == "b" && step.not_run)
    );

    // Without it, every node runs and the view says nothing about stopping.
    let whole = start(&mut store, None).unwrap();
    for now in 161..240 {
        if !tick(&mut store, &PureExecutor, "worker", || now).unwrap() {
            break;
        }
    }
    let view = ExecutionQueue::run(&store, whole).unwrap();
    assert_eq!(view.state, "succeeded");
    assert!(view.stop_after.is_none() && view.steps.iter().all(|step| !step.not_run));
    assert!(!serde_json::to_string(&view).unwrap().contains("not_run"));

    let refused = start(&mut store, Some("absent")).unwrap_err().to_string();
    assert!(refused.contains("not a node of this workflow"), "{refused}");
}
