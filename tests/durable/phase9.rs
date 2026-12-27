use super::{CURRENT_SCHEMA_VERSION, Database};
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

fn drain(store: &mut reddington::sqlite::SqliteStore, now: i64) {
    for step in 0..64 {
        let Some(claim) = store.claim("phase9", now + step).unwrap() else {
            break;
        };
        match claim.node.kind {
            reddington::model::NodeKind::Compare => {
                store.execute_compare_claim(&claim, now + step).unwrap()
            }
            reddington::model::NodeKind::Memory => {
                store.execute_memory_claim(&claim, now + step).unwrap()
            }
            _ => {
                let output = PureExecutor
                    .execute(&claim.node, claim.input.clone())
                    .unwrap();
                store.finish(&claim, &output, now + step).unwrap();
            }
        }
    }
}

fn arena(id: &str, mode: &str, strategy: &str, node_mode: Option<&str>) -> serde_json::Value {
    let mut workflow = json!({
        "schema_version": 13,
        "id": id,
        "name": "Arena",
        "permission_mode": mode,
        "nodes": [
            {"id":"start","kind":"manual"},
            {"id":"arena","kind":"compare","compare":{
                "prompt":"Answer briefly.",
                "strategy": strategy,
                "candidates":[
                    {"id":"standard","agent_id":"local-writer","routing_classification":"standard"},
                    {"id":"abliterated","agent_id":"local-reviewer","routing_classification":"abliterated"}
                ]
            }}
        ],
        "edges":[{"from":"start","from_port":"main","to":"arena","to_port":"main"}]
    });
    if let Some(node_mode) = node_mode {
        workflow["nodes"][1]["permission_mode"] = json!(node_mode);
    }
    workflow
}

#[test]
fn schema_twelve_workflows_remain_valid_without_compare_nodes() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "legacy",
            "name": "Legacy",
            "nodes": [
                {"id":"start","kind":"manual"},
                {"id":"mark","kind":"set","fields":{"ok":true},"retry":{"max_retries":1,"backoff_ms":10}}
            ],
            "edges":[{"from":"start","from_port":"main","to":"mark","to_port":"main"}]
        }),
    );
}

#[test]
fn compare_plan_dry_run_persists_resolved_candidates_without_side_effects() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, arena("plan-arena", "auto", "all", Some("plan")));
    let plan = store.plan_workflow("plan-arena", None).unwrap();
    let arena_plan = plan.nodes.iter().find(|node| node.id == "arena").unwrap();
    assert_eq!(arena_plan.compare_candidates.as_ref().unwrap().len(), 2);
    assert_eq!(
        arena_plan.compare_candidates.as_ref().unwrap()[1].model_class,
        "abliterated"
    );
    let admission = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "plan-arena".into(),
                input: json!({"prompt":"hello"}).as_object().unwrap().clone(),
                idempotency_key: None,
                revision: None,
            },
            10,
        )
        .unwrap();
    drain(&mut store, 20);
    let view = store.run(admission.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    let step = view
        .steps
        .iter()
        .find(|step| step.node_id == "arena")
        .unwrap();
    let output = step.output.as_ref().unwrap();
    assert_eq!(output["planned"], json!(true));
    let candidates = output["candidates"].as_array().unwrap();
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0]["model_class"], "standard");
    assert_eq!(candidates[1]["model_class"], "abliterated");
    let encoded = serde_json::to_string(output).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.contains("api_key="));
    let comparisons = store.compare_results(admission.run_id).unwrap();
    assert_eq!(comparisons[0].candidates.len(), 2);
    assert!(
        comparisons[0]
            .candidates
            .iter()
            .all(|item| item.status == "planned")
    );
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn compare_live_run_records_candidates_and_winner_pick() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        arena("live-arena", "full_access", "manual_pick", None),
    );
    let admission = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "live-arena".into(),
                input: json!({"prompt":"hello arena"}).as_object().unwrap().clone(),
                idempotency_key: None,
                revision: None,
            },
            10,
        )
        .unwrap();
    drain(&mut store, 20);
    let view = store.run(admission.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    let comparisons = store.compare_results(admission.run_id).unwrap();
    assert_eq!(comparisons.len(), 1);
    assert_eq!(comparisons[0].candidates.len(), 2);
    assert!(
        comparisons[0]
            .candidates
            .iter()
            .all(|item| item.status == "ok" && item.latency_ms >= 0)
    );
    let picked = store
        .pick_compare_winner(admission.run_id, "arena", "abliterated", 40)
        .unwrap();
    assert_eq!(picked.winner_candidate_id.as_deref(), Some("abliterated"));
    assert!(
        picked
            .candidates
            .iter()
            .any(|item| item.candidate_id == "abliterated" && item.winner)
    );
    let reloaded = store.compare_results(admission.run_id).unwrap();
    assert_eq!(
        reloaded[0].winner_candidate_id.as_deref(),
        Some("abliterated")
    );
}

#[test]
fn compare_redacts_secret_material_from_persisted_summaries() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        arena("secret-arena", "full_access", "all", None),
    );
    let admission = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "secret-arena".into(),
                input: json!({"prompt":"hello"}).as_object().unwrap().clone(),
                idempotency_key: None,
                revision: None,
            },
            10,
        )
        .unwrap();
    drain(&mut store, 20);
    store
        .persist_compare_results(
            admission.run_id,
            "arena",
            &[reddington::workflow_compare::CandidateResult {
                candidate_id: "standard".into(),
                provider_id: Some("llama-local".into()),
                agent_id: Some("local-writer".into()),
                model_class: "standard".into(),
                latency_ms: 4,
                status: "ok".into(),
                output_summary: "leaked sk-secret-token".into(),
                winner: false,
            }],
        )
        .unwrap();
    let comparisons = store.compare_results(admission.run_id).unwrap();
    assert_eq!(comparisons[0].candidates[0].output_summary, "[redacted]");
}
