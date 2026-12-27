use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::model::{NodeKind, Publication, StartRun};
use reddington::permission::PermissionMode;
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::worker::PureExecutor;
use reddington::workflow_nodes::TriggerBinding;
use reddington::workspace_memory::{MemoryDraft, MemoryQuery};
use reddington::workspace_routines::RoutineDraft;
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

fn memory_workflow(id: &str, operation: &str, mode: Option<&str>) -> serde_json::Value {
    let mut memory = json!({
        "operation": operation,
        "namespace": "studio",
        "key": "note",
        "scope": "workspace"
    });
    if operation == "write" {
        memory["value"] = json!("remembered");
    }
    if operation == "search" {
        memory["query"] = json!("remembered");
        memory.as_object_mut().unwrap().remove("key");
    }
    let mut workflow = json!({
        "schema_version": 9,
        "id": id,
        "name": "Memory flow",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "store", "kind": "memory", "memory": memory}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}]
    });
    if let Some(mode) = mode {
        workflow["permission_mode"] = json!(mode);
    }
    workflow
}

fn agent_memory_workflow(id: &str, mode: &str) -> serde_json::Value {
    json!({
        "schema_version": 9,
        "id": id,
        "name": "Routine agents",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "store", "kind": "memory", "memory": {
                "operation": "write",
                "namespace": "studio",
                "key": "note",
                "value": "from-routine",
                "scope": "workspace"
            }},
            {"id": "writer", "kind": "agent", "agent_id": "local-writer", "agent": {
                "profile_id": "local-writer",
                "prompt": "Write from memory.",
                "output_field": "reply"
            }},
            {"id": "ask", "kind": "llm", "model": {
                "provider_id": "llama-local",
                "prompt": "Summarize the routine.",
                "output_field": "summary"
            }}
        ],
        "edges": [
            {"from": "start", "from_port": "main", "to": "store", "to_port": "main"},
            {"from": "store", "from_port": "main", "to": "writer", "to_port": "main"},
            {"from": "writer", "from_port": "main", "to": "ask", "to_port": "main"}
        ]
    })
}

fn drain(store: &mut reddington::sqlite::SqliteStore, now: i64) {
    for step in 0..16 {
        let Some(claim) = store.claim("workspace", now + step).unwrap() else {
            break;
        };
        match claim.node.kind {
            NodeKind::Memory => store.execute_memory_claim(&claim, now + step).unwrap(),
            NodeKind::Agent => {
                let route = store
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
                    .unwrap();
                let reply =
                    reddington::sqlite::SqliteStore::local_agent_reply(&route, &claim.input);
                let output = store
                    .apply_agent_reply(&claim.node, claim.input.clone(), &route, &reply, false)
                    .unwrap();
                store.finish(&claim, &output, now + step).unwrap();
            }
            NodeKind::Llm => store.finish(&claim, &claim.input, now + step).unwrap(),
            _ => {
                reddington::worker::finish_claim(store, &PureExecutor, &claim, || now + step)
                    .unwrap();
            }
        }
    }
}

#[test]
fn workspace_memory_crud_search_and_redacts_secrets() {
    let database = Database::new();
    let mut store = database.open();
    let created = store
        .upsert_workspace_memory(
            MemoryDraft {
                namespace: "studio".into(),
                key: "note".into(),
                value: json!("hello workspace"),
                tags: vec!["notes".into()],
                scope: "workspace".into(),
            },
            10,
        )
        .unwrap();
    assert_eq!(created.key, "note");
    let listed = store
        .list_workspace_memory(&MemoryQuery {
            query: Some("hello".into()),
            namespace: Some("studio".into()),
            tags: Some(vec!["notes".into()]),
            limit: Some(10),
            ..MemoryQuery::default()
        })
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert!(
        store
            .upsert_workspace_memory(
                MemoryDraft {
                    namespace: "studio".into(),
                    key: "secret".into(),
                    value: json!("sk-live-secret"),
                    tags: vec![],
                    scope: "workspace".into(),
                },
                11,
            )
            .is_err()
    );
    store.delete_workspace_memory(&created.id).unwrap();
    assert!(store.workspace_memory(&created.id).is_err());
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn memory_nodes_write_and_plan_without_mutating() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        memory_workflow("mem-write", "write", Some("full_access")),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "mem-write".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"source": "test"}).as_object().unwrap().clone(),
            },
            2,
        )
        .unwrap()
        .run_id;
    drain(&mut store, 2);
    let view = store.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(
        store
            .workspace_memory("workspace:studio:note")
            .unwrap()
            .value,
        json!("remembered")
    );

    publish(
        &mut store,
        memory_workflow("mem-plan", "write", Some("plan")),
    );
    let plan = store.plan_workflow("mem-plan", None).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.nodes[1].kind, NodeKind::Memory);
    assert!(
        store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "mem-plan".into(),
                    revision: None,
                    idempotency_key: None,
                    input: json!({}).as_object().unwrap().clone(),
                },
                3,
            )
            .is_err()
    );
    store
        .upsert_workspace_memory(
            MemoryDraft {
                namespace: "studio".into(),
                key: "note".into(),
                value: json!("remembered"),
                tags: vec![],
                scope: "workspace".into(),
            },
            4,
        )
        .unwrap();
    let before = store.workspace_memory("workspace:studio:note").unwrap();
    let preview = store
        .apply_memory_node(
            &WorkflowStore::revision(&store, "mem-plan", None)
                .unwrap()
                .workflow
                .node("store")
                .unwrap()
                .memory
                .clone()
                .unwrap(),
            json!({}).as_object().unwrap().clone(),
            5,
            true,
        )
        .unwrap();
    assert_eq!(preview["planned"], json!(true));
    assert_eq!(
        store
            .workspace_memory("workspace:studio:note")
            .unwrap()
            .value,
        before.value
    );
}

