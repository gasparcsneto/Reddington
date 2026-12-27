use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::agent_profiles::{AgentProfileDraft, AgentProfileUpdate};
use reddington::model::{Error, NodeKind, Publication, StartRun};
use reddington::model_providers::{Classification, Locality};
use reddington::permission::PermissionMode;
use reddington::ports::{ExecutionQueue, WorkflowStore};
use serde_json::json;

fn draft(id: &str) -> AgentProfileDraft {
    AgentProfileDraft {
        id: id.into(),
        name: "Studio writer".into(),
        harness: "local_llama".into(),
        provider_id: Some("llama-local".into()),
        fallback_provider_id: Some("llama-local".into()),
        routing_classification: Some(Classification::Standard),
        routing_locality: Some(Locality::Local),
        skill_ids: vec![],
        system_instructions: Some("Write clearly.".into()),
        permission_mode: PermissionMode::Auto,
        max_delegation_depth: 3,
        timeout_ms: 20_000,
        allowed_skills: vec![],
        allowed_tools: vec![],
        enabled: true,
    }
}

fn agent_workflow(id: &str, mode: Option<&str>, node_mode: Option<&str>) -> serde_json::Value {
    let mut workflow = json!({
        "schema_version": 8,
        "id": id,
        "name": "Agent modes",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "writer", "kind": "agent", "agent_id": "local-writer", "agent": {
                "profile_id": "local-writer",
                "prompt": "Write from the input.",
                "output_field": "reply"
            }},
            {"id": "reviewer", "kind": "agent", "agent_id": "local-reviewer", "agent": {
                "profile_id": "local-reviewer",
                "fallback_provider_id": "llama-local",
                "prompt": "Review the writer reply.",
                "output_field": "review"
            }}
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "writer", "to_port": "main"},
            {"from": "writer", "from_port": "main", "to": "reviewer", "to_port": "main"}
        ]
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
fn persists_profiles_and_routes_fallback_providers() {
    let database = Database::new();
    let mut store = database.open();
    let created = store
        .create_agent_profile(draft("studio-writer"), "local-operator", 1)
        .unwrap();
    assert_eq!(created.harness, "local_llama");
    let updated = store
        .update_agent_profile(
            "studio-writer",
            AgentProfileUpdate {
                expected_revision: 1,
                name: "Studio writer v2".into(),
                harness: "openai_compatible".into(),
                provider_id: Some("llama-local".into()),
                fallback_provider_id: Some("llama-local".into()),
                routing_classification: Some(Classification::Standard),
                routing_locality: Some(Locality::Local),
                skill_ids: vec![],
                system_instructions: Some("Stay brief.".into()),
                permission_mode: PermissionMode::Manual,
                max_delegation_depth: 2,
                timeout_ms: 12_000,
                allowed_skills: vec![],
                allowed_tools: vec![],
                enabled: true,
            },
            "local-operator",
            2,
        )
        .unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.permission_mode, PermissionMode::Manual);
    let listed = store.list_agent_profiles().unwrap();
    assert!(listed.iter().any(|profile| profile.id == "local-writer"));
    assert!(listed.iter().any(|profile| profile.id == "studio-writer"));
    let encoded = serde_json::to_string(&listed).unwrap();
    assert!(!encoded.contains("api_key"));
}

