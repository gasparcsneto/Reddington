use super::{CURRENT_SCHEMA_VERSION, Database};
use reddington::model::{Error, Publication, StartRun};
use reddington::model_providers::{
    Classification, Locality, ProviderDraft, ProviderKind, ProviderUpdate,
};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::workflow_model::{apply_reply, prepare};
use serde_json::json;

fn draft(id: &str) -> ProviderDraft {
    ProviderDraft {
        id: id.into(),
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
    }
}

fn cloud() -> ProviderDraft {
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
    }
}

#[test]
fn registry_seeds_local_llama_and_round_trips_providers_without_secrets() {
    let database = Database::new();
    let mut store = database.open();
    let listed = store.list_model_providers().unwrap();
    assert_eq!(listed[0].id, "llama-local");
    assert!(listed[0].builtin);
    assert_eq!(listed[0].kind, ProviderKind::LlamaLocal);

    let created = store
        .create_model_provider(draft("ollama"), "local-operator", 10)
        .unwrap();
    assert_eq!(created.classification, Classification::Abliterated);
    assert_eq!(created.locality, Locality::Local);
    assert!(!created.secret_required);
    let encoded = serde_json::to_value(&created).unwrap();
    assert!(encoded.get("api_key").is_none());
    assert!(encoded.get("secret").is_none());

    let cloud = store
        .create_model_provider(cloud(), "local-operator", 11)
        .unwrap();
    assert!(cloud.secret_required);
    assert_eq!(cloud.api_key_env.as_deref(), Some("OPENROUTER_API_KEY"));
    let encoded = serde_json::to_string(&cloud).unwrap();
    assert!(!encoded.contains("sk-"));
    assert!(!encoded.to_ascii_lowercase().contains("bearer "));

    let updated = store
        .update_model_provider(
            "ollama",
            ProviderUpdate {
                expected_revision: 1,
                name: "Studio Ollama".into(),
                kind: ProviderKind::OpenaiCompatible,
                classification: Classification::Abliterated,
                locality: Locality::Local,
                model_id: "dolphin".into(),
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                context_window: Some(4096),
                api_key_env: None,
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            12,
        )
        .unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.model_id, "dolphin");

    store
        .delete_model_provider("openrouter", "local-operator", 13)
        .unwrap();
    assert!(matches!(
        store.model_provider("openrouter"),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.delete_model_provider("llama-local", "local-operator", 14),
        Err(Error::Invalid(_))
    ));

    drop(store);
    let reopened = database.open();
    assert_eq!(
        reopened.model_provider("ollama").unwrap().name,
        "Studio Ollama"
    );
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}

#[test]
fn check_reports_missing_secret_without_echoing_values() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_model_provider(cloud(), "local-operator", 1)
        .unwrap();
    unsafe { std::env::remove_var("OPENROUTER_API_KEY") };
    let missing = store.check_model_provider("openrouter").unwrap();
    assert!(!missing.ok);
    assert!(missing.secret_required);
    assert!(!missing.secret_configured);
    assert!(
        missing
            .issues
            .iter()
            .any(|issue| issue.contains("OPENROUTER_API_KEY"))
    );
    let encoded = serde_json::to_string(&missing).unwrap();
    assert!(!encoded.contains("sk-"));

    unsafe { std::env::set_var("OPENROUTER_API_KEY", "sk-test-secret-value") };
    let ready = store.check_model_provider("openrouter").unwrap();
    assert!(ready.ok);
    assert!(ready.secret_configured);
    let encoded = serde_json::to_string(&store.model_provider("openrouter").unwrap()).unwrap();
    assert!(!encoded.contains("sk-test-secret-value"));
    unsafe { std::env::remove_var("OPENROUTER_API_KEY") };
}

