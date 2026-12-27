use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::agent_profiles::AgentProfileDraft;
use reddington::model::{NodeKind, Publication, StartRun};
use reddington::model_providers::{Classification, Locality, ProviderDraft, ProviderKind};
use reddington::permission::PermissionMode;
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::session_checkpoints::{
    ChatCheckpointDraft, CheckpointDraft, CheckpointQuery, TeleportRequest,
};
use reddington::side_chat::{
    PromoteTarget, SideChatMessageDraft, SideChatPromote, SideChatQuery, SideChatThreadDraft,
};
use reddington::worker::PureExecutor;
use reddington::workspace_memory::MemoryQuery;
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

fn checkpoint_workflow(id: &str, mode: Option<&str>, action: &str) -> serde_json::Value {
    let mut checkpoint = json!({ "label": "mid-session", "action": action });
    if action == "handoff" {
        checkpoint["target_classification"] = json!("abliterated");
        checkpoint["target_locality"] = json!("local");
    }
    let mut workflow = json!({
        "schema_version": 10,
        "id": id,
        "name": "Checkpoint flow",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "save", "kind": "checkpoint", "checkpoint": checkpoint}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "save", "to_port": "main"}]
    });
    if let Some(mode) = mode {
        workflow["permission_mode"] = json!(mode);
    }
    workflow
}

