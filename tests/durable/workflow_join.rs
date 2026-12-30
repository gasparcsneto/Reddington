use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_join_schema};
use reddington::model::{Error, LEASE_MS, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::sync::{Arc, Barrier};

fn graph() -> Value {
    json!({"schema_version":5,"id":"joined","name":"Join workflow","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"left","kind":"set","fields":{"route":"left"}},
        {"id":"right","kind":"set","fields":{"route":"right"}},
        {"id":"join","kind":"join","inputs":["second","first"]},
        {"id":"end","kind":"set","fields":{"done":true}}
    ],"edges":[
        {"from":"start","from_port":"main","to":"left","to_port":"main"},
        {"from":"start","from_port":"main","to":"right","to_port":"main"},
        {"from":"left","from_port":"main","to":"join","to_port":"first"},
        {"from":"right","from_port":"main","to":"join","to_port":"second"},
        {"from":"join","from_port":"main","to":"end","to_port":"main"}
    ]})
}

fn item_graph() -> Value {
    let mut document = graph();
    document["schema_version"] = json!(reddington::model::MAX_SCHEMA);
    document["item_mode"] = json!(true);
    document["nodes"][0]["kind"] = json!("trigger");
    document["nodes"][0]["trigger"] = json!({"trigger_type":"manual"});
    document
}

#[test]
fn item_mode_keeps_order_and_links_through_a_fork_join_and_replay() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, item_graph(), None);
    let run = queue(
        &mut store,
        1,
        json!({"items":[{"number":7,"paired":[{"node":"spoofed"}]},{"number":9}]}),
    );
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 2).unwrap());
    }
    let view = store.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    let items = view.output["end"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 4);
    for (index, (route, number)) in [("right", 7), ("right", 9), ("left", 7), ("left", 9)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(items[index]["json"]["route"], route);
        assert_eq!(items[index]["json"]["number"], number);
        assert_eq!(items[index]["json"]["done"], true);
        assert_eq!(
            items[index]["paired"],
            json!([{"node":"join","port":"main","index":index}])
        );
    }
    let step = |node: &str| {
        view.steps
            .iter()
            .find(|step| step.node_id == node)
            .unwrap()
            .output
            .as_ref()
            .unwrap()
    };
    assert_eq!(step("start")["items"][0]["paired"], json!([]));
    assert_eq!(
        step("join")["items"][0]["paired"],
        json!([{"node":"right","port":"main","index":0}])
    );
    assert_eq!(
        step("join")["items"][2]["paired"],
        json!([{"node":"left","port":"main","index":0}])
    );
    assert_eq!(
        step("left")["items"][0]["paired"],
        json!([{"node":"start","port":"main","index":0}])
    );

    let replay = store.replay(run, 3).unwrap().run_id;
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 4).unwrap());
    }
    let replay = store.run(replay).unwrap();
    assert_eq!(replay.replay_of, Some(run));
    assert_eq!(replay.output, view.output);
}

#[test]
fn item_mode_keeps_empty_batches_and_refuses_unadapted_effects() {
    let path = Database::new();
    let mut store = path.open();
    let mut invalid = item_graph();
    invalid["nodes"][1] = json!({
        "id":"left", "kind":"http", "http":{"method":"POST", "url":"https://example.invalid"}
    });
    assert!(matches!(
        store.publish(publication(invalid, None)),
        Err(Error::Invalid(_))
    ));
    publish(&mut store, item_graph(), None);
    for items in [json!([42]), json!(vec![json!({}); 257])] {
        let request = StartRun {
            workflow_id: "joined".into(),
            input: serde_json::from_value(json!({"items":items})).unwrap(),
            revision: None,
            idempotency_key: None,
            stop_after: None,
        };
        assert!(matches!(store.submit(request, 1), Err(Error::Invalid(_))));
    }
    assert_eq!(store.stats().unwrap().queued, 0);
    let run = queue(&mut store, 1, json!({"items":[]}));
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 2).unwrap());
    }
    let view = store.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["end"]["items"], json!([]));
}

