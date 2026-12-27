use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_batch_schema};
use reddington::model::{Error, LEASE_MS, MAX_OPEN_RUNS, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use rusqlite::Connection;
use serde_json::{Value, json};

fn spec(size: usize) -> Value {
    json!({"schema_version":6,"id":"batched","name":"Finite batches","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"batch","kind":"batch","item_path":["items"],"batch_size":size},
        {"id":"end","kind":"set","fields":{"done":true}}
    ],"edges":[
        {"from":"start","from_port":"main","to":"batch","to_port":"main"},
        {"from":"batch","from_port":"main","to":"end","to_port":"main"}
    ]})
}

fn publication(document: Value, expected_revision: Option<i64>) -> Publication {
    Publication {
        workflow: serde_json::from_value(document).unwrap(),
        expected_revision,
        version_note: None,
    }
}

fn publish(store: &mut SqliteStore, document: Value, expected_revision: Option<i64>) {
    store
        .publish(publication(document, expected_revision))
        .unwrap();
}

fn request(input: Value) -> StartRun {
    StartRun {
        stop_after: None,
        workflow_id: "batched".into(),
        revision: None,
        idempotency_key: None,
        input: input.as_object().unwrap().clone(),
    }
}

fn queue(store: &mut SqliteStore, input: Value, now: i64) -> i64 {
    store.submit(request(input), now).unwrap().run_id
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
    panic!("batch fixture failed to settle")
}

fn step(store: &SqliteStore, run: i64, node: &str) -> Value {
    let run = store.run(run).unwrap();
    serde_json::to_value(
        run.steps
            .into_iter()
            .find(|step| step.node_id == node)
            .unwrap(),
    )
    .unwrap()
}

fn ranges(store: &SqliteStore, run: i64) -> Vec<(u32, u32)> {
    store
        .events(run, 0, 200)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "step.batch_checkpoint")
        .map(|event| (event.batch_first.unwrap(), event.batch_next.unwrap()))
        .collect()
}

#[test]
fn workflow_batch_validates_ir_config_and_pinned_paths() {
    let database = Database::new();
    let mut store = database.open();
    for size in [0, 65] {
        assert!(matches!(
            store.publish(publication(spec(size), None)),
            Err(Error::Invalid(_))
        ));
    }
    for invalid in [json!([]), json!(vec!["p"; 17]), json!(["é".repeat(33)])] {
        let mut document = spec(5);
        document["nodes"][1]["item_path"] = invalid;
        assert!(matches!(
            store.publish(publication(document, None)),
            Err(Error::Invalid(_))
        ));
    }
    let mut document = spec(5);
    document["schema_version"] = json!(5);
    assert!(matches!(
        store.publish(publication(document, None)),
        Err(Error::Invalid(_))
    ));
    let mut document = spec(5);
    document["nodes"][0]["batch_size"] = json!(1);
    assert!(matches!(
        store.publish(publication(document, None)),
        Err(Error::Invalid(_))
    ));
    publish(&mut store, spec(64), None);
}

#[test]
fn workflow_batch_checkpoints_five_five_one_and_replays_the_pinned_revision() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, spec(5), None);
    let items: Vec<_> = (0..11).collect();
    let run = queue(&mut store, json!({"items":items}), 1);
    assert!(tick_at(&mut store, 1));
    for cursor in [5, 10, 11] {
        assert!(tick_at(&mut store, 1));
        let batch = step(&store, run, "batch");
        assert_eq!(batch["batch"]["cursor"], cursor);
        if cursor < 11 {
            assert_eq!(batch["state"], "ready");
            assert_eq!(batch["attempt"], 0);
            assert_eq!(step(&store, run, "end")["state"], "waiting");
        }
    }
    drain(&mut store, 1);
    assert_eq!(ranges(&store, run), [(0, 5), (5, 10), (10, 11)]);
    let expected =
        json!({"batches":[items[..5],items[5..10],items[10..]],"item_count":11,"done":true});
    assert_eq!(json!(store.run(run).unwrap().output["end"]), expected);

    publish(&mut store, spec(2), Some(1));
    let replay = store.replay(run, 2).unwrap().run_id;
    drain(&mut store, 2);
    let view = store.run(replay).unwrap();
    assert_eq!((view.revision, view.replay_of), (1, Some(run)));
    assert_eq!(ranges(&store, replay), ranges(&store, run));
    assert_eq!(json!(view.output["end"]), expected);
}