fn seed_targets(store: &mut reddington::sqlite::SqliteStore) {
    store
        .create_model_provider(
            ProviderDraft {
                id: "openrouter".into(),
                name: "OpenRouter".into(),
                kind: ProviderKind::OpenaiCompatible,
                classification: Classification::Standard,
                locality: Locality::Cloud,
                model_id: "openai/gpt-4o-mini".into(),
                base_url: Some("https://openrouter.ai/api/v1".into()),
                context_window: Some(128_000),
                api_key_env: Some("OPENROUTER_API_KEY".into()),
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            1,
        )
        .unwrap();
    store
        .create_model_provider(
            ProviderDraft {
                id: "ollama".into(),
                name: "Local Ollama".into(),
                kind: ProviderKind::OpenaiCompatible,
                classification: Classification::Abliterated,
                locality: Locality::Local,
                model_id: "llama3.2".into(),
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                context_window: Some(8192),
                api_key_env: None,
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            2,
        )
        .unwrap();
    store
        .create_agent_profile(
            AgentProfileDraft {
                id: "cloud-researcher".into(),
                name: "Cloud researcher".into(),
                harness: "openai_compatible".into(),
                provider_id: Some("openrouter".into()),
                fallback_provider_id: None,
                routing_classification: Some(Classification::Standard),
                routing_locality: Some(Locality::Cloud),
                skill_ids: vec![],
                system_instructions: None,
                permission_mode: PermissionMode::Manual,
                max_delegation_depth: 3,
                timeout_ms: 40_000,
                allowed_skills: vec![],
                allowed_tools: vec![],
                enabled: true,
            },
            "local-operator",
            3,
        )
        .unwrap();
}

fn drain(store: &mut reddington::sqlite::SqliteStore, now: i64) {
    for step in 0..16 {
        let Some(claim) = store.claim("session", now + step).unwrap() else {
            break;
        };
        match claim.node.kind {
            NodeKind::Checkpoint => store.execute_checkpoint_claim(&claim, now + step).unwrap(),
            NodeKind::Memory => store.execute_memory_claim(&claim, now + step).unwrap(),
            _ => {
                reddington::worker::finish_claim(store, &PureExecutor, &claim, || now + step)
                    .unwrap();
            }
        }
    }
}

#[test]
fn checkpoints_persist_teleport_and_roundtrip_redacted_bundles() {
    let database = Database::new();
    let mut store = database.open();
    seed_targets(&mut store);
    let created = store
        .create_session_checkpoint(
            CheckpointDraft {
                label: "cloud pause".into(),
                workflow_id: Some("pause".into()),
                workflow_revision: Some(1),
                run_id: None,
                active_node_id: Some("save".into()),
                paused_node_id: Some("save".into()),
                agent_profile_id: Some("cloud-researcher".into()),
                provider_id: Some("openrouter".into()),
                classification: None,
                locality: None,
                permission_mode: Some(PermissionMode::Manual),
                state: Some(json!({"prompt": "keep going", "note": "safe"})),
                variables: Some(json!({"step": 2})),
                memory_keys: Some(vec!["workspace:studio:note".into()]),
                chat_summary: Some("Paused after the cloud model.".into()),
                parent_checkpoint_id: None,
            },
            10,
        )
        .unwrap();
    assert_eq!(created.provider_id.as_deref(), Some("openrouter"));
    assert_eq!(
        created.classification,
        Some(reddington::model_providers::Classification::Standard)
    );
    assert_eq!(
        created.locality,
        Some(reddington::model_providers::Locality::Cloud)
    );
    assert_eq!(created.permission_mode, PermissionMode::Manual);

    let teleported = store
        .teleport_checkpoint(
            &created.id,
            TeleportRequest {
                provider_id: Some("ollama".into()),
                agent_profile_id: Some("local-writer".into()),
                classification: None,
                locality: None,
                label: Some("local resume".into()),
                resume: Some(false),
            },
            11,
        )
        .unwrap();
    assert_eq!(
        teleported.checkpoint.parent_checkpoint_id.as_deref(),
        Some(created.id.as_str())
    );
    assert_eq!(teleported.checkpoint.provider_id.as_deref(), Some("ollama"));
    assert_eq!(
        teleported.checkpoint.agent_profile_id.as_deref(),
        Some("local-writer")
    );
    assert_eq!(
        teleported.checkpoint.permission_mode,
        PermissionMode::Manual
    );
    assert_eq!(teleported.checkpoint.state["prompt"], json!("keep going"));

    let bundle = store.export_checkpoint(&teleported.checkpoint.id).unwrap();
    let encoded = serde_json::to_string(&bundle).unwrap();
    assert!(encoded.contains("reddington.teleport"));
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.to_ascii_lowercase().contains("api_key="));
    if let Some(provider) = &bundle.provider {
        assert!(provider.api_key_env.as_deref().is_none_or(|name| {
            name.chars()
                .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
        }));
    }
    let imported = store.import_checkpoint(bundle, 12).unwrap();
    assert_ne!(imported.id, teleported.checkpoint.id);
    assert_eq!(imported.label, "local resume");
    assert_eq!(imported.provider_id.as_deref(), Some("ollama"));
    assert_eq!(imported.state["note"], json!("safe"));

    let listed = store
        .list_session_checkpoints(&CheckpointQuery {
            query: Some("local".into()),
            ..CheckpointQuery::default()
        })
        .unwrap();
    assert!(listed.iter().any(|item| item.id == imported.id));

    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn checkpoint_nodes_save_and_plan_without_mutating() {
    let database = Database::new();
    let mut store = database.open();
    seed_targets(&mut store);
    publish(
        &mut store,
        checkpoint_workflow("ckpt-save", Some("full_access"), "save"),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "ckpt-save".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"prompt": "save here"}).as_object().unwrap().clone(),
            },
            2,
        )
        .unwrap()
        .run_id;
    drain(&mut store, 3);
    let finished = store.run(run).unwrap();
    assert_eq!(finished.state, "succeeded");
    let saved = store
        .list_session_checkpoints(&CheckpointQuery::default())
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].label, "mid-session");
    assert_eq!(saved[0].run_id, Some(run));

    publish(
        &mut store,
        checkpoint_workflow("ckpt-plan", Some("plan"), "handoff"),
    );
    let plan = store.plan_workflow("ckpt-plan", None).unwrap();
    assert!(plan.dry_run);
    assert_eq!(plan.nodes[1].kind, NodeKind::Checkpoint);
    assert!(
        store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "ckpt-plan".into(),
                    revision: None,
                    idempotency_key: None,
                    input: json!({"prompt": "preview"}).as_object().unwrap().clone(),
                },
                20,
            )
            .is_err()
    );

    let mut preview_workflow = checkpoint_workflow("ckpt-preview", Some("full_access"), "handoff");
    preview_workflow["nodes"][1]["permission_mode"] = json!("plan");
    publish(&mut store, preview_workflow);
    let preview_run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "ckpt-preview".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"prompt": "preview"}).as_object().unwrap().clone(),
            },
            21,
        )
        .unwrap()
        .run_id;
    drain(&mut store, 22);
    let preview = store.run(preview_run).unwrap();
    assert_eq!(preview.state, "succeeded");
    assert_eq!(preview.output["save"]["planned"], json!(true));
    assert_eq!(preview.output["save"]["checkpoint_saved"], json!(false));
    let after = store
        .list_session_checkpoints(&CheckpointQuery::default())
        .unwrap();
    assert_eq!(after.len(), 1);
}