#[test]
fn item_conditions_route_each_item_and_keep_port_local_parent_indexes() {
    let path = Database::new();
    let mut store = path.open();
    let mut document = item_graph();
    document["nodes"].as_array_mut().unwrap().push(json!({
        "id":"choice","kind":"condition","predicate":{"op":"gt","path":["number"],"value":8}
    }));
    let edges = document["edges"].as_array_mut().unwrap();
    edges[0]["from"] = json!("choice");
    edges[0]["from_port"] = json!("true");
    edges[1]["from"] = json!("choice");
    edges[1]["from_port"] = json!("false");
    edges.push(json!({"from":"start","from_port":"main","to":"choice","to_port":"main"}));
    publish(&mut store, document, None);
    let run = queue(
        &mut store,
        1,
        json!({"items":[{"number":7},{"number":9},{"number":6}]}),
    );
    for _ in 0..6 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 2).unwrap());
    }
    let mixed = store.run(run).unwrap();
    assert_eq!(mixed.state, "succeeded");
    let find = |node: &str| {
        mixed
            .steps
            .iter()
            .find(|step| step.node_id == node)
            .unwrap()
    };
    assert_eq!(find("choice").chosen_port, None);
    let right = &find("right").output.as_ref().unwrap()["items"];
    let left = &find("left").output.as_ref().unwrap()["items"];
    assert_eq!(
        right[0]["paired"],
        json!([{"node":"choice","port":"false","index":0}])
    );
    assert_eq!(
        right[1]["paired"],
        json!([{"node":"choice","port":"false","index":1}])
    );
    assert_eq!(
        left[0]["paired"],
        json!([{"node":"choice","port":"true","index":0}])
    );
    let items = mixed.output["end"]["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item["json"]["number"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [7, 6, 9]
    );

    let run = queue(&mut store, 3, json!({"items":[{"number":12}]}));
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 4).unwrap());
    }
    let one_branch = store.run(run).unwrap();
    assert_eq!(one_branch.state, "succeeded");
    assert_eq!(
        one_branch
            .steps
            .iter()
            .find(|step| step.node_id == "right")
            .unwrap()
            .state,
        "skipped"
    );
    assert_eq!(one_branch.output["end"]["items"][0]["json"]["number"], 12);
}

#[test]
fn item_batch_recovers_between_slices_with_the_original_links() {
    let path = Database::new();
    let workflow = json!({
        "schema_version":reddington::model::MAX_SCHEMA, "id":"joined", "name":"Item batches", "item_mode":true,
        "nodes":[{"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
            {"id":"batch","kind":"batch","item_path":["items"],"batch_size":2},
            {"id":"end","kind":"set","fields":{"done":true}}],
        "edges":[{"from":"start","from_port":"main","to":"batch","to_port":"main"},
            {"from":"batch","from_port":"main","to":"end","to_port":"main"}]
    });
    let run = {
        let mut store = path.open();
        publish(&mut store, workflow, None);
        let run = queue(&mut store, 1, json!({"items":[{"n":1},{"n":2},{"n":3}]}));
        assert!(tick(&mut store, &PureExecutor, "before", || 2).unwrap());
        assert!(tick(&mut store, &PureExecutor, "before", || 3).unwrap());
        assert_eq!(
            store
                .run(run)
                .unwrap()
                .steps
                .iter()
                .find(|step| step.node_id == "batch")
                .unwrap()
                .batch
                .as_ref()
                .unwrap()
                .cursor,
            2
        );
        run
    };
    let mut store = path.open();
    assert!(tick(&mut store, &PureExecutor, "after", || 4).unwrap());
    assert!(tick(&mut store, &PureExecutor, "after", || 5).unwrap());
    let view = store.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    let batch = view
        .steps
        .iter()
        .find(|step| step.node_id == "batch")
        .unwrap();
    let batch_output = &batch.output.as_ref().unwrap()["items"];
    for index in 0..3 {
        assert_eq!(
            batch_output[index]["paired"],
            json!([{"node":"start","port":"main","index":index}])
        );
        assert_eq!(
            view.output["end"]["items"][index]["paired"],
            json!([{"node":"batch","port":"main","index":index}])
        );
    }
}

#[test]
fn item_join_by_position_preserves_both_parents() {
    let path = Database::new();
    let mut store = path.open();
    let mut document = item_graph();
    document["nodes"][3]["item_merge_by_index"] = json!(true);
    publish(&mut store, document, None);
    let run = queue(&mut store, 1, json!({"items":[{"n":1},{"n":2}]}));
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 2).unwrap());
    }
    let view = store.run(run).unwrap();
    let items = view
        .steps
        .iter()
        .find(|step| step.node_id == "join")
        .unwrap()
        .output
        .as_ref()
        .unwrap()["items"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 2);
    for (index, item) in items.iter().enumerate() {
        assert_eq!(item["json"]["n"], index + 1);
        assert_eq!(item["json"]["route"], "left");
        assert_eq!(
            item["paired"],
            json!([
                {"node":"right","port":"main","index":index},
                {"node":"left","port":"main","index":index}
            ])
        );
    }
}

