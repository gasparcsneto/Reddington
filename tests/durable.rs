use reddington::model::{Error, Publication, StartRun, Workflow};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::json;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const CURRENT_SCHEMA_VERSION: i64 = 34;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("reddington-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open(self.0.join("ledger.sqlite")).unwrap()
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn remove_workflow_draft_restore_schema(connection: &rusqlite::Connection) {
    connection
        .execute_batch("DROP TABLE workflow_draft_restorations;")
        .unwrap();
}

fn remove_workflow_draft_schema(connection: &rusqlite::Connection) {
    remove_workflow_draft_restore_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_draft_publications; DROP TABLE workflow_drafts;")
        .unwrap();
}

fn remove_workflow_failure_handler_schema(connection: &rusqlite::Connection) {
    remove_workflow_draft_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workflow_failure_deliveries; DROP TABLE workflow_failure_binding_events;
                              DROP TABLE workflow_failure_bindings;",
        )
        .unwrap();
}

fn remove_workflow_switch_schema(connection: &rusqlite::Connection) {
    remove_workflow_failure_handler_schema(connection);
    connection
        .execute_batch(
            "ALTER TABLE steps DROP COLUMN chosen_route; ALTER TABLE events DROP COLUMN route;
             ALTER TABLE workflow_inputs DROP COLUMN source_route;",
        )
        .unwrap();
}

fn remove_workflow_partial_schema(connection: &rusqlite::Connection) {
    remove_workflow_switch_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_partial_runs")
        .unwrap();
}

fn remove_workflow_retention_review_schema(connection: &rusqlite::Connection) {
    remove_workflow_partial_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_run_retention_reviews;")
        .unwrap();
}

fn remove_workflow_retention_schema(connection: &rusqlite::Connection) {
    remove_workflow_retention_review_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workflow_run_retention_receipts; DROP TABLE workflow_run_retention;
         DROP INDEX retention_candidates; DROP INDEX retention_replay_refs;
         DROP INDEX retention_event_refs; DROP INDEX retention_webhook_audit_refs;
         ALTER TABLE runs DROP COLUMN expired_ms;",
        )
        .unwrap();
}

fn remove_workflow_portability_schema(connection: &rusqlite::Connection) {
    remove_workflow_retention_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_import_receipts")
        .unwrap();
}

fn remove_workflow_call_schema(connection: &rusqlite::Connection) {
    remove_workflow_portability_schema(connection);
    connection.execute_batch("ALTER TABLE events DROP COLUMN related_run;
        DROP TABLE workflow_calls; DROP TABLE workflow_call_members; DROP TABLE workflow_call_groups;").unwrap();
}

fn remove_workflow_batch_schema(connection: &rusqlite::Connection) {
    remove_workflow_call_schema(connection);
    connection.execute_batch(
        "DROP TRIGGER workflow_batches_close; DROP TABLE workflow_batch_slices; DROP TABLE workflow_batches;
         ALTER TABLE events DROP COLUMN batch_first; ALTER TABLE events DROP COLUMN batch_next;",
    ).unwrap();
}

fn remove_workflow_join_schema(connection: &rusqlite::Connection) {
    remove_workflow_batch_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_inputs;")
        .unwrap();
}

fn remove_workflow_wait_schema(connection: &rusqlite::Connection) {
    remove_workflow_join_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_wait_timers; ALTER TABLE events DROP COLUMN wake_ms;")
        .unwrap();
}

fn remove_workflow_conditions_schema(connection: &rusqlite::Connection) {
    remove_workflow_wait_schema(connection);
    connection
        .execute_batch(
            "ALTER TABLE steps DROP COLUMN chosen_port; ALTER TABLE steps DROP COLUMN skipped_by;
         ALTER TABLE events DROP COLUMN branch; ALTER TABLE events DROP COLUMN decision;",
        )
        .unwrap();
}

fn remove_workflow_webhook_schema(connection: &rusqlite::Connection) {
    remove_workflow_conditions_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workflow_webhook_receipts; DROP TABLE workflow_webhook_audit;
             DROP TABLE workflow_webhooks;",
        )
        .unwrap();
}

fn remove_workflow_schedule_schema(connection: &rusqlite::Connection) {
    remove_workflow_webhook_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workflow_schedule_decisions; DROP TABLE workflow_schedule_admissions;
         DROP TABLE workflow_schedule_config_events; DROP TABLE workflow_schedules;
         DROP TABLE workflow_schedule_revocations;",
        )
        .unwrap();
}