#[test]
fn agent_nodes_honor_four_permission_modes_and_plan_dry_run() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        agent_workflow("manual-agent", Some("manual"), None),
    );
    let run = submit(&mut store, "manual-agent");
    finish_start(&mut store);
    assert!(store.claim("agent", 3).unwrap().is_none());
    assert_eq!(
        store
            .run(run)
            .unwrap()
            .steps
            .iter()
            .find(|step| step.node_id == "writer")
            .unwrap()
            .state,
        "awaiting_approval"
    );
    let traces = store.delegation_traces(run).unwrap();
    assert!(
        traces
            .iter()
            .any(|trace| { trace.node_id == "writer" && trace.status == "awaiting_approval" })
    );
    store
        .approve_permission_gate(run, "writer", "local-operator", 4)
        .unwrap();
    store.authorize_agent_dispatch(run, "writer").unwrap();
    let claim = store.claim("agent", 5).unwrap().unwrap();
    assert_eq!(claim.node.kind, NodeKind::Agent);

    publish(&mut store, agent_workflow("auto-agent", Some("auto"), None));
    publish(
        &mut store,
        agent_workflow("full-agent", Some("full_access"), None),
    );
    for id in ["auto-agent", "full-agent"] {
        let run = submit(&mut store, id);
        finish_start(&mut store);
        store.authorize_agent_dispatch(run, "writer").unwrap();
        let claim = store.claim("agent", 3).unwrap().unwrap();
        assert_eq!(claim.node.kind, NodeKind::Agent);
        let workflow = store.revision(id, None).unwrap().workflow;
        let route = store
            .resolve_agent_route(&workflow, workflow.node("writer").unwrap())
            .unwrap();
        let reply = reddington::sqlite::SqliteStore::local_agent_reply(&route, &claim.input);
        let output = store
            .apply_agent_reply(&claim.node, claim.input.clone(), &route, &reply, false)
            .unwrap();
        store
            .record_delegation_trace(reddington::agent_profiles::TraceWrite {
                run_id: run,
                node_id: "writer",
                route: &route,
                status: "succeeded",
                depth: 1,
                duration_ms: Some(4),
                summary: Some(&reply),
                output: Some(&output),
                now: 4,
            })
            .unwrap();
        store.finish(&claim, &output, 4).unwrap();
        let traces = store.delegation_traces(run).unwrap();
        let writer = traces
            .iter()
            .find(|trace| trace.node_id == "writer")
            .unwrap();
        assert_eq!(writer.status, "succeeded");
        assert_eq!(writer.provider_id.as_deref(), Some("llama-local"));
        let encoded = serde_json::to_string(&traces).unwrap();
        assert!(!encoded.contains("api_key"));
    }

    publish(&mut store, agent_workflow("plan-agent", Some("plan"), None));
    let plan = store.plan_workflow("plan-agent", None).unwrap();
    assert!(plan.dry_run);
    let writer = plan.nodes.iter().find(|node| node.id == "writer").unwrap();
    assert_eq!(writer.agent_id.as_deref(), Some("local-writer"));
    assert_eq!(writer.provider_id.as_deref(), Some("llama-local"));
    assert_eq!(writer.harness.as_deref(), Some("local_llama"));
    assert!(writer.requires_approval);
    assert!(matches!(
        store.submit(
            StartRun {
                stop_after: None,
                workflow_id: "plan-agent".into(),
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
fn rejects_delegation_cycles_and_records_schema_migration() {
    let database = Database::new();
    let mut store = database.open();
    let mut workflow = agent_workflow("cycle-agent", Some("auto"), None);
    workflow["nodes"][2]["agent"]["profile_id"] = json!("local-writer");
    workflow["nodes"][2]["agent_id"] = json!("local-writer");
    assert!(
        store
            .publish(Publication {
                workflow: serde_json::from_value(workflow).unwrap(),
                expected_revision: None,
                version_note: None,
            })
            .is_err()
    );
    drop(store);
    let previous = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    previous
        .execute_batch(
            "DROP TABLE workflow_node_telemetry; DROP TABLE workflow_subworkflow_traces; DROP TABLE workflow_switch_traces; DROP TABLE mcp_connectors; DROP TABLE studio_skills; ALTER TABLE steps DROP COLUMN chosen_branch; DROP TABLE side_chat_messages; DROP TABLE side_chat_threads; DROP TABLE session_checkpoints; DROP TABLE workspace_routine_runs; DROP TABLE workspace_routines; DROP TABLE workspace_memory; DROP TABLE agent_delegation_traces; DROP TABLE agent_profile_events; DROP TABLE agent_profiles; PRAGMA user_version=27;",
        )
        .unwrap();
    drop(previous);
    let store = database.open();
    assert!(store.list_agent_profiles().unwrap().len() >= 2);
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}
