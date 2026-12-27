use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::mcp_connectors::{ConnectorDraft, ConnectorTransport};
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionQueue, Failure, NodeExecutor, WorkflowStore};
use reddington::worker::PureExecutor;
use reddington::workflow_resilience::{ImportRequest, WorkflowBundle};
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
    for step in 0..96 {
        let Some(claim) = store.claim("phase7", now + step).unwrap() else {
            break;
        };
        match claim.node.kind {
            reddington::model::NodeKind::Subworkflow => {
                store.execute_subworkflow_claim(&claim, now + step).unwrap()
            }
            reddington::model::NodeKind::McpTool => {
                assert!(
                    store
                        .prepare_mcp_tool_claim(&claim, now + step)
                        .unwrap()
                        .is_none()
                )
            }
            reddington::model::NodeKind::Memory => {
                store.execute_memory_claim(&claim, now + step).unwrap()
            }
            reddington::model::NodeKind::Checkpoint => {
                store.execute_checkpoint_claim(&claim, now + step).unwrap()
            }
            reddington::model::NodeKind::Agent => {
                let reply = reddington::sqlite::SqliteStore::local_agent_reply(
                    &store
                        .resolve_agent_route(
                            &WorkflowStore::revision(
                                store,
                                &store.run(claim.run_id).unwrap().workflow_id,
                                None,
                            )
                            .unwrap()
                            .workflow,
                            &claim.node,
                        )
                        .unwrap(),
                    &claim.input,
                );
                let output = store
                    .apply_agent_reply(
                        &claim.node,
                        claim.input.clone(),
                        &store
                            .resolve_agent_route(
                                &WorkflowStore::revision(
                                    store,
                                    &store.run(claim.run_id).unwrap().workflow_id,
                                    None,
                                )
                                .unwrap()
                                .workflow,
                                &claim.node,
                            )
                            .unwrap(),
                        &reply,
                        false,
                    )
                    .unwrap();
                store.finish(&claim, &output, now + step).unwrap();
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

#[test]
fn schema_eleven_workflows_remain_valid_without_resilience_fields() {
    let workflow: reddington::model::Workflow = serde_json::from_value(json!({
        "schema_version": 11,
        "id": "legacy",
        "name": "Legacy",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "mark", "kind": "set", "fields": {"ok": true}}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]
    }))
    .unwrap();
    let database = Database::new();
    let mut store = database.open();
    store
        .publish(Publication {
            workflow: workflow.clone(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let mut blocked = workflow;
    blocked.id = "legacy-retry".into();
    blocked.nodes[1].retry = Some(reddington::workflow_resilience::RetryPolicy {
        max_retries: 1,
        backoff_ms: 10,
    });
    assert!(
        store
            .publish(Publication {
                workflow: blocked,
                expected_revision: None,
                version_note: None,
            })
            .is_err()
    );
}

#[test]
fn per_node_retries_then_records_retried_telemetry() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "retry-flow",
            "name": "Retry flow",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "work", "kind": "set", "fields": {"ok": true}, "retry": {"max_retries": 2, "backoff_ms": 0}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "work", "to_port": "main"}]
        }),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "retry-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    let start = store.claim("phase7", 2).unwrap().unwrap();
    assert_eq!(start.node.id, "start");
    let start_output = PureExecutor
        .execute(&start.node, start.input.clone())
        .unwrap();
    store.finish(&start, &start_output, 3).unwrap();
    let claim = store.claim("phase7", 10).unwrap().unwrap();
    assert_eq!(claim.node.id, "work");
    store.fail(&claim, Failure::InvalidOutput, 10).unwrap();
    let waiting = store.run(run.run_id).unwrap();
    assert_eq!(waiting.state, "running");
    let retry = store.claim("phase7", 11).unwrap().unwrap();
    assert_eq!(retry.attempt, 2);
    let output = PureExecutor
        .execute(&retry.node, retry.input.clone())
        .unwrap();
    store.finish(&retry, &output, 12).unwrap();
    let view = store.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    let telemetry = store.run_telemetry(run.run_id).unwrap();
    let work = telemetry
        .nodes
        .iter()
        .find(|node| node.node_id == "work")
        .unwrap();
    assert_eq!(work.status, "retried");
    assert_eq!(work.retry_count, 1);
    assert!(work.attempts >= 2);
    let encoded = serde_json::to_string(&telemetry).unwrap();
    assert!(!encoded.contains("sk-"));
}