#[test]
fn side_chat_stays_isolated_and_promotes_to_memory() {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        checkpoint_workflow("ckpt-chat", Some("full_access"), "save"),
    );
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "ckpt-chat".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"prompt": "main thread"})
                    .as_object()
                    .unwrap()
                    .clone(),
            },
            2,
        )
        .unwrap()
        .run_id;
    drain(&mut store, 3);
    let before = store.run(run).unwrap();

    let thread = store
        .create_side_chat_thread(
            SideChatThreadDraft {
                title: "Explore later".into(),
                workflow_id: Some("ckpt-chat".into()),
                session_id: Some("studio".into()),
            },
            30,
        )
        .unwrap();
    let turn = store
        .post_side_chat_message(
            &thread.id,
            SideChatMessageDraft {
                content: "What if we used a local model?".into(),
                role: "user".into(),
                provider_id: None,
            },
            // The answer is whatever the model said; the store never writes one itself.
            "The data would stay on this machine.",
            "llama-local",
            31,
        )
        .unwrap();
    assert_eq!(
        turn.assistant.content,
        "The data would stay on this machine."
    );
    assert_eq!(turn.provider_id, "llama-local");
    assert!(turn.assistant.created_at > turn.user.created_at);
    let after = store.run(run).unwrap();
    assert_eq!(after.output, before.output);
    assert_eq!(after.input, before.input);

    let promoted = store
        .promote_side_chat(
            &thread.id,
            SideChatPromote {
                target: PromoteTarget::Memory,
                namespace: Some("studio".into()),
                key: Some("side-note".into()),
                message_id: Some(turn.assistant.id.clone()),
            },
            32,
        )
        .unwrap();
    assert_eq!(
        promoted.memory_id.as_deref(),
        Some("workspace:studio:side-note")
    );
    let memory = store
        .list_workspace_memory(&MemoryQuery {
            namespace: Some("studio".into()),
            key: Some("side-note".into()),
            ..MemoryQuery::default()
        })
        .unwrap();
    assert_eq!(memory.len(), 1);

    let main = store
        .promote_side_chat(
            &thread.id,
            SideChatPromote {
                target: PromoteTarget::Main,
                namespace: None,
                key: None,
                message_id: Some(turn.user.id),
            },
            33,
        )
        .unwrap();
    assert_eq!(main.content, "What if we used a local model?");
    assert!(
        store
            .list_side_chat_threads(&SideChatQuery {
                workflow_id: Some("ckpt-chat".into()),
                ..SideChatQuery::default()
            })
            .unwrap()
            .iter()
            .any(|item| item.id == thread.id)
    );

    let chat = store
        .checkpoint_from_chat(
            ChatCheckpointDraft {
                label: "chat pause".into(),
                workflow_id: Some("ckpt-chat".into()),
                session_id: Some("studio".into()),
                chat_summary: Some("Paused from chat.".into()),
                prompt: Some("continue later".into()),
                provider_id: Some("llama-local".into()),
                agent_profile_id: Some("local-writer".into()),
                permission_mode: Some(PermissionMode::Auto),
            },
            34,
        )
        .unwrap();
    assert_eq!(chat.chat_summary.as_deref(), Some("Paused from chat."));
}