#[test]
fn workflow_batch_reopens_and_fences_the_expired_worker_after_rollback() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, spec(3), None);
    let run = queue(&mut store, json!({"items": [1,2,3,4,5,6,7]}), 1);
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    let expired = store.claim("old-worker", 1).unwrap().unwrap();
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control.execute_batch("CREATE TRIGGER break_batch BEFORE INSERT ON events WHEN NEW.kind='step.batch_checkpoint' AND NEW.batch_first=3
                           BEGIN SELECT RAISE(ABORT,'cursor fault'); END;").unwrap();
    assert!(store.finish(&expired, &expired.input, 1).is_err());
    assert_eq!(step(&store, run, "batch")["batch"]["cursor"], 3);
    assert_eq!(ranges(&store, run), [(0, 3)]);
    assert_eq!(
        control
            .query_row(
                "SELECT count(*) FROM workflow_batch_slices WHERE run_id=?1",
                [run],
                |row| row.get::<_, usize>(0)
            )
            .unwrap(),
        1
    );
    control.execute_batch("DROP TRIGGER break_batch;").unwrap();
    drop(store);
    let mut store = database.open();
    assert!(store.claim("new-worker", LEASE_MS).unwrap().is_none());
    let now = 1 + LEASE_MS;
    let live = store.claim("new-worker", now).unwrap().unwrap();
    assert!(matches!(
        store.finish(&expired, &expired.input, now),
        Err(Error::StaleLease)
    ));
    store.finish(&live, &live.input, now).unwrap();
    drain(&mut store, now);
    assert_eq!(ranges(&store, run), [(0, 3), (3, 6), (6, 7)]);
    assert_eq!(store.run(run).unwrap().state, "succeeded");
}

#[test]
fn workflow_batch_retry_budget_applies_to_each_range_and_cancellation_fences() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, spec(2), None);
    let run = queue(&mut store, json!({"items":[1,2,3,4,5]}), 1);
    assert!(tick_at(&mut store, 1));
    let claim = store.claim("faulty", 1).unwrap().unwrap();
    store.fail(&claim, Failure::Transient, 1).unwrap();
    assert!(
        !step(&store, run, "batch")
            .as_object()
            .unwrap()
            .contains_key("batch")
    );
    assert!(!tick_at(&mut store, 100));
    assert!(tick_at(&mut store, 101));
    assert_eq!(step(&store, run, "batch")["attempt"], 0);
    for now in [101, 201, 401] {
        let claim = store.claim("faulty", now).unwrap().unwrap();
        store.fail(&claim, Failure::Transient, now).unwrap();
    }
    assert_eq!(store.run(run).unwrap().state, "dead_letter");
    assert_eq!(step(&store, run, "batch")["batch"]["state"], "dead_letter");
    assert_eq!(ranges(&store, run), [(0, 2)]);
    let cancelled = queue(&mut store, json!({"items":[1,2,3]}), 450);
    assert!(tick_at(&mut store, 450));
    assert!(tick_at(&mut store, 450));
    let lease = store.claim("cancelled-worker", 450).unwrap().unwrap();
    store.cancel(cancelled, 451).unwrap();
    assert!(matches!(
        store.finish(&lease, &lease.input, 451),
        Err(Error::StaleLease)
    ));
    assert_eq!(
        step(&store, cancelled, "batch")["batch"]["state"],
        "cancelled"
    );
    assert_eq!(ranges(&store, cancelled), [(0, 2)]);
}