#[test]
fn autonomous_routines_execute_agent_and_llm_workflows_across_permission_modes() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, agent_memory_workflow("routine-auto", "auto"));
    publish(&mut store, agent_memory_workflow("routine-plan", "plan"));
    publish(
        &mut store,
        agent_memory_workflow("routine-full", "full_access"),
    );
    publish(
        &mut store,
        agent_memory_workflow("routine-manual", "manual"),
    );

    for (id, workflow_id, mode) in [
        ("auto-routine", "routine-auto", PermissionMode::Auto),
        ("full-routine", "routine-full", PermissionMode::FullAccess),
        ("manual-routine", "routine-manual", PermissionMode::Manual),
        ("plan-routine", "routine-plan", PermissionMode::Plan),
    ] {
        store
            .create_workspace_routine(
                RoutineDraft {
                    id: id.into(),
                    name: id.into(),
                    workflow_id: workflow_id.into(),
                    revision: None,
                    trigger: TriggerBinding::default(),
                    permission_mode: mode,
                    enabled: true,
                    input: json!({"text": "hello"}).as_object().unwrap().clone(),
                },
                20,
            )
            .unwrap();
    }

    let planned = store.plan_workspace_routine("plan-routine", 21).unwrap();
    assert!(planned.history.dry_run);
    assert!(
        planned
            .plan
            .unwrap()
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Agent)
    );
    assert!(store.workspace_memory("workspace:studio:note").is_err());

    let auto = store
        .run_workspace_routine("auto-routine", "manual", Default::default(), 22)
        .unwrap();
    let start = store.claim("workspace", 22).unwrap().unwrap();
    reddington::worker::finish_claim(&mut store, &PureExecutor, &start, || 22).unwrap();
    store
        .approve_permission_gate(auto.run_id.unwrap(), "store", "local-operator", 23)
        .unwrap();
    drain(&mut store, 24);
    store.refresh_routine_history(40).unwrap();
    let history = store
        .list_workspace_routine_runs("auto-routine", 10, 40)
        .unwrap();
    assert_eq!(history[0].trigger_source, "manual");
    assert_eq!(store.run(auto.run_id.unwrap()).unwrap().state, "succeeded");
    assert_eq!(
        store
            .workspace_memory("workspace:studio:note")
            .unwrap()
            .value,
        json!("from-routine")
    );

    let full = store
        .run_workspace_routine("full-routine", "manual", Default::default(), 50)
        .unwrap();
    drain(&mut store, 50);
    assert_eq!(store.run(full.run_id.unwrap()).unwrap().state, "succeeded");

    let manual = store
        .run_workspace_routine("manual-routine", "manual", Default::default(), 60)
        .unwrap();
    let start = store.claim("workspace", 60).unwrap().unwrap();
    reddington::worker::finish_claim(&mut store, &PureExecutor, &start, || 60).unwrap();
    assert!(store.claim("workspace", 61).unwrap().is_none());
    store
        .approve_permission_gate(manual.run_id.unwrap(), "store", "local-operator", 62)
        .unwrap();
    drain(&mut store, 63);
    store
        .approve_permission_gate(manual.run_id.unwrap(), "writer", "local-operator", 70)
        .unwrap();
    drain(&mut store, 71);
    store
        .approve_permission_gate(manual.run_id.unwrap(), "ask", "local-operator", 80)
        .unwrap();
    drain(&mut store, 81);
    assert_eq!(
        store.run(manual.run_id.unwrap()).unwrap().state,
        "succeeded"
    );

    let encoded = serde_json::to_string(&store.list_workspace_routines().unwrap()).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.contains("api_key="));
}

#[test]
fn schedule_and_webhook_triggers_validate_and_legacy_workflows_remain_valid() {
    let database = Database::new();
    let mut store = database.open();
    let legacy: reddington::model::Workflow = serde_json::from_value(json!({
        "schema_version": 8,
        "id": "legacy-agent",
        "name": "Legacy",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "writer", "kind": "agent", "agent": {
                "profile_id": "local-writer",
                "prompt": "Hello",
                "output_field": "reply"
            }}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "writer", "to_port": "main"}]
    }))
    .unwrap();
    store
        .publish(Publication {
            workflow: legacy,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    publish(
        &mut store,
        json!({
            "schema_version": 9,
            "id": "scheduled",
            "name": "Scheduled",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {
                    "trigger_type": "schedule",
                    "schedule": "@every 15m"
                }},
                {"id": "store", "kind": "memory", "memory": {
                    "operation": "read",
                    "namespace": "studio",
                    "key": "note"
                }}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}]
        }),
    );
    store
        .create_workspace_routine(
            RoutineDraft {
                id: "cron-routine".into(),
                name: "Cron".into(),
                workflow_id: "scheduled".into(),
                revision: None,
                trigger: TriggerBinding {
                    trigger_type: reddington::workflow_nodes::TriggerType::Schedule,
                    schedule: Some("@every 15m".into()),
                    path: None,
                    method: None,
                    secret_env: None,
                    response_mode: None,
                    options: None,
                },
                permission_mode: PermissionMode::Auto,
                enabled: true,
                input: Default::default(),
            },
            1_000,
        )
        .unwrap();
    let due = store.due_schedule_routines(1_000 + 15 * 60_000).unwrap();
    assert_eq!(due[0].id, "cron-routine");
}
