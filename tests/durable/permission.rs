use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::model::{Error, NodeKind, Publication, StartRun};
use reddington::permission::{ActionClass, PermissionMode, PermissionModeUpdate};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use serde_json::json;

fn llm_workflow(id: &str, mode: Option<&str>, node_mode: Option<&str>) -> serde_json::Value {
    let mut workflow = json!({
        "schema_version": 7,
        "id": id,
        "name": "Permission modes",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "ask", "kind": "llm", "model": {
                "provider_id": "llama-local",
                "prompt": "Summarize the input.",
                "output_field": "reply"
            }}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]
    });
    if let Some(mode) = mode {
        workflow["permission_mode"] = json!(mode);
    }
    if let Some(mode) = node_mode {
        workflow["nodes"][1]["permission_mode"] = json!(mode);
    }
    workflow
}

fn publish(store: &mut reddington::sqlite::SqliteStore, workflow: serde_json::Value) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn submit(store: &mut reddington::sqlite::SqliteStore, id: &str) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: id.into(),
                revision: None,
                idempotency_key: None,
                input: json!({"text": "hello"}).as_object().unwrap().clone(),
            },
            2,
        )
        .unwrap()
        .run_id
}

fn finish_start(store: &mut reddington::sqlite::SqliteStore) {
    let start = store.claim("manual", 2).unwrap().unwrap();
    store.finish(&start, &start.input, 2).unwrap();
}

#[test]
fn legacy_workflows_default_to_auto_and_keep_llm_dispatch() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, llm_workflow("legacy-auto", None, None));
    let saved = store.revision("legacy-auto", None).unwrap();
    assert!(saved.workflow.permission_mode.is_none());
    assert_eq!(
        store
            .permission_mode("legacy-auto")
            .unwrap()
            .permission_mode,
        PermissionMode::Auto
    );
    let run = submit(&mut store, "legacy-auto");
    finish_start(&mut store);
    let claim = store.claim("model", 3).unwrap().unwrap();
    assert_eq!(claim.node.kind, NodeKind::Llm);
    store.authorize_llm_dispatch(run, "ask").unwrap();
}

#[test]
fn manual_mode_requires_approval_before_llm_dispatch() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, llm_workflow("manual-llm", Some("manual"), None));
    let run = submit(&mut store, "manual-llm");
    finish_start(&mut store);
    assert!(store.claim("model", 3).unwrap().is_none());
    let view = store.run(run).unwrap();
    assert_eq!(
        view.steps
            .iter()
            .find(|step| step.node_id == "ask")
            .unwrap()
            .state,
        "awaiting_approval"
    );
    let gates = store.permission_gates(run).unwrap();
    assert_eq!(gates[0].mode, PermissionMode::Manual);
    assert_eq!(gates[0].action_class, ActionClass::External);
    assert!(matches!(
        store.authorize_llm_dispatch(run, "ask"),
        Err(Error::Forbidden)
    ));
    store
        .approve_permission_gate(run, "ask", "local-operator", 4)
        .unwrap();
    store.authorize_llm_dispatch(run, "ask").unwrap();
    let claim = store.claim("model", 5).unwrap().unwrap();
    assert_eq!(claim.node.id, "ask");
}

#[test]
fn auto_and_full_access_dispatch_llm_without_interactive_approval() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, llm_workflow("auto-llm", Some("auto"), None));
    publish(
        &mut store,
        llm_workflow("full-llm", Some("full_access"), None),
    );
    for id in ["auto-llm", "full-llm"] {
        let run = submit(&mut store, id);
        finish_start(&mut store);
        store.authorize_llm_dispatch(run, "ask").unwrap();
        let claim = store.claim("model", 3).unwrap().unwrap();
        assert_eq!(claim.node.kind, NodeKind::Llm);
        store.finish(&claim, &claim.input, 4).unwrap();
    }
}

#[test]
fn plan_mode_returns_a_dry_run_and_refuses_execution() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, llm_workflow("plan-llm", Some("plan"), None));
    let plan = store.plan_workflow("plan-llm", None).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.permission_mode, PermissionMode::Plan);
    assert_eq!(plan.nodes[1].provider_id.as_deref(), Some("llama-local"));
    assert!(plan.nodes[1].requires_approval);
    let encoded = serde_json::to_string(&plan).unwrap();
    assert!(!encoded.contains("api_key"));
    assert!(matches!(
        store.submit(
            StartRun {
                stop_after: None,
                workflow_id: "plan-llm".into(),
                revision: None,
                idempotency_key: None,
                input: Default::default(),
            },
            2,
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn per_node_override_can_require_approval_inside_auto_workflow() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        llm_workflow("override-llm", Some("auto"), Some("manual")),
    );
    let run = submit(&mut store, "override-llm");
    finish_start(&mut store);
    assert!(store.claim("model", 3).unwrap().is_none());
    assert_eq!(
        store
            .run(run)
            .unwrap()
            .steps
            .iter()
            .find(|step| step.node_id == "ask")
            .unwrap()
            .state,
        "awaiting_approval"
    );
}

#[test]
fn permission_mode_endpoint_publishes_a_new_revision() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, llm_workflow("mode-switch", Some("auto"), None));
    let updated = store
        .update_permission_mode(
            "mode-switch",
            PermissionModeUpdate {
                permission_mode: PermissionMode::Plan,
                expected_revision: 1,
            },
            "local-operator",
            9,
        )
        .unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.permission_mode, PermissionMode::Plan);
    let catalog = store.navigator_catalog().unwrap();
    assert_eq!(catalog.providers[0].id, "llama-local");
    assert!(catalog.agents.iter().any(|agent| agent.id == "local"));
    assert!(
        catalog
            .workflows
            .iter()
            .any(|workflow| workflow.id == "mode-switch")
    );
    let encoded = serde_json::to_string(&catalog).unwrap();
    assert!(!encoded.contains("sk-"));
}

#[test]
fn migrates_schema_26_by_adding_permission_gates() {
    let database = Database::new();
    let store = database.open();
    drop(store);
    let previous = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    previous
        .execute_batch("DROP TABLE workflow_node_telemetry; DROP TABLE workflow_subworkflow_traces; DROP TABLE workflow_switch_traces; DROP TABLE mcp_connectors; DROP TABLE studio_skills; ALTER TABLE steps DROP COLUMN chosen_branch; DROP TABLE side_chat_messages; DROP TABLE side_chat_threads; DROP TABLE session_checkpoints; DROP TABLE workspace_routine_runs; DROP TABLE workspace_routines; DROP TABLE workspace_memory; DROP TABLE agent_delegation_traces; DROP TABLE agent_profile_events; DROP TABLE agent_profiles; DROP TABLE workflow_permission_gates; PRAGMA user_version=26;")
        .unwrap();
    drop(previous);
    let store = database.open();
    assert!(store.navigator_catalog().is_ok());
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}