#[test]
fn on_error_fail_continue_and_route_error() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_mcp_connector(
            ConnectorDraft {
                id: "offline".into(),
                name: "Offline".into(),
                transport: ConnectorTransport::Http,
                endpoint: Some("http://127.0.0.1:9/mcp".into()),
                command: None,
                api_key_env: Some("MCP_API_KEY".into()),
                tags: vec![],
                enabled: false,
            },
            1,
        )
        .unwrap();

    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "fail-flow",
            "name": "Fail flow",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "tool", "kind": "mcp_tool", "mcp_tool": {"connector_id": "offline"}, "on_error": "fail"},
                {"id": "after", "kind": "set", "fields": {"done": true}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "tool", "to_port": "main"},
                {"from": "tool", "from_port": "main", "to": "after", "to_port": "main"}
            ]
        }),
    );
    let failed = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "fail-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            2,
        )
        .unwrap();
    drain(&mut store, 3);
    assert_eq!(store.run(failed.run_id).unwrap().state, "dead_letter");

    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "continue-flow",
            "name": "Continue flow",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "tool", "kind": "mcp_tool", "mcp_tool": {"connector_id": "offline"}, "retry": {"max_retries": 1, "backoff_ms": 0}, "on_error": "continue"},
                {"id": "after", "kind": "set", "fields": {"done": true}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "tool", "to_port": "main"},
                {"from": "tool", "from_port": "main", "to": "after", "to_port": "main"}
            ]
        }),
    );
    let continued = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "continue-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            20,
        )
        .unwrap();
    drain(&mut store, 21);
    let view = store.run(continued.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["after"]["done"], json!(true));
    let telemetry = store.run_telemetry(continued.run_id).unwrap();
    let tool = telemetry
        .nodes
        .iter()
        .find(|node| node.node_id == "tool")
        .unwrap();
    assert_eq!(tool.status, "error");
    assert_eq!(tool.on_error.as_deref(), Some("continue"));
    assert!(tool.retry_count >= 1);

    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "route-flow",
            "name": "Route flow",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "tool", "kind": "mcp_tool", "mcp_tool": {"connector_id": "offline"}, "on_error": "route_error"},
                {"id": "ok", "kind": "set", "fields": {"lane": "main"}},
                {"id": "recover", "kind": "set", "fields": {"lane": "error"}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "tool", "to_port": "main"},
                {"from": "tool", "from_port": "main", "to": "ok", "to_port": "main"},
                {"from": "tool", "from_port": "error", "to": "recover", "to_port": "main"}
            ]
        }),
    );
    let routed = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "route-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            40,
        )
        .unwrap();
    drain(&mut store, 41);
    let view = store.run(routed.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["recover"]["lane"], json!("error"));
    assert!(
        view.steps
            .iter()
            .any(|step| step.node_id == "ok" && step.state == "skipped")
    );
    let telemetry = store.run_telemetry(routed.run_id).unwrap();
    let tool = telemetry
        .nodes
        .iter()
        .find(|node| node.node_id == "tool")
        .unwrap();
    assert_eq!(tool.routed_port.as_deref(), Some("error"));
    assert_eq!(
        telemetry
            .nodes
            .iter()
            .find(|node| node.node_id == "ok")
            .unwrap()
            .status,
        "skipped"
    );
}

#[test]
fn telemetry_redacts_secret_material_from_summaries() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "secret-flow",
            "name": "Secret flow",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "mark", "kind": "set", "fields": {"note": "Bearer leaked-token"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]
        }),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "secret-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    drain(&mut store, 2);
    let telemetry = store.run_telemetry(run.run_id).unwrap();
    let mark = telemetry
        .nodes
        .iter()
        .find(|node| node.node_id == "mark")
        .unwrap();
    assert_eq!(mark.output_summary.as_deref(), Some("[redacted]"));
}

#[test]
fn templates_instantiate_and_export_import_roundtrip_rejects_secrets() {
    let database = Database::new();
    let mut store = database.open();
    let templates = reddington::workflow_resilience::templates();
    assert_eq!(templates.len(), 17);
    assert!(
        templates
            .iter()
            .any(|item| item.id == "web-research-data-table-crm")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "data-pipeline-code-transform-router")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "webhook-triage-smart-router")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "batch-item-classifier-summarizer-loop")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "pii-safe-abliterated-pipeline")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "document-vision-triage-pipeline")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "cached-smart-ai-pipeline")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "web-research-digest-agent")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "rag-qa-knowledge-compare-arena")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "smart-standard-abliterated-fallback-router")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "human-reviewed-ai-draft-publish")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "multi-agent-research-critique-crew")
    );
    assert!(
        templates
            .iter()
            .any(|item| item.id == "model-arena-standard-vs-abliterated")
    );
    let created = store
        .instantiate_template("hybrid-standard-abliterated-router")
        .unwrap();
    assert_eq!(created.workflow.workflow.schema_version, 12);
    assert!(
        created
            .workflow
            .workflow
            .nodes
            .iter()
            .any(|node| node.kind == reddington::model::NodeKind::Switch)
    );
    let pipeline = store
        .instantiate_template("resilient-subworkflow-pipeline")
        .unwrap();
    assert_eq!(pipeline.supporting.len(), 1);
    store
        .instantiate_template("autonomous-research-routine")
        .unwrap();

    let bundle = store
        .export_workflow(&created.workflow.workflow.id, None)
        .unwrap();
    let encoded = serde_json::to_string(&bundle).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(encoded.contains("api_key_env") || !encoded.contains("api_key"));
    let imported = store
        .import_workflow(ImportRequest {
            bundle: bundle.clone(),
            workflow_id: Some("imported-hybrid".into()),
        })
        .unwrap();
    assert_eq!(imported.workflow.id, "imported-hybrid");
    assert_eq!(
        imported.workflow.nodes.len(),
        created.workflow.workflow.nodes.len()
    );
    assert_eq!(
        imported.workflow.nodes[2]
            .retry
            .as_ref()
            .unwrap()
            .max_retries,
        1
    );

    let mut leaky = bundle;
    leaky.workflow.name = "sk-secret".into();
    assert!(
        store
            .import_workflow(ImportRequest {
                bundle: leaky,
                workflow_id: Some("leaky".into()),
            })
            .is_err()
    );
    let rejected: Result<WorkflowBundle, _> = serde_json::from_value(json!({
        "format": "reddington.workflow",
        "workflow": {
            "schema_version": 12,
            "id": "bad",
            "name": "Bad",
            "nodes": [{"id": "start", "kind": "manual"}],
            "edges": []
        },
        "api_key": "secret"
    }));
    assert!(rejected.is_err());

    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}