#[test]
fn llm_workflow_validates_serializes_and_binds_a_registered_provider() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_model_provider(draft("ollama"), "local-operator", 1)
        .unwrap();
    let workflow = json!({
        "schema_version": 7,
        "id": "ask-model",
        "name": "Ask a model",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "ask", "kind": "llm", "model": {
                "provider_id": "ollama",
                "prompt": "Summarize the input.",
                "output_field": "reply"
            }}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]
    });
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow.clone()).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let saved = store.revision("ask-model", None).unwrap();
    let encoded = serde_json::to_value(&saved.workflow).unwrap();
    assert_eq!(encoded["nodes"][1]["kind"], "llm");
    assert_eq!(encoded["nodes"][1]["model"]["provider_id"], "ollama");
    assert!(encoded["nodes"][1]["model"].get("api_key").is_none());

    let mut missing = workflow.clone();
    missing["nodes"][1]["model"]["provider_id"] = json!("missing");
    assert!(
        store
            .publish(Publication {
                workflow: serde_json::from_value(missing).unwrap(),
                expected_revision: Some(1),
                version_note: None,
            })
            .is_err()
    );

    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "ask-model".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"text": "hello"}).as_object().unwrap().clone(),
            },
            2,
        )
        .unwrap();
    let start = store.claim("manual", 2).unwrap().unwrap();
    store.finish(&start, &start.input, 2).unwrap();
    let claim = store.claim("model", 3).unwrap().unwrap();
    assert_eq!(claim.node.kind, reddington::model::NodeKind::Llm);
    let prepared = prepare(&store, &claim.node, &claim.input).unwrap();
    assert_eq!(prepared.provider.id, "ollama");
    assert!(prepared.prompt.contains("Summarize the input."));
    let output = apply_reply(&claim.node, claim.input.clone(), "done").unwrap();
    store.finish(&claim, &output, 4).unwrap();
    let view = store.run(run.run_id).unwrap();
    assert_eq!(view.output["ask"]["reply"], json!("done"));
    assert_eq!(view.output["ask"]["model_provider"], json!("ollama"));
}

#[test]
fn rejects_raw_keys_in_provider_drafts_and_legacy_llm_nodes() {
    let raw = json!({
        "id": "openrouter",
        "name": "OpenRouter",
        "kind": "openai_compatible",
        "classification": "standard",
        "locality": "cloud",
        "model_id": "openai/gpt-4o-mini",
        "base_url": "https://openrouter.ai/api/v1",
        "api_key_env": "OPENROUTER_API_KEY",
        "api_key": "sk-secret"
    });
    assert!(serde_json::from_value::<ProviderDraft>(raw).is_err());

    let legacy = json!({
        "schema_version": 1,
        "id": "legacy",
        "name": "Legacy",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "ask", "kind": "llm", "model": {"provider_id": "llama-local", "prompt": "Hi"}}
        ],
        "edges": [{"from": "start", "to": "ask"}]
    });
    let workflow: reddington::model::Workflow = serde_json::from_value(legacy).unwrap();
    assert!(workflow.validate().is_err());
}

#[test]
fn migrates_schema_25_by_adding_the_provider_registry() {
    let database = Database::new();
    let store = database.open();
    drop(store);
    let previous = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    previous
        .execute_batch(
            "DROP TABLE workflow_node_telemetry; DROP TABLE workflow_subworkflow_traces; DROP TABLE workflow_switch_traces; DROP TABLE mcp_connectors; DROP TABLE studio_skills; ALTER TABLE steps DROP COLUMN chosen_branch; DROP TABLE side_chat_messages; DROP TABLE side_chat_threads; DROP TABLE session_checkpoints; DROP TABLE workspace_routine_runs; DROP TABLE workspace_routines; DROP TABLE workspace_memory; DROP TABLE agent_delegation_traces; DROP TABLE agent_profile_events; DROP TABLE agent_profiles; DROP TABLE workflow_permission_gates; DROP TABLE model_provider_events; DROP TABLE model_providers; PRAGMA user_version=25;",
        )
        .unwrap();
    drop(previous);
    let store = database.open();
    assert_eq!(store.list_model_providers().unwrap()[0].id, "llama-local");
    let version: i64 = rusqlite::Connection::open(database.0.join("ledger.sqlite"))
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
}