fn remove_profile_routine_delivery_schema(connection: &rusqlite::Connection) {
    remove_workflow_schedule_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE profile_routine_inbox; DROP TABLE profile_routine_delivery_tickets;
             DROP TABLE profile_routine_delivery_grants; DROP INDEX profile_routine_delivery_scope;",
        )
        .unwrap();
}

fn remove_profile_routines_schema(connection: &rusqlite::Connection) {
    remove_profile_routine_delivery_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE profile_routine_occurrences; DROP TABLE profile_routine_decisions;
             DROP TABLE profile_routine_config_events; DROP TABLE profile_routines;",
        )
        .unwrap();
}

fn remove_profile_kanban_schema(connection: &rusqlite::Connection) {
    remove_profile_routines_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE profile_kanban_events; DROP TABLE profile_kanban_dependencies;
                        DROP TABLE profile_kanban_cards; DROP TABLE profile_kanban_boards;",
        )
        .unwrap();
}

fn remove_profile_goal_schema(connection: &rusqlite::Connection) {
    remove_profile_kanban_schema(connection);
    connection
        .execute_batch("DROP TABLE profile_goal_events; DROP TABLE profile_goals;")
        .unwrap();
}

fn remove_delegation_schema(connection: &rusqlite::Connection) {
    remove_profile_goal_schema(connection);
    connection.execute_batch(
        "DROP TABLE agent_delegation_events; DROP TABLE agent_delegation_payloads; DROP TABLE agent_delegations;",
    ).unwrap();
}

fn remove_memory_embedding_schema(connection: &rusqlite::Connection) {
    remove_delegation_schema(connection);
    connection
        .execute_batch(
            "DROP TRIGGER invalidate_memory_embedding; DROP TABLE memory_embedding_jobs;
             DROP TABLE memory_embedding_models;",
        )
        .unwrap();
}

fn remove_memory_sharing_schema(connection: &rusqlite::Connection) {
    remove_memory_embedding_schema(connection);
    connection
        .execute_batch(
            "DROP TRIGGER memory_note_revision_insert; DROP TRIGGER memory_note_revision_update;
         DROP TABLE memory_note_revisions; DROP TABLE memory_shares; DROP TABLE shared_model_turns; DROP TABLE memory_share_audit;",
        )
        .unwrap();
}

fn workflow(value: i64) -> Workflow {
    serde_json::from_value(json!({
        "schema_version":1,"id":"demo","name":"Counter",
        "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"value":value}}],
        "edges":[{"from":"start","to":"set"}]
    }))
    .unwrap()
}

fn admission(key: Option<&str>) -> StartRun {
    StartRun {
        workflow_id: "demo".into(),
        input: serde_json::from_value(json!({"origin":"fixture"})).unwrap(),
        idempotency_key: key.map(str::to_owned),
        revision: None,
    }
}

fn publish(store: &mut impl WorkflowStore, value: i64, expected_revision: Option<i64>) {
    store
        .publish(Publication {
            workflow: workflow(value),
            expected_revision,
        })
        .unwrap();
}

#[path = "durable/queue_port_contract.rs"]
mod queue_port_contract;

#[test]
fn restart_after_checkpoint_uses_pinned_revision_and_ordered_events() {
    let fixture = Database::new();
    queue_port_contract::restart_after_checkpoint_uses_pinned_revision_and_ordered_events(|| {
        fixture.open()
    });
}

#[test]
fn heartbeat_and_fencing_prevent_a_stale_completion() {
    let fixture = Database::new();
    queue_port_contract::heartbeat_and_fencing_prevent_a_stale_completion(|| fixture.open());
}

#[test]
fn concurrent_connections_issue_one_claim() {
    let fixture = Database::new();
    queue_port_contract::concurrent_connections_issue_one_claim(|| fixture.open());
}

#[test]
fn exhausted_attempts_move_to_dead_letter_and_retry_has_a_delay() {
    let fixture = Database::new();
    queue_port_contract::exhausted_attempts_move_to_dead_letter_and_retry_has_a_delay(|| {
        fixture.open()
    });
}

#[test]
fn admission_backpressure_keeps_known_idempotency_keys_retrievable() {
    let fixture = Database::new();
    queue_port_contract::admission_backpressure_keeps_known_idempotency_keys_retrievable(|| {
        fixture.open()
    });
}

#[test]
fn cancel_fences_leased_work_and_replay_preserves_source_revision() {
    let fixture = Database::new();
    queue_port_contract::cancel_fences_leased_work_and_replay_preserves_source_revision(|| {
        fixture.open()
    });
}