#[test]
fn legacy_graphs_keep_items_as_an_ordinary_payload_field() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, graph(), None);
    let run = queue(&mut store, 1, json!({"items":[{"n":7},{"n":9}]}));
    for _ in 0..5 {
        assert!(tick(&mut store, &PureExecutor, "worker", || 2).unwrap());
    }
    let view = store.run(run).unwrap();
    assert_eq!(
        view.output["end"]["inputs"][0]["value"]["items"],
        json!([{"n":7},{"n":9}])
    );
    let replay = serde_json::to_value(store.run_timeline(run).unwrap()).unwrap();
    assert!(
        replay["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|step| step.get("item_lineage").is_none())
    );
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

fn queue(store: &mut SqliteStore, now: i64, input: Value) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "joined".into(),
                revision: None,
                idempotency_key: None,
                input: input.as_object().unwrap().clone(),
            },
            now,
        )
        .unwrap()
        .run_id
}

fn tick_at(store: &mut SqliteStore, now: i64) -> bool {
    tick(store, &PureExecutor, "driver", || now).unwrap()
}

fn drain(store: &mut SqliteStore, now: i64) {
    for _ in 0..100 {
        if !tick_at(store, now) {
            return;
        }
    }
    panic!("fixture failed to settle")
}

fn step(store: &SqliteStore, run: i64, id: &str) -> Value {
    let run = store.run(run).unwrap();
    serde_json::to_value(
        run.steps
            .into_iter()
            .find(|step| step.node_id == id)
            .unwrap(),
    )
    .unwrap()
}

fn event_count(store: &SqliteStore, run: i64, kind: &str) -> usize {
    store
        .events(run, 0, 200)
        .unwrap()
        .iter()
        .filter(|event| event.kind == kind)
        .count()
}

#[test]
fn workflow_join_validates_ports_and_acyclic_topology() {
    let database = Database::new();
    let mut store = database.open();
    for case in [
        "wrong_version",
        "missing_input",
        "duplicate_input",
        "missing_to_port",
        "source_port",
        "nested_cycle",
        "too_many_inputs",
        "detached_component",
    ] {
        let mut invalid = graph();
        match case {
            "wrong_version" => invalid["schema_version"] = json!(4),
            "missing_input" => {
                invalid["edges"].as_array_mut().unwrap().remove(3);
            }
            "duplicate_input" => invalid["edges"][3]["to_port"] = json!("first"),
            "missing_to_port" => {
                invalid["edges"][2]
                    .as_object_mut()
                    .unwrap()
                    .remove("to_port");
            }
            "source_port" => invalid["edges"][2]["from_port"] = json!("true"),
            "nested_cycle" => invalid["edges"][3]["from"] = json!("end"),
            "too_many_inputs" => {
                invalid["nodes"][3]["inputs"] = json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"])
            }
            "detached_component" => {
                invalid["edges"].as_array_mut().unwrap().remove(0);
            }
            _ => unreachable!(),
        }
        assert!(
            matches!(
                store.publish(publication(invalid, None)),
                Err(Error::Invalid(_))
            ),
            "{case}"
        );
    }
    publish(&mut store, graph(), None);
}

#[test]
fn workflow_join_reopens_pending_wait_and_replays_pinned_order() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = graph();
    spec["nodes"][2] = json!({"id":"right","kind":"wait","wait_ms":30});
    publish(&mut store, spec.clone(), None);
    let run = queue(&mut store, 1, json!({"value":1.0}));
    drain(&mut store, 1);
    assert_eq!(step(&store, run, "join")["state"], "waiting");
    assert_eq!(step(&store, run, "right")["wake_ms"], 31);
    assert_eq!(event_count(&store, run, "step.join_ready"), 0);
    drop(store);
    let mut store = database.open();
    spec["nodes"][3]["inputs"] = json!(["first", "second"]);
    spec["nodes"][2]["wait_ms"] = json!(90);
    publish(&mut store, spec, Some(1));
    assert!(!tick_at(&mut store, 30));
    drain(&mut store, 31);
    let view = store.run(run).unwrap();
    let wanted = json!({"done":true, "inputs":[
        {"port":"second","state":"produced","value":{"value":1.0}},
        {"port":"first","state":"produced","value":{"value":1.0,"route":"left"}}
    ]});
    assert_eq!(json!(view.output["end"]), wanted);
    assert!(view.output["end"]["inputs"][0]["value"]["value"].is_f64());
    assert_eq!(event_count(&store, run, "step.wait_elapsed"), 1);
    assert_eq!(event_count(&store, run, "step.join_ready"), 1);
    let replay = store.replay(run, 40).unwrap().run_id;
    drain(&mut store, 40);
    assert_eq!(step(&store, replay, "right")["wake_ms"], 70);
    drain(&mut store, 70);
    let cloned = store.run(replay).unwrap();
    assert_eq!(
        (cloned.revision, cloned.replay_of, cloned.output),
        (1, Some(run), view.output)
    );
}

