use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::approvals_inbox::ApprovalQuery;
use reddington::model::{Publication, StartRun};
use reddington::permission::PermissionMode;
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::run_events::live_type;
use reddington::studio_workspaces::WorkspaceDraft;
use reddington::worker::PureExecutor;
use reddington::workspace_memory::{MemoryDraft, MemoryQuery};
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

fn memory_workflow(id: &str, mode: &str, on_error: Option<&str>) -> serde_json::Value {
    let mut store = json!({
        "id": "store",
        "kind": "memory",
        "memory": {
            "operation": "write",
            "namespace": "studio",
            "key": "note",
            "value": "remembered",
            "scope": "workspace"
        }
    });
    if let Some(on_error) = on_error {
        store["on_error"] = json!(on_error);
    }
    json!({
        "schema_version": 12,
        "id": id,
        "name": "Approval memory",
        "permission_mode": mode,
        "nodes": [
            {"id": "start", "kind": "manual"},
            store
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "store", "to_port": "main"}]
    })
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
    let start = store.claim("phase8", 2).unwrap().unwrap();
    store.finish(&start, &start.input, 2).unwrap();
}

fn drain_memory(store: &mut reddington::sqlite::SqliteStore, now: i64) {
    if let Some(claim) = store.claim("phase8", now).unwrap() {
        store.execute_memory_claim(&claim, now).unwrap();
    }
}

#[test]
fn default_workspace_keeps_existing_resources_visible() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "legacy-flow",
            "name": "Legacy",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "mark", "kind": "set", "fields": {"ok": true}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]
        }),
    );
    store
        .upsert_workspace_memory(
            MemoryDraft {
                namespace: "studio".into(),
                key: "note".into(),
                value: json!("hello"),
                tags: vec![],
                scope: "workspace".into(),
            },
            10,
        )
        .unwrap();
    let workspaces = store.list_studio_workspaces().unwrap();
    assert_eq!(workspaces[0].id, "default");
    assert_eq!(
        store.workflows_in_workspace("default").unwrap()[0].id,
        "legacy-flow"
    );
    assert_eq!(
        store
            .list_workspace_memory(&MemoryQuery {
                limit: Some(10),
                ..MemoryQuery::default()
            })
            .unwrap()[0]
            .id,
        "workspace:studio:note"
    );
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn workspaces_isolate_workflows_and_memory() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_studio_workspace(
            WorkspaceDraft {
                id: "research".into(),
                name: "Research".into(),
                description: "Isolated room".into(),
                default_permission_mode: PermissionMode::Manual,
                default_provider_id: None,
                default_agent_id: None,
            },
            4,
        )
        .unwrap();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "room-flow",
            "name": "Room flow",
            "nodes": [{"id": "start", "kind": "manual"}],
            "edges": []
        }),
    );
    store
        .assign_workflow_workspace("room-flow", "research")
        .unwrap();
    store
        .upsert_workspace_memory_in(
            MemoryDraft {
                namespace: "studio".into(),
                key: "note".into(),
                value: json!("room"),
                tags: vec![],
                scope: "workspace".into(),
            },
            "research",
            11,
        )
        .unwrap();
    assert!(store.workflows_in_workspace("default").unwrap().is_empty());
    assert_eq!(
        store.workflows_in_workspace("research").unwrap()[0].id,
        "room-flow"
    );
    assert!(
        store
            .list_workspace_memory(&MemoryQuery {
                workspace_id: Some("default".into()),
                limit: Some(10),
                ..MemoryQuery::default()
            })
            .unwrap()
            .is_empty()
    );
    let room = store
        .list_workspace_memory(&MemoryQuery {
            workspace_id: Some("research".into()),
            limit: Some(10),
            ..MemoryQuery::default()
        })
        .unwrap();
    assert_eq!(room[0].id, "ws:research:workspace:studio:note");
}

#[test]
fn live_events_redact_secrets_and_map_approval_gates() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, memory_workflow("gate-flow", "manual", None));
    let run = submit(&mut store, "gate-flow");
    finish_start(&mut store);
    let events = store.live_run_events(run, 0, 50).unwrap();
    assert!(events.iter().any(|event| event.event_type == "run_started"));
    assert!(events.iter().any(
        |event| event.event_type == "approval_required" && event.status == "awaiting_approval"
    ));
    let encoded = serde_json::to_string(&events).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.contains("Bearer "));
    assert_eq!(live_type("step.claimed"), "node_started");
    let pending = store
        .list_approvals(&ApprovalQuery {
            state: Some("pending".into()),
            workspace_id: Some("default".into()),
            limit: Some(10),
        })
        .unwrap();
    assert_eq!(pending[0].node_id, "store");
    assert_eq!(pending[0].permission_mode, PermissionMode::Manual);
}

#[test]
fn inbox_approve_resumes_manual_and_auto_gates() {
    for mode in ["manual", "auto"] {
        let database = Database::new();
        let mut store = database.open();
        let id = format!("approve-{mode}");
        publish(&mut store, memory_workflow(&id, mode, None));
        let run = submit(&mut store, &id);
        finish_start(&mut store);
        assert!(
            store
                .run(run)
                .unwrap()
                .steps
                .iter()
                .any(|step| step.node_id == "store" && step.state == "awaiting_approval")
        );
        store
            .approve_inbox_gate(run, "store", "operator", Some("ship it".into()), 5)
            .unwrap();
        drain_memory(&mut store, 6);
        assert_eq!(store.run(run).unwrap().state, "succeeded");
        let recent = store
            .list_approvals(&ApprovalQuery {
                state: Some("approved".into()),
                workspace_id: Some("default".into()),
                limit: Some(10),
            })
            .unwrap();
        assert_eq!(recent[0].reviewer_note.as_deref(), Some("ship it"));
    }
}

#[test]
fn inbox_deny_halts_or_routes_on_error() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, memory_workflow("deny-fail", "manual", None));
    let run = submit(&mut store, "deny-fail");
    finish_start(&mut store);
    store
        .deny_permission_gate(run, "store", "operator", Some("no".into()), 5)
        .unwrap();
    assert_eq!(store.run(run).unwrap().state, "dead_letter");

    publish(
        &mut store,
        memory_workflow("deny-continue", "auto", Some("continue")),
    );
    let continued = submit(&mut store, "deny-continue");
    finish_start(&mut store);
    store
        .deny_permission_gate(continued, "store", "operator", None, 8)
        .unwrap();
    assert_eq!(store.run(continued).unwrap().state, "succeeded");
}

#[test]
fn retry_events_surface_as_node_retried() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        json!({
            "schema_version": 12,
            "id": "retry-live",
            "name": "Retry live",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "mark", "kind": "set", "fields": {"ok": true}, "retry": {"max_retries": 1, "backoff_ms": 10}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "mark", "to_port": "main"}]
        }),
    );
    let run = submit(&mut store, "retry-live");
    finish_start(&mut store);
    let claim = store.claim("phase8", 3).unwrap().unwrap();
    store
        .fail(&claim, reddington::ports::Failure::Transient, 3)
        .unwrap();
    let events = store.live_run_events(run, 0, 50).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.event_type == "node_retried")
    );
    // The retry's event, and no other, says when the step is due again.
    let backoff = store
        .revision("retry-live", None)
        .unwrap()
        .workflow
        .node("mark")
        .and_then(|node| node.retry.as_ref().map(|retry| retry.backoff_ms))
        .unwrap();
    for event in &events {
        let due = (event.event_type == "node_retried").then_some(event.time_ms + backoff);
        assert_eq!(event.wake_ms, due, "{}", event.kind);
    }
    let _ = PureExecutor;
}