#[test]
fn concurrent_cancel_and_finish_commit_one_terminal_outcome() {
    let fixture = Database::new();
    queue_port_contract::concurrent_cancel_and_finish_commit_one_terminal_outcome(|| {
        fixture.open()
    });
}

#[test]
fn sqlite_migrates_existing_runs_without_changing_checkpoints() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 17, None);
    let run = db.submit(admission(None), 1).unwrap();
    assert!(tick(&mut db, &PureExecutor, "w1", || 1).unwrap());
    drop(db);
    let old = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    remove_memory_sharing_schema(&old);
    old.execute_batch("DROP TABLE model_turns; DROP TABLE skill_events; DROP TABLE skill_grants; DROP TABLE skill_publications; DROP TABLE skill_revisions; DROP TABLE workflow_mcp_approvals; DROP TABLE workflow_mcp_steps; ALTER TABLE revisions DROP COLUMN ir_version; ALTER TABLE events DROP COLUMN approval_generation; ALTER TABLE events DROP COLUMN operator; DROP TABLE mcp_pure_approvals; DROP TABLE effect_audit; DROP TABLE effects; DROP TABLE agent_turns; DROP TABLE profile_memory; ALTER TABLE runs DROP COLUMN replay_of; ALTER TABLE events DROP COLUMN worker; PRAGMA user_version=1;")
        .unwrap();
    drop(old);
    let mut db = path.open();
    assert!(tick(&mut db, &PureExecutor, "w2", || 2).unwrap());
    assert_eq!(
        db.run(run.run_id).unwrap().output["set"]["value"],
        json!(17)
    );
}

#[test]
fn agent_turn_and_memory_are_persistent_and_scoped_by_profile() {
    use reddington::agent::{DeterministicProvider, ToolCall, TurnRequest};
    let path = Database::new();
    let mut db = path.open();
    db.remember("alpha", "preferences", "dark mode".into(), 10)
        .unwrap();
    assert!(matches!(
        db.recall("beta", "preferences"),
        Err(Error::NotFound)
    ));
    let request = TurnRequest {
        request_key: "turn-1".into(),
        input: "Sample".into(),
        recall_key: Some("preferences".into()),
        tool: Some(ToolCall {
            id: "math.sum".into(),
            argument: json!([4, 6]),
        }),
        skill: None,
    };
    let first = db
        .agent_turn(
            "alpha",
            "session",
            request.clone(),
            &DeterministicProvider,
            11,
        )
        .unwrap();
    assert_eq!(first.reply.recalled.as_ref().unwrap().value, "dark mode");
    assert_eq!(first.reply.tool_result, Some(json!(10)));
    assert!(first.reply.usage.is_none());
    drop(db);

    let mut db = path.open();
    assert_eq!(
        db.agent_history("alpha", "session", i64::MAX)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        db.agent_history("beta", "session", i64::MAX).unwrap().len(),
        0
    );
    let repeat = db
        .agent_turn(
            "alpha",
            "session",
            request.clone(),
            &DeterministicProvider,
            20,
        )
        .unwrap();
    assert_eq!(repeat.id, first.id);
    let denied = db
        .agent_turn("beta", "session", request, &DeterministicProvider, 20)
        .unwrap();
    assert!(denied.reply.recalled.is_none());
    db.forget("alpha", "preferences").unwrap();
    assert!(matches!(
        db.recall("alpha", "preferences"),
        Err(Error::NotFound)
    ));
}

#[test]
fn local_tool_registry_denies_unknown_or_unbounded_requests() {
    use reddington::agent::{ToolCall, ToolRegistry};
    let tools = ToolRegistry::local();
    assert_eq!(tools.list().len(), 2);
    assert!(
        tools
            .execute(&ToolCall {
                id: "unknown".into(),
                argument: json!(null)
            })
            .is_err()
    );
    assert!(
        tools
            .execute(&ToolCall {
                id: "text.uppercase".into(),
                argument: json!("x".repeat(2049))
            })
            .is_err()
    );
    assert!(
        tools
            .execute(&ToolCall {
                id: "math.sum".into(),
                argument: json!([i64::MAX, 1])
            })
            .is_err()
    );
    assert_eq!(
        tools
            .execute(&ToolCall {
                id: "text.uppercase".into(),
                argument: json!("Olá")
            })
            .unwrap(),
        json!("OLÁ")
    );
}