#[test]
fn workflow_batch_bounds_types_and_never_publishes_an_oversized_envelope() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, spec(3), None);
    let run = queue(&mut store, json!({"items":[1,1.0,false,null,{},[]]}), 1);
    drain(&mut store, 1);
    let view = store.run(run).unwrap();
    let batches = &view.output["end"]["batches"];
    assert_eq!(batches, &json!([[1, 1.0, false], [null, {}, []]]));
    assert!(batches[0][0].is_i64());
    assert!(batches[0][1].is_f64());
    let empty = queue(&mut store, json!({"items":[]}), 2);
    drain(&mut store, 2);
    assert_eq!(
        json!(store.run(empty).unwrap().output["end"]),
        json!({"batches":[],"item_count":0,"done":true})
    );
    assert!(ranges(&store, empty).is_empty());
    for data in [
        json!({}),
        json!({"items": null}),
        json!({"items": vec![0;257]}),
        json!({"items":["x".repeat(65_510)]}),
    ] {
        let invalid = queue(&mut store, data, 3);
        drain(&mut store, 3);
        let view = store.run(invalid).unwrap();
        assert_eq!(view.state, "dead_letter");
        assert!(view.output.is_empty());
        assert_eq!(step(&store, invalid, "batch")["failure"], "invalid_output");
        assert_eq!(step(&store, invalid, "end")["state"], "cancelled");
    }
}

#[test]
fn workflow_batch_yields_the_lease_and_counts_against_shared_capacity() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, spec(2), None);
    let active = queue(&mut store, json!({"items":[1,2,3,4,5]}), 1);
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    for _ in 1..MAX_OPEN_RUNS {
        queue(&mut store, json!({"items":[]}), 1);
    }
    assert!(store.submit(request(json!({"items":[]})), 1).is_err());
    let batch = store.claim("processing", 1).unwrap().unwrap();
    assert_eq!(batch.run_id, active);
    let mut other = database.open();
    let parallel = other.claim("parallel", 1).unwrap().unwrap();
    assert_ne!(parallel.run_id, active);
    assert_eq!(parallel.node.id, "start");
    other.finish(&parallel, &parallel.input, 1).unwrap();
    store.finish(&batch, &batch.input, 1).unwrap();
    assert_eq!(ranges(&store, active), [(0, 2), (2, 4)]);
    assert_eq!(store.stats().unwrap().running, 2);
}

#[test]
fn workflow_batch_migrates_a_v24_wait_without_changing_prior_checkpoints() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version":5,"id":"batched","name":"Prior wait",
            "nodes":[{"kind":"manual","id":"start"},{"kind":"wait","id":"old","wait_ms":10}],
            "edges":[{"from":"start","from_port":"main","to":"old","to_port":"main"}]
        }),
        None,
    );
    let old = queue(&mut store, json!({"previous":true}), 1);
    drain(&mut store, 1);
    let view = serde_json::to_value(store.run(old).unwrap()).unwrap();
    let events = serde_json::to_value(store.events(old, 0, 200).unwrap()).unwrap();
    drop(store);
    let previous = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_batch_schema(&previous);
    previous.execute_batch("PRAGMA user_version=24").unwrap();
    let mut store = database.open();
    assert_eq!(
        previous
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(serde_json::to_value(store.run(old).unwrap()).unwrap(), view);
    assert_eq!(
        serde_json::to_value(store.events(old, 0, 200).unwrap()).unwrap(),
        events
    );
    publish(&mut store, spec(2), Some(1));
    let new = queue(&mut store, json!({"items":[1,2,3]}), 11);
    drain(&mut store, 11);
    assert_eq!(store.run(old).unwrap().state, "succeeded");
    assert!(ranges(&store, old).is_empty());
    assert_eq!(ranges(&store, new), [(0, 2), (2, 3)]);
}

#[test]
fn v6_join_can_feed_its_ordered_input_list_to_a_batch() {
    let database = Database::new();
    let mut store = database.open();
    let mut configured = spec(1);
    configured["nodes"][1]["item_path"] = json!(["inputs"]);
    configured["nodes"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"join","kind":"join","inputs":["two","one"]}));
    configured["edges"] = json!([
        {"from":"start","from_port":"main","to":"join","to_port":"one"},
        {"from":"start","from_port":"main","to":"join","to_port":"two"},
        {"from":"join","from_port":"main","to":"batch","to_port":"main"},
        {"from":"batch","from_port":"main","to":"end","to_port":"main"}
    ]);
    publish(&mut store, configured, None);
    let run = queue(&mut store, json!({"typed":1.0}), 1);
    drain(&mut store, 1);
    assert_eq!(
        json!(store.run(run).unwrap().output["end"]),
        json!({
            "batches":[[{"port":"two","state":"produced","value":{"typed":1.0}}],
                       [{"port":"one","state":"produced","value":{"typed":1.0}}]],
            "done":true,"item_count":2
        })
    );
}