#[test]
fn workflow_join_waits_for_skips_and_preserves_an_empty_active_value() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = graph();
    spec["nodes"] = json!([
        {"id":"start","kind":"manual"},
        {"id":"gate","kind":"condition","predicate":{"op":"exists","path":["ok"]}},
        {"id":"join","kind":"join","inputs":["second","first"]},
        {"id":"end","kind":"set","fields":{}}
    ]);
    spec["edges"] = json!([
        {"from":"start","from_port":"main","to":"gate","to_port":"main"},
        {"from":"gate","from_port":"false","to":"join","to_port":"first"},
        {"from":"gate","from_port":"true","to":"join","to_port":"second"},
        {"from":"join","from_port":"main","to":"end","to_port":"main"}
    ]);
    publish(&mut store, spec.clone(), None);
    let run = queue(&mut store, 1, json!({}));
    drain(&mut store, 1);
    assert_eq!(
        json!(store.run(run).unwrap().output["end"]),
        json!({"inputs":[
            {"port":"second","state":"skipped"},
            {"port":"first","state":"produced","value":{}}
        ]})
    );
    assert_eq!(step(&store, run, "gate")["chosen_port"], "false");
    spec["edges"][1]["from_port"] = json!("true");
    publish(&mut store, spec, Some(1));
    let ignored = queue(&mut store, 2, json!({}));
    drain(&mut store, 2);
    let view = store.run(ignored).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(json!(view.output), json!({"gate":{}}));
    for node in ["join", "end"] {
        let skipped = step(&store, ignored, node);
        assert_eq!(
            (
                skipped["state"].as_str(),
                skipped["skipped_by"].as_str(),
                skipped["attempt"].as_u64()
            ),
            (Some("skipped"), Some("gate"), Some(0))
        );
    }
    assert_eq!(event_count(&store, ignored, "step.join_ready"), 0);
}

#[test]
fn workflow_join_output_flows_through_a_waiting_leaf() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = graph();
    spec["nodes"][4] = json!({"id":"end","kind":"wait","wait_ms":10});
    publish(&mut store, spec, None);
    let run = queue(&mut store, 1, json!({}));
    drain(&mut store, 1);
    let joined = step(&store, run, "join");
    assert_eq!(joined["state"], "succeeded");
    assert_eq!(step(&store, run, "end")["state"], "sleeping");
    assert!(!tick_at(&mut store, 10));
    drain(&mut store, 11);
    let finished = store.run(run).unwrap();
    assert_eq!(finished.state, "succeeded");
    assert_eq!(json!(finished.output["end"]), joined["output"]);
    assert_eq!(event_count(&store, run, "step.wait_elapsed"), 1);
}

#[test]
fn workflow_join_competing_writers_release_the_step_once() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, graph(), None);
    let run = queue(&mut store, 1, json!({}));
    assert!(tick_at(&mut store, 1));
    let barrier = Arc::new(Barrier::new(2));
    std::thread::scope(|creator| {
        let mut workers = Vec::new();
        for name in ["one", "two"] {
            let claim = store.claim(name, 1).unwrap().unwrap();
            let mut writer = database.open();
            let barrier = barrier.clone();
            workers.push(creator.spawn(move || {
                barrier.wait();
                writer.finish(&claim, &claim.input, 1).unwrap();
                barrier.wait();
                writer.claim(name, 1).unwrap()
            }));
        }
        let mut claims = workers
            .into_iter()
            .filter_map(|worker| worker.join().unwrap());
        let join = claims.next().unwrap();
        assert_eq!(join.node.id, "join");
        assert!(claims.next().is_none());
        store.finish(&join, &Default::default(), 1).unwrap();
    });
    drain(&mut store, 1);
    assert_eq!(store.run(run).unwrap().state, "succeeded");
    assert_eq!(step(&store, run, "join")["attempt"], 1);
    assert_eq!(event_count(&store, run, "step.join_ready"), 1);
}