#[test]
fn backup_reads_live_wal_and_refuses_to_overwrite_an_existing_file() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 23, None);
    let run = db.submit(admission(None), 1).unwrap();
    assert!(tick(&mut db, &PureExecutor, "first", || 2).unwrap());
    let source = path.0.join("ledger.sqlite");
    let backup = path.0.join("backup.sqlite");
    let report = reddington::backup::create(&source, &backup).unwrap();
    assert_eq!((report.workflows, report.runs), (1, 1));
    assert!(matches!(
        reddington::backup::create(&source, &backup),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        reddington::backup::verify(&backup).unwrap().schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(&backup).unwrap();
    assert!(tick(&mut restored, &PureExecutor, "restored", || 3).unwrap());
    assert_eq!(
        restored.run(run.run_id).unwrap().output["set"]["value"],
        json!(23)
    );
    assert_eq!(db.run(run.run_id).unwrap().state, "running");
}

#[test]
fn external_effects_require_approval_and_fence_expired_dispatches() {
    use reddington::agent::{DeterministicProvider, TurnRequest};
    use reddington::effects::{EffectRequest, Grant, Policy, TOOL};
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(None), 1).unwrap();
    assert!(tick(&mut db, &PureExecutor, "w1", || 2).unwrap());
    assert!(tick(&mut db, &PureExecutor, "w1", || 3).unwrap());
    let turn = db
        .agent_turn(
            "alpha",
            "session",
            TurnRequest {
                request_key: "one".into(),
                input: "sample".into(),
                recall_key: None,
                tool: None,
                skill: None,
            },
            &DeterministicProvider,
            4,
        )
        .unwrap();
    let mut policy = Policy {
        socket: "/tmp/private-test.sock".into(),
        replay_safe: true,
        grants: vec![Grant {
            profile: "beta".into(),
            workflow: "demo".into(),
            revision: 1,
            tool: TOOL.into(),
            compensate: true,
        }],
    };
    let request = || EffectRequest {
        run_id: run.run_id,
        turn_id: turn.id,
        request_key: "key-a".into(),
        reservation: "fixture".into(),
        compensate_of: None,
    };
    assert!(matches!(
        db.request_effect(request(), &policy, 5, "local-operator"),
        Err(Error::Forbidden)
    ));
    policy.grants[0].profile = "alpha".into();
    let effect = db
        .request_effect(request(), &policy, 6, "local-operator")
        .unwrap();
    assert_eq!(
        db.request_effect(request(), &policy, 7, "local-operator")
            .unwrap()
            .id,
        effect.id
    );
    assert!(db.claim_effect(&policy, 8).unwrap().is_none());
    db.decide_effect(effect.id, true, &policy, 9, "local-operator")
        .unwrap();
    let lease = db.claim_effect(&policy, 10).unwrap().unwrap();
    assert!(db.claim_effect(&policy, 11).unwrap().is_none());
    assert!(matches!(
        db.decide_effect(effect.id, false, &policy, 12, "local-operator"),
        Err(Error::Conflict(_))
    ));
    drop(db);
    let mut db = path.open();
    let replacement = db.claim_effect(&policy, 3010).unwrap().unwrap();
    assert_eq!(lease.key, replacement.key);
    assert!(replacement.epoch > lease.epoch);
    assert_eq!(
        db.settle_effect(&lease, true, &policy, 3011),
        Err(Error::StaleLease)
    );
    db.settle_effect(&replacement, true, &policy, 3012).unwrap();
    assert_eq!(db.effect(effect.id).unwrap().state, "confirmed");
    assert_eq!(
        db.effect_audit(effect.id)
            .unwrap()
            .iter()
            .map(|e| e.kind.as_str())
            .collect::<Vec<_>>(),
        [
            "requested",
            "approved",
            "claimed",
            "retry_scheduled",
            "claimed",
            "confirmed"
        ]
    );

    let cancelled = db
        .request_effect(
            EffectRequest {
                request_key: "cancel".into(),
                ..request()
            },
            &policy,
            3013,
            "local-operator",
        )
        .unwrap();
    db.decide_effect(cancelled.id, true, &policy, 3014, "local-operator")
        .unwrap();
    assert_eq!(
        db.decide_effect(cancelled.id, false, &policy, 3015, "local-operator")
            .unwrap()
            .state,
        "cancelled"
    );
    assert!(db.claim_effect(&policy, 3016).unwrap().is_none());

    policy.replay_safe = false;
    let ambiguous = db
        .request_effect(
            EffectRequest {
                request_key: "ambiguous".into(),
                ..request()
            },
            &policy,
            3017,
            "local-operator",
        )
        .unwrap();
    db.decide_effect(ambiguous.id, true, &policy, 3018, "local-operator")
        .unwrap();
    let dispatch = db.claim_effect(&policy, 3019).unwrap().unwrap();
    db.settle_effect(&dispatch, false, &policy, 3020).unwrap();
    assert_eq!(db.effect(ambiguous.id).unwrap().state, "dead_letter");
    assert!(db.claim_effect(&policy, 3021).unwrap().is_none());
}

