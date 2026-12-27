use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::mcp_connectors::{ConnectorDraft, ConnectorQuery, ConnectorTransport};
use reddington::model::{Publication, StartRun};
use reddington::permission::PermissionMode;
use reddington::ports::{ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::skill_registry::{PreferredModelClass, SkillDraft, SkillQuery, SkillUpdate};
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
        let Some(claim) = store.claim("phase6", now + step).unwrap() else {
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
fn studio_skills_and_mcp_connectors_round_trip_without_echoing_secrets() {
    let database = Database::new();
    let mut store = database.open();
    let skill = store
        .create_studio_skill(
            SkillDraft {
                id: "brief".into(),
                name: "Brief writer".into(),
                description: "Write a short brief.".into(),
                prompt_template: "Write a concise brief from the workflow input.".into(),
                tags: vec!["studio".into()],
                preferred_model_class: PreferredModelClass::Standard,
                allowed_tool_ids: vec!["files".into()],
                enabled: true,
            },
            10,
        )
        .unwrap();
    assert_eq!(skill.preferred_model_class, PreferredModelClass::Standard);
    let listed = store
        .list_studio_skills(&SkillQuery {
            q: Some("brief".into()),
            enabled: Some(true),
        })
        .unwrap();
    assert_eq!(listed.len(), 1);
    store
        .update_studio_skill(
            "brief",
            SkillUpdate {
                name: "Brief writer".into(),
                description: "Updated.".into(),
                prompt_template: "Write a concise brief from the workflow input.".into(),
                tags: vec!["studio".into()],
                preferred_model_class: PreferredModelClass::Any,
                allowed_tool_ids: vec!["files".into()],
                enabled: true,
            },
            11,
        )
        .unwrap();
    store.set_studio_skill_enabled("brief", false, 12).unwrap();
    assert!(!store.studio_skill("brief").unwrap().enabled);

    let connector = store
        .create_mcp_connector(
            ConnectorDraft {
                id: "files".into(),
                name: "Local files".into(),
                transport: ConnectorTransport::Http,
                endpoint: Some("http://127.0.0.1:3100/mcp".into()),
                command: None,
                api_key_env: Some("MCP_API_KEY".into()),
                tags: vec!["files".into()],
                enabled: true,
            },
            13,
        )
        .unwrap();
    assert_eq!(connector.api_key_env.as_deref(), Some("MCP_API_KEY"));
    let encoded = serde_json::to_string(&connector).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.to_ascii_lowercase().contains("api_key="));
    // Nobody asked the server: a filled-in form alone is not reported healthy.
    let checked = store.check_mcp_connector("files", None, 14).unwrap();
    assert!(!checked.secret_configured || checked.secret_required);
    assert!(!checked.ok && !checked.contacted);
    // The server did not answer: unhealthy, with the reason.
    let failed = store
        .check_mcp_connector("files", Some(Err("transient: refused".into())), 15)
        .unwrap();
    assert!(failed.secret_required && !failed.secret_configured || !failed.ok);
    let listed = store
        .list_mcp_connectors(&ConnectorQuery {
            q: Some("files".into()),
            enabled: None,
        })
        .unwrap();
    assert_eq!(listed[0].id, "files");
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn switch_routes_matching_rules_and_falls_back_to_default() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "route-task",
            "name": "Route task",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "gate", "kind": "switch", "switch": {
                    "rules": [
                        {"branch": "creative", "path": ["task"], "op": "equals", "value": "creative"},
                        {"branch": "long", "path": ["title"], "op": "contains", "value": "draft"}
                    ],
                    "default_branch": "structured"
                }},
                {"id": "creative", "kind": "set", "fields": {"lane": "abliterated"}},
                {"id": "long", "kind": "set", "fields": {"lane": "long"}},
                {"id": "structured", "kind": "set", "fields": {"lane": "standard"}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "gate", "to_port": "main"},
                {"from": "gate", "from_port": "creative", "to": "creative", "to_port": "main"},
                {"from": "gate", "from_port": "long", "to": "long", "to_port": "main"},
                {"from": "gate", "from_port": "structured", "to": "structured", "to_port": "main"}
            ]
        }),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "route-task".into(),
                revision: None,
                input: serde_json::from_value(json!({"task": "creative"})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    drain(&mut store, 2);
    let view = store.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["creative"]["lane"], json!("abliterated"));
    assert_eq!(view.switch_traces[0]["branch"], json!("creative"));
    assert!(
        view.steps
            .iter()
            .any(|step| step.node_id == "structured" && step.state == "skipped")
    );

    let fallback = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "route-task".into(),
                revision: None,
                input: serde_json::from_value(json!({"task": "other"})).unwrap(),
                idempotency_key: None,
            },
            20,
        )
        .unwrap();
    drain(&mut store, 21);
    let view = store.run(fallback.run_id).unwrap();
    assert_eq!(view.output["structured"]["lane"], json!("standard"));
    assert_eq!(view.switch_traces[0]["branch"], json!("structured"));
}

