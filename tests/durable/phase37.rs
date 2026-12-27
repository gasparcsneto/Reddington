use super::Database;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::worker::PureExecutor;
use serde_json::json;

fn publish(store: &mut reddington::sqlite::SqliteStore, workflow: serde_json::Value) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn flows(store: &mut reddington::sqlite::SqliteStore) {
    publish(
        store,
        json!({
            "schema_version": 1, "id": "leaf-flow", "name": "Leaf",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "stamp", "kind": "set", "fields": {"stamp": "leaf"}}
            ],
            "edges": [{"from": "start", "to": "stamp"}]
        }),
    );
    publish(
        store,
        json!({
            "schema_version": 11, "id": "outer-flow", "name": "Outer", "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "leaf-flow", "max_depth": 2}},
                {"id": "after", "kind": "set", "fields": {"after": "yes"}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "call", "to_port": "main"},
                {"from": "call", "from_port": "main", "to": "after", "to_port": "main"}
            ]
        }),
    );
}

fn start(store: &mut reddington::sqlite::SqliteStore, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "outer-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({"task": "go"})).unwrap(),
                idempotency_key: None,
            },
            now,
        )
        .unwrap()
        .run_id
}

/// Settles claims until the queue is idle or the parent parks on its child.
fn step_until_parked(store: &mut reddington::sqlite::SqliteStore, now: i64) -> Option<i64> {
    for step in 0..16 {
        let claim = store.claim("phase37", now + step).unwrap()?;
        if claim.node.kind == reddington::model::NodeKind::Subworkflow {
            store.execute_subworkflow_claim(&claim, now + step).unwrap();
            let view = store.run(claim.run_id).unwrap();
            let parked = view.steps.iter().find(|item| item.node_id == claim.node.id);
            assert_eq!(parked.unwrap().state, "sleeping");
            return Some(claim.run_id + 1);
        }
        let output = PureExecutor
            .execute(&claim.node, claim.input.clone())
            .unwrap();
        store.finish(&claim, &output, now + step).unwrap();
    }
    None
}

fn drain(store: &mut reddington::sqlite::SqliteStore, now: i64) {
    for step in 0..32 {
        let Some(claim) = store.claim("phase37", now + step).unwrap() else {
            break;
        };
        let output = PureExecutor
            .execute(&claim.node, claim.input.clone())
            .unwrap();
        store.finish(&claim, &output, now + step).unwrap();
    }
}

#[test]
fn subworkflow_step_runs_a_real_child_run_and_resumes_with_its_output() {
    let database = Database::new();
    let mut store = database.open();
    flows(&mut store);
    let parent = start(&mut store, 1);
    let child = step_until_parked(&mut store, 2).unwrap();
    let child_view = store.run(child).unwrap();
    assert_eq!(child_view.workflow_id, "leaf-flow");
    assert_eq!(child_view.input["task"], json!("go"));
    assert_eq!(store.run(parent).unwrap().state, "running");

    drain(&mut store, 10);
    assert_eq!(store.run(child).unwrap().state, "succeeded");
    let view = store.run(parent).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["after"]["stamp"], json!("leaf"));
    assert_eq!(view.output["after"]["subworkflow_run_id"], json!(child));
    let trace = &view.subworkflow_traces[0];
    assert_eq!(
        (trace.status.as_str(), trace.child_run_id),
        ("succeeded", Some(child))
    );
    assert!(trace.steps.iter().any(|step| step.id == "stamp"));
}

#[test]
fn a_cancelled_child_fails_the_parent_step_and_parent_cancel_cascades() {
    let database = Database::new();
    let mut store = database.open();
    flows(&mut store);
    let parent = start(&mut store, 1);
    let child = step_until_parked(&mut store, 2).unwrap();
    store.cancel(child, 5).unwrap();
    drain(&mut store, 6);
    let view = store.run(parent).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert_eq!(view.subworkflow_traces[0].status, "failed");
    assert!(
        view.steps
            .iter()
            .any(|step| step.node_id == "call" && step.state == "dead_letter")
    );

    let parent = start(&mut store, 20);
    let child = step_until_parked(&mut store, 21).unwrap();
    store.cancel(parent, 25).unwrap();
    assert_eq!(store.run(child).unwrap().state, "cancelled");
    drain(&mut store, 26);
    assert_eq!(store.run(parent).unwrap().state, "cancelled");
}