#[test]
fn preview_receipt_can_be_consumed_once_across_connections() {
    use reddington::mcp_approval::{Approval, Arguments, SCHEMA_SHA256, Scope, TOOL};
    use std::sync::Barrier;

    let database = Database::new();
    let scope = Scope {
        operator: "operator".into(),
        login_scope: [1; 32],
    };
    let draft: Approval = serde_json::from_value(json!({
        "tool": TOOL, "schema_sha256": SCHEMA_SHA256, "arguments": {"text":"probe", "limit":2}
    }))
    .unwrap();
    let receipt = database.open().approve_preview(&scope, draft, 10).unwrap();
    let receipt = serde_json::to_value(receipt).unwrap();
    let id = receipt["id"].as_str().unwrap();
    let barrier = Barrier::new(2);
    let consume = || {
        let args: Arguments = serde_json::from_value(json!({"text":"probe", "limit":2})).unwrap();
        let mut store = database.open();
        barrier.wait();
        store.consume_preview(&scope, id, &args, 11)
    };
    std::thread::scope(|threads| {
        let other = threads.spawn(consume);
        let outcomes = [consume(), other.join().unwrap()];
        assert_eq!(outcomes.iter().filter(|r| r.is_ok()).count(), 1);
        assert_eq!(
            outcomes
                .iter()
                .filter(|r| matches!(r, Err(Error::Conflict(_))))
                .count(),
            1
        );
    });
}

#[test]
fn proposed_mcp_workflow_document_is_not_enabled_by_the_v1_runtime() {
    let proposal = serde_json::from_str(include_str!("fixtures/workflow-mcp-v2.json"))
        .expect("the proposed v2 document is valid JSON");
    let accepted = serde_json::from_value::<Workflow>(proposal)
        .is_ok_and(|document| document.validate().is_ok());
    assert!(!accepted);
}

#[path = "durable/mcp.rs"]
mod workflow_mcp;

#[path = "durable/skills.rs"]
mod skills;

#[path = "durable/model_turns.rs"]
mod model_turns;

#[path = "durable/memory_retention.rs"]
mod memory_retention;

#[path = "durable/memory_search.rs"]
mod memory_search;

#[path = "durable/memory_embeddings.rs"]
mod memory_embeddings;

#[path = "durable/delegation.rs"]
mod delegation;

#[path = "durable/memory_sharing.rs"]
mod memory_sharing;

#[path = "durable/shared_model_turns.rs"]
mod shared_model_turns;

#[path = "durable/profile_goals.rs"]
mod profile_goals;

#[path = "durable/profile_kanban.rs"]
mod profile_kanban;

#[path = "durable/profile_routines.rs"]
mod profile_routines;

#[path = "durable/profile_routine_delivery.rs"]
mod profile_routine_delivery;

#[path = "durable/workflow_schedule.rs"]
mod workflow_schedule;
#[path = "durable/workflow_webhook.rs"]
mod workflow_webhook;

#[path = "durable/workflow_conditions.rs"]
mod workflow_conditions;

#[path = "durable/workflow_wait.rs"]
mod workflow_wait;

#[path = "durable/workflow_join.rs"]
mod workflow_join;

#[path = "durable/workflow_batch.rs"]
mod workflow_batch;

#[path = "durable/workflow_call.rs"]
mod workflow_call;
#[path = "durable/workflow_expressions.rs"]
mod workflow_expressions;
#[path = "durable/workflow_partial_execution.rs"]
mod workflow_partial_execution;
#[path = "durable/workflow_portability.rs"]
mod workflow_portability;
#[path = "durable/workflow_run_retention.rs"]
mod workflow_run_retention;
#[path = "durable/workflow_switch.rs"]
mod workflow_switch;

#[path = "durable/workflow_failure_handler.rs"]
mod workflow_failure_handler;

#[path = "durable/workflow_draft.rs"]
mod workflow_draft;

#[path = "durable/workflow_revision_comparison.rs"]
mod workflow_revision_comparison;

#[path = "durable/workflow_revision_restore.rs"]
mod workflow_revision_restore;
