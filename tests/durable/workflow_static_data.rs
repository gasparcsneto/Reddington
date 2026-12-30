use super::{
    Database, ExecutionEvents, ExecutionQueue, Publication, SqliteStore, WorkflowStore, json,
};
use reddington::model::{Claim, Payload};

fn publish(store: &mut SqliteStore, with_tail: bool) {
    let mut document = json!({
        "id":"static-data", "name":"Static data", "schema_version":19,
        "permission_mode":"full_access",
        "nodes":[{"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},{"id":"code","kind":"code","code":{
            "static_data":true,
            "script":"state = static_data['workflow']\nstate['count'] = state.get('count', 0) + 1\nresult = state['count']"
        }}],
        "edges":[{"from":"start","from_port":"main","to":"code","to_port":"main"}]
    });
    if with_tail {
        let mut tail = document["nodes"][1].clone();
        tail["id"] = json!("tail");
        document["nodes"].as_array_mut().unwrap().push(tail);
        document["edges"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from":"code","from_port":"main","to":"tail","to_port":"main"}));
    }
    let workflow = serde_json::from_value(document).unwrap();
    store
        .publish(Publication {
            workflow,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn queue(store: &mut SqliteStore, now: i64) -> i64 {
    store
        .submit_trigger_run("static-data", Payload::new(), "webhook", true, now)
        .unwrap()
}

fn take_code(store: &mut SqliteStore, worker: &str, run: i64, now: i64) -> Claim {
    let root = store.claim(worker, now).unwrap().unwrap();
    assert_eq!((root.run_id, root.node.id.as_str()), (run, "start"));
    store.finish(&root, &Payload::new(), now).unwrap();
    let code = store.claim(worker, now).unwrap().unwrap();
    assert_eq!((code.run_id, code.node.id.as_str()), (run, "code"));
    code
}

#[test]
fn only_the_first_of_two_concurrent_static_updates_publishes() {
    let database = Database::new();
    let mut one = database.open();
    let mut two = database.open();
    publish(&mut one, false);
    let first_run = queue(&mut one, 1);
    let first = take_code(&mut one, "one", first_run, 2);
    let second_run = queue(&mut two, 3);
    let second = take_code(&mut two, "two", second_run, 4);
    let first_output = one
        .prepare_code_claim(&first)
        .unwrap()
        .run(&first.input)
        .unwrap();
    let second_output = two
        .prepare_code_claim(&second)
        .unwrap()
        .run(&second.input)
        .unwrap();

    one.settle_code_claim(&first, Some(Ok(first_output)), 5)
        .unwrap();
    two.settle_code_claim(&second, Some(Ok(second_output)), 6)
        .unwrap();
    let first_view = one.run(first_run).unwrap();
    let second_view = two.run(second_run).unwrap();
    assert_eq!(first_view.state, "succeeded");
    assert_eq!(first_view.output["code"]["result"], 1);
    assert_eq!(second_view.state, "dead_letter");
    assert!(
        two.events(second_run, 0, 100)
            .unwrap()
            .iter()
            .all(|event| event.kind != "run.succeeded")
    );
    assert!(
        second_view
            .steps
            .iter()
            .find(|step| step.node_id == "code")
            .unwrap()
            .failure
            .as_deref()
            .unwrap()
            .contains("static data changed")
    );

    let third_run = queue(&mut one, 7);
    let third = take_code(&mut one, "one", third_run, 8);
    one.execute_code_claim(&third, 9).unwrap();
    assert_eq!(one.run(third_run).unwrap().output["code"]["result"], 2);
}

#[test]
fn cancelling_after_preparation_rejects_settlement_and_the_static_write() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, false);
    let cancelled = queue(&mut store, 1);
    let claim = take_code(&mut store, "worker", cancelled, 2);
    let output = store
        .prepare_code_claim(&claim)
        .unwrap()
        .run(&claim.input)
        .unwrap();
    store.cancel(cancelled, 3).unwrap();
    assert!(
        store
            .settle_code_claim(&claim, Some(Ok(output)), 4)
            .is_err()
    );
    let next = queue(&mut store, 5);
    let claim = take_code(&mut store, "worker", next, 6);
    store.execute_code_claim(&claim, 7).unwrap();
    assert_eq!(store.run(next).unwrap().output["code"]["result"], 1);
}

#[test]
fn a_reopened_database_continues_the_same_runs_pending_state() {
    let database = Database::new();
    let run = {
        let mut store = database.open();
        publish(&mut store, true);
        let run = queue(&mut store, 1);
        let claim = take_code(&mut store, "before-restart", run, 2);
        store.execute_code_claim(&claim, 3).unwrap();
        assert_eq!(store.run(run).unwrap().state, "running");
        run
    };
    let mut store = database.open();
    let claim = store.claim("after-restart", 4).unwrap().unwrap();
    assert_eq!((claim.run_id, claim.node.id.as_str()), (run, "tail"));
    store.execute_code_claim(&claim, 5).unwrap();
    let result = store.run(run).unwrap();
    assert_eq!(result.state, "succeeded");
    assert_eq!(result.output["tail"]["result"], 2);
}

#[test]
fn moving_a_workflow_fences_pending_writes_and_separates_the_workspace_state() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_studio_workspace(
            serde_json::from_value(json!({"id":"another","name":"Another"})).unwrap(),
            0,
        )
        .unwrap();
    publish(&mut store, false);
    let run = queue(&mut store, 1);
    let claim = take_code(&mut store, "worker", run, 2);
    store.execute_code_claim(&claim, 3).unwrap();

    let moved_run = queue(&mut store, 4);
    let moving = take_code(&mut store, "worker", moved_run, 5);
    let output = store
        .prepare_code_claim(&moving)
        .unwrap()
        .run(&moving.input)
        .unwrap();
    store
        .assign_workflow_workspace("static-data", "another")
        .unwrap();
    store
        .settle_code_claim(&moving, Some(Ok(output)), 6)
        .unwrap();
    assert_eq!(store.run(moved_run).unwrap().state, "dead_letter");

    let other = queue(&mut store, 7);
    let claim = take_code(&mut store, "worker", other, 8);
    store.execute_code_claim(&claim, 9).unwrap();
    assert_eq!(store.run(other).unwrap().output["code"]["result"], 1);

    store
        .assign_workflow_workspace("static-data", "default")
        .unwrap();
    let returned = queue(&mut store, 10);
    let claim = take_code(&mut store, "worker", returned, 11);
    store.execute_code_claim(&claim, 12).unwrap();
    assert_eq!(store.run(returned).unwrap().output["code"]["result"], 2);
}