#[test]
fn workflow_join_rolls_back_and_retries_only_a_valid_lease() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, graph(), None);
    let run = queue(&mut store, 1, json!({}));
    assert!(tick_at(&mut store, 1));
    assert!(tick_at(&mut store, 1));
    let stale = store.claim("first", 1).unwrap().unwrap();
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER fail_join BEFORE INSERT ON events WHEN NEW.kind='step.join_ready'
        BEGIN SELECT RAISE(ABORT,'join fault'); END;",
        )
        .unwrap();
    assert!(store.finish(&stale, &stale.input, 1).is_err());
    assert_eq!(step(&store, run, "join")["state"], "waiting");
    assert_eq!(step(&store, run, "right")["state"], "leased");
    assert_eq!(control.query_row("SELECT state FROM workflow_inputs WHERE run_id=?1 AND node_id='join' AND port='second'",
                                [run], |row| row.get::<_, String>(0)).unwrap(), "pending");
    control.execute_batch("DROP TRIGGER fail_join;").unwrap();
    drop(store);
    let mut store = database.open();
    let now = 2 + LEASE_MS;
    let active = store.claim("replacement", now).unwrap().unwrap();
    assert!(matches!(
        store.finish(&stale, &stale.input, now),
        Err(Error::StaleLease)
    ));
    store.finish(&active, &active.input, now).unwrap();
    drain(&mut store, now);
    assert_eq!(store.run(run).unwrap().state, "succeeded");
    assert_eq!(event_count(&store, run, "step.join_ready"), 1);
}

#[test]
fn workflow_join_fences_cancelled_failed_and_oversized_runs() {
    let database = Database::new();
    let mut store = database.open();
    let mut spec = graph();
    spec["nodes"][2] = json!({"id":"right","kind":"wait","wait_ms":30});
    publish(&mut store, spec, None);
    let cancelled = queue(&mut store, 1, json!({}));
    drain(&mut store, 1);
    store.cancel(cancelled, 30).unwrap();
    drain(&mut store, 31);
    assert_eq!(step(&store, cancelled, "join")["state"], "cancelled");
    assert_eq!(event_count(&store, cancelled, "step.join_ready"), 0);

    let failed = queue(&mut store, 40, json!({}));
    assert!(tick_at(&mut store, 40));
    let left = store.claim("faulty", 40).unwrap().unwrap();
    assert_eq!(left.node.id, "left");
    assert!(tick_at(&mut store, 40));
    store.fail(&left, Failure::InvalidOutput, 41).unwrap();
    drain(&mut store, 70);
    assert_eq!(store.run(failed).unwrap().state, "dead_letter");
    assert_eq!(step(&store, failed, "join")["state"], "cancelled");
    assert_eq!(event_count(&store, failed, "step.wait_elapsed"), 0);

    publish(&mut store, graph(), Some(1));
    let oversized = queue(&mut store, 100, json!({"large":"x".repeat(33_000)}));
    drain(&mut store, 100);
    assert_eq!(store.run(oversized).unwrap().state, "dead_letter");
    assert_eq!(step(&store, oversized, "join")["failure"], "invalid_output");
    assert_eq!(step(&store, oversized, "end")["state"], "cancelled");
}

#[test]
fn workflow_join_migrates_v23_with_an_armed_timer_and_unchanged_events() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version":4,"id":"joined","name":"Prior timed run",
            "nodes":[{"kind":"manual","id":"start"},{"kind":"wait","id":"right","wait_ms":30}],
            "edges":[{"from":"start","from_port":"main","to":"right"}]
        }),
        None,
    );
    let run = queue(&mut store, 1, json!({}));
    drain(&mut store, 1);
    let view = serde_json::to_value(store.run(run).unwrap()).unwrap();
    let events = serde_json::to_value(store.events(run, 0, 200).unwrap()).unwrap();
    drop(store);
    let previous = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_join_schema(&previous);
    previous.execute_batch("PRAGMA user_version=23").unwrap();
    let mut store = database.open();
    assert_eq!(
        previous
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(serde_json::to_value(store.run(run).unwrap()).unwrap(), view);
    assert_eq!(
        serde_json::to_value(store.events(run, 0, 200).unwrap()).unwrap(),
        events
    );
    publish(&mut store, graph(), Some(1));
    let current = queue(&mut store, 31, json!({}));
    drain(&mut store, 31);
    assert_eq!(store.run(run).unwrap().state, "succeeded");
    assert_eq!(store.run(current).unwrap().state, "succeeded");
    assert_eq!(event_count(&store, run, "step.join_ready"), 0);
}