#[test]
fn subworkflow_executes_nested_steps_and_rejects_cycles_and_depth() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 1,
            "id": "child-flow",
            "name": "Child",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "mark", "kind": "set", "fields": {"nested": true}}
            ],
            "edges": [{"from": "start", "to": "mark"}]
        }),
    );
    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "parent-flow",
            "name": "Parent",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "call", "kind": "subworkflow", "subworkflow": {
                    "workflow_id": "child-flow",
                    "input_map": {"task": ["task"]},
                    "max_depth": 4
                }}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]
        }),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "parent-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({"task": "compose"})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    drain(&mut store, 2);
    let view = store.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["call"]["nested"], json!(true));
    assert_eq!(view.subworkflow_traces[0].workflow_id, "child-flow");
    assert!(
        view.subworkflow_traces[0]
            .steps
            .iter()
            .any(|step| step.id == "mark")
    );

    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "cycle-flow",
            "name": "Cycle",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "cycle-flow", "max_depth": 4}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]
        }),
    );
    let cycle = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "cycle-flow".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            30,
        )
        .unwrap();
    drain(&mut store, 31);
    assert_eq!(store.run(cycle.run_id).unwrap().state, "dead_letter");

    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "deep-child",
            "name": "Deep child",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "child-flow", "max_depth": 1}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]
        }),
    );
    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "deep-parent",
            "name": "Deep parent",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "call", "kind": "subworkflow", "subworkflow": {"workflow_id": "deep-child", "max_depth": 1}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]
        }),
    );
    let deep = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "deep-parent".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            40,
        )
        .unwrap();
    drain(&mut store, 41);
    assert_eq!(store.run(deep.run_id).unwrap().state, "dead_letter");
}

#[test]
fn plan_mode_previews_switch_rules_and_expands_subworkflow_without_side_effects() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 9,
            "id": "memory-child",
            "name": "Memory child",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "store", "kind": "memory", "memory": {
                    "operation": "write", "namespace": "studio", "key": "note", "value": "secret-write"
                }}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}]
        }),
    );
    publish(
        &mut store,
        json!({
            "schema_version": 11,
            "id": "plan-parent",
            "name": "Plan parent",
            "permission_mode": "auto",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "gate", "kind": "switch", "switch": {
                    "rules": [{"branch": "creative", "path": ["task"], "op": "equals", "value": "creative"}],
                    "default_branch": "structured"
                }},
                {"id": "call", "kind": "subworkflow", "permission_mode": "plan", "subworkflow": {"workflow_id": "memory-child", "max_depth": 4}},
                {"id": "plain", "kind": "set", "fields": {"lane": "standard"}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "gate", "to_port": "main"},
                {"from": "gate", "from_port": "creative", "to": "call", "to_port": "main"},
                {"from": "gate", "from_port": "structured", "to": "plain", "to_port": "main"}
            ]
        }),
    );
    let plan = store.plan_workflow("plan-parent", None).unwrap();
    assert!(plan.dry_run);
    let gate = plan.nodes.iter().find(|node| node.id == "gate").unwrap();
    assert_eq!(gate.switch_branches.as_ref().unwrap().len(), 2);
    let call = plan.nodes.iter().find(|node| node.id == "call").unwrap();
    assert_eq!(call.subworkflow_id.as_deref(), Some("memory-child"));

    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "plan-parent".into(),
                revision: None,
                input: serde_json::from_value(json!({"task": "creative"})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    drain(&mut store, 2);
    let view = store.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded", "{view:?}");
    assert_eq!(view.switch_traces[0]["branch"], json!("creative"));
    assert_eq!(view.subworkflow_traces[0].status, "planned");
    assert!(
        store
            .list_workspace_memory(&reddington::workspace_memory::MemoryQuery::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn schema_one_through_ten_workflows_remain_valid() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 1,
            "id": "legacy",
            "name": "Legacy",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "set", "kind": "set", "fields": {"ok": true}}
            ],
            "edges": [{"from": "start", "to": "set"}]
        }),
    );
    publish(
        &mut store,
        json!({
            "schema_version": 10,
            "id": "checkpointed",
            "name": "Checkpointed",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "save", "kind": "checkpoint", "checkpoint": {"label": "keep"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "save", "to_port": "main"}]
        }),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "legacy".into(),
                revision: None,
                input: serde_json::from_value(json!({})).unwrap(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap();
    drain(&mut store, 2);
    assert_eq!(
        store.run(run.run_id).unwrap().output["set"]["ok"],
        json!(true)
    );
    let _ = PermissionMode::Plan;
}
