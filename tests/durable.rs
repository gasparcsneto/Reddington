use reddington::model::{
    Error, LEASE_MS, MAX_ATTEMPTS, MAX_OPEN_RUNS, Publication, StartRun, Workflow,
};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::json;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const CURRENT_SCHEMA_VERSION: i64 = 73;

struct Database(PathBuf);

impl Database {
    fn new() -> Self {
        // Tests run side by side: two of them can read the same nanosecond,
        // so the name also counts the databases this process has made.
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let made = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("reddington-{}-{nonce}-{made}", std::process::id()));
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

fn remove_resilience_schema(connection: &rusqlite::Connection) {
    connection
        .execute_batch(
            "DROP TABLE IF EXISTS workflow_versions;
             DROP TABLE IF EXISTS workflow_compare_picks; DROP TABLE IF EXISTS workflow_compare_results;
             DROP TABLE IF EXISTS studio_workspaces; DROP TABLE workflow_node_telemetry;",
        )
        .unwrap();
}

fn remove_registry_schema(connection: &rusqlite::Connection) {
    remove_resilience_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workflow_subworkflow_traces; DROP TABLE workflow_switch_traces;
             DROP TABLE mcp_connectors; DROP TABLE studio_skills;
             ALTER TABLE steps DROP COLUMN chosen_branch;",
        )
        .unwrap();
}

fn remove_session_schema(connection: &rusqlite::Connection) {
    remove_registry_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE side_chat_messages; DROP TABLE side_chat_threads; DROP TABLE session_checkpoints;",
        )
        .unwrap();
}

fn remove_workspace_schema(connection: &rusqlite::Connection) {
    remove_session_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE workspace_routine_runs; DROP TABLE workspace_routines; DROP TABLE workspace_memory;",
        )
        .unwrap();
}

fn remove_agent_profile_schema(connection: &rusqlite::Connection) {
    remove_workspace_schema(connection);
    connection
        .execute_batch(
            "DROP TABLE agent_delegation_traces; DROP TABLE agent_profile_events; DROP TABLE agent_profiles;",
        )
        .unwrap();
}

fn remove_permission_schema(connection: &rusqlite::Connection) {
    remove_agent_profile_schema(connection);
    connection
        .execute_batch("DROP TABLE workflow_permission_gates;")
        .unwrap();
}

fn remove_model_provider_schema(connection: &rusqlite::Connection) {
    remove_permission_schema(connection);
    connection
        .execute_batch("DROP TABLE model_provider_events; DROP TABLE model_providers;")
        .unwrap();
}

fn remove_workflow_batch_schema(connection: &rusqlite::Connection) {
    remove_model_provider_schema(connection);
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
        stop_after: None,
        workflow_id: "demo".into(),
        input: serde_json::from_value(json!({"origin":"fixture"})).unwrap(),
        idempotency_key: key.map(str::to_owned),
        revision: None,
    }
}

fn publish(store: &mut SqliteStore, value: i64, expected_revision: Option<i64>) {
    store
        .publish(Publication {
            workflow: workflow(value),
            expected_revision,
            version_note: None,
        })
        .unwrap();
}

#[test]
fn restart_after_checkpoint_uses_pinned_revision_and_ordered_events() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(Some("once")), 100).unwrap();
    assert!(tick(&mut db, &PureExecutor, "w1", || 100).unwrap());
    publish(&mut db, 9, Some(1));
    assert!(matches!(
        db.publish(Publication {
            workflow: workflow(11),
            expected_revision: Some(1),
            version_note: None,
        }),
        Err(Error::Conflict(_))
    ));
    drop(db);

    let mut db = path.open();
    let reused = db.submit(admission(Some("once")), 110).unwrap();
    assert!(reused.reused);
    assert_eq!(reused.run_id, run.run_id);
    assert!(tick(&mut db, &PureExecutor, "w2", || 111).unwrap());
    assert!(!tick(&mut db, &PureExecutor, "w2", || 112).unwrap());
    let view = db.run(run.run_id).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.revision, 1);
    assert_eq!(view.output["set"]["value"], json!(7));
    assert_eq!(view.output["set"]["origin"], json!("fixture"));
    assert_eq!(
        view.steps
            .iter()
            .find(|s| s.node_id == "start")
            .unwrap()
            .attempt,
        1
    );

    let events = db.events(run.run_id, 0, 100).unwrap();
    assert_eq!(events.first().unwrap().kind, "run.queued");
    assert_eq!(events.last().unwrap().kind, "run.succeeded");
    assert_eq!(
        events.iter().filter(|e| e.kind == "step.succeeded").count(),
        2
    );
    assert_eq!(
        db.events(run.run_id, events[0].sequence, 100)
            .unwrap()
            .len(),
        events.len() - 1
    );
}

#[test]
fn heartbeat_and_fencing_prevent_a_stale_completion() {
    let path = Database::new();
    let mut first = path.open();
    let mut second = path.open();
    publish(&mut first, 5, None);
    let run = first.submit(admission(None), 1_000).unwrap();
    let claim = first.claim("w1", 1_000).unwrap().unwrap();
    assert!(second.claim("w2", 1_001).unwrap().is_none());
    let renewed = first.heartbeat(&claim, 1_030).unwrap();
    assert_eq!(renewed, 1_030 + LEASE_MS);
    assert!(second.claim("w2", renewed - 1).unwrap().is_none());
    let recovered = second.claim("w2", renewed).unwrap().unwrap();
    assert_eq!(recovered.run_id, run.run_id);
    assert!(recovered.epoch > claim.epoch);
    assert_eq!(recovered.attempt, 2);
    assert_eq!(first.heartbeat(&claim, renewed), Err(Error::StaleLease));
    assert_eq!(
        first.finish(&claim, &claim.input, renewed),
        Err(Error::StaleLease)
    );
    second
        .finish(&recovered, &recovered.input, renewed + 1)
        .unwrap();
    assert!(
        second
            .events(run.run_id, 0, 30)
            .unwrap()
            .iter()
            .any(|e| e.kind == "step.lease_expired")
    );
}

#[test]
fn concurrent_connections_issue_one_claim() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 8, None);
    store.submit(admission(None), 10).unwrap();
    let mut first = path.open();
    let mut second = path.open();
    let (first, second) = std::thread::scope(|scope| {
        let a = scope.spawn(|| first.claim("w1", 10).unwrap());
        let b = scope.spawn(|| second.claim("w2", 10).unwrap());
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(
        usize::from(first.is_some()) + usize::from(second.is_some()),
        1
    );
}

#[test]
fn exhausted_attempts_move_to_dead_letter_and_retry_has_a_delay() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(None), 0).unwrap();
    let first = db.claim("w1", 0).unwrap().unwrap();
    db.fail(&first, Failure::Transient, 10).unwrap();
    assert!(db.claim("w1", 109).unwrap().is_none());
    let mut clock = 110;
    for attempt in 2..=MAX_ATTEMPTS {
        let lease = db.claim("w2", clock).unwrap().unwrap();
        assert_eq!(lease.attempt, attempt);
        clock = lease.deadline_ms;
    }
    assert!(db.claim("w3", clock).unwrap().is_none());
    assert_eq!(db.run(run.run_id).unwrap().state, "dead_letter");
    assert!(
        db.events(run.run_id, 0, 30)
            .unwrap()
            .iter()
            .any(|e| e.kind == "step.dead_letter")
    );
}

#[test]
fn a_step_a_provider_asked_to_wait_for_is_not_tried_again_before_then() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(None), 0).unwrap();
    let retries = |db: &SqliteStore| -> Vec<(i64, Option<i64>)> {
        db.events(run.run_id, 0, 30)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "step.retry_scheduled")
            .map(|event| (event.time_ms, event.wake_ms))
            .collect()
    };
    let failure = |db: &SqliteStore, node: &str| -> Option<String> {
        let view = db.run(run.run_id).unwrap();
        let step = view.steps.iter().find(|step| step.node_id == node).unwrap();
        assert_eq!(step.state, "ready");
        step.failure.clone()
    };

    // Seven seconds asked: the step is not handed out one millisecond early.
    let first = db.claim("w1", 0).unwrap().unwrap();
    let node = first.node.id.clone();
    db.fail(&first, Failure::Throttled(7), 10).unwrap();
    assert_eq!(
        failure(&db, &node).as_deref(),
        Some(
            "transient: the provider asked for 7 s before another call; \
             scheduled 7 s after this one"
        )
    );
    assert_eq!(retries(&db), [(10, Some(7_010))]);
    assert!(db.claim("w1", 7_009).unwrap().is_none());
    let second = db.claim("w1", 7_010).unwrap().unwrap();
    assert_eq!(
        (second.node.id.as_str(), second.attempt),
        (node.as_str(), 2)
    );

    // Five minutes asked: waited for whole, the longest a step waits.
    db.fail(&second, Failure::Throttled(300), 8_000).unwrap();
    assert_eq!(
        failure(&db, &node).as_deref(),
        Some(
            "transient: the provider asked for 300 s before another call; \
             scheduled 300 s after this one"
        )
    );
    assert_eq!(retries(&db)[1], (8_000, Some(308_000)));
    assert!(db.claim("w1", 307_999).unwrap().is_none());
    let third = db.claim("w1", 308_000).unwrap().unwrap();
    assert_eq!(third.attempt, MAX_ATTEMPTS);

    // Asked to wait once more on the last attempt: the step has failed.
    db.fail(&third, Failure::Throttled(1), 308_500).unwrap();
    assert_eq!(retries(&db).len(), 2);
    assert!(db.claim("w1", 999_999).unwrap().is_none());
    let view = db.run(run.run_id).unwrap();
    assert_eq!(view.state, "dead_letter");
    let step = view.steps.iter().find(|step| step.node_id == node).unwrap();
    assert_eq!(
        step.failure.as_deref(),
        Some("transient: the provider asked for 1 s before another call")
    );
}

/// What a run's first step is left as after its first attempt failed.
struct Refused {
    run: String,
    step: String,
    failure: Option<String>,
    /// For each retry scheduled: when, and when the step is due again.
    retries: Vec<(i64, Option<i64>)>,
    /// Whether a worker is handed the step again, up to a day on.
    again: bool,
}

/// A run whose first step failed with `cause` at 10 ms.
fn after_one_refusal(limits: Option<serde_json::Value>, cause: Failure) -> Refused {
    after_one_refusal_at(limits, cause, 10, None)
}

/// The same, for a first attempt that failed at `at` ms, with `reason` if any.
fn after_one_refusal_at(
    limits: Option<serde_json::Value>,
    cause: Failure,
    at: i64,
    reason: Option<&str>,
) -> Refused {
    let path = Database::new();
    let mut db = path.open();
    let mut document = json!({
        "schema_version":1,"id":"demo","name":"Counter",
        "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"value":7}}],
        "edges":[{"from":"start","to":"set"}]
    });
    if let Some(limits) = limits {
        document["limits"] = limits;
    }
    db.publish(Publication {
        workflow: serde_json::from_value(document).unwrap(),
        expected_revision: None,
        version_note: None,
    })
    .unwrap();
    let run = db.submit(admission(None), 0).unwrap();
    // Taken up ten milliseconds before it fails, so its lease still holds.
    let first = db.claim("w1", at - 10).unwrap().unwrap();
    let node = first.node.id.clone();
    match reason {
        Some(reason) => db.fail_with_reason(&first, cause, reason, at).unwrap(),
        None => db.fail(&first, cause, at).unwrap(),
    }
    let view = db.run(run.run_id).unwrap();
    let step = view.steps.iter().find(|step| step.node_id == node).unwrap();
    let retries = db
        .events(run.run_id, 0, 30)
        .unwrap()
        .iter()
        .filter(|event| event.kind == "step.retry_scheduled")
        .map(|event| (event.time_ms, event.wake_ms))
        .collect();
    let again = [1, 299_999, 300_000, 301_000, 900_000, 86_400_000]
        .into_iter()
        .any(|after| db.claim("w1", at + after).unwrap().is_some());
    Refused {
        run: view.state.clone(),
        step: step.state.clone(),
        failure: step.failure.clone(),
        retries,
        again,
    }
}

#[test]
fn a_provider_that_asks_for_longer_than_a_step_waits_is_not_called_again_early() {
    // 300 s: the step waits, and is due exactly then.
    let five = after_one_refusal(None, Failure::Throttled(300));
    assert_eq!(
        (five.run.as_str(), five.step.as_str()),
        ("running", "ready")
    );
    assert_eq!(
        five.failure.as_deref(),
        Some(
            "transient: the provider asked for 300 s before another call; \
             scheduled 300 s after this one"
        )
    );
    assert_eq!(five.retries, [(10, Some(300_010))]);
    assert!(five.again);

    // 301 s, 900 s, a day: never five minutes instead. The step has failed,
    // no retry was scheduled, and no worker is ever handed it again.
    for asked in [301, 900, 86_400] {
        let over = after_one_refusal(None, Failure::Throttled(asked));
        assert_eq!(
            (over.run.as_str(), over.step.as_str()),
            ("dead_letter", "dead_letter"),
            "{asked}"
        );
        assert_eq!(
            over.failure,
            Some(format!(
                "transient: the provider asked for {asked} s before another call, \
                 longer than the 300 s a step waits; not tried again"
            ))
        );
        assert_eq!(over.retries, []);
        assert!(!over.again, "{asked}");
    }
}

#[test]
fn a_wait_that_passes_the_runs_time_is_not_begun() {
    // A minute for the run, 59 s asked 10 ms in: it fits, and is kept.
    let minute = || Some(json!({"max_seconds": 60}));
    let fits = after_one_refusal(minute(), Failure::Throttled(59));
    assert_eq!(
        (fits.run.as_str(), fits.step.as_str()),
        ("running", "ready")
    );
    assert_eq!(fits.retries, [(10, Some(59_010))]);

    // 60 s asked: the run's time would be over first. Not tried again, and
    // not held until the ceiling either.
    for asked in [60, 120] {
        let past = after_one_refusal(minute(), Failure::Throttled(asked));
        assert_eq!(
            (past.run.as_str(), past.step.as_str()),
            ("dead_letter", "dead_letter"),
            "{asked}"
        );
        assert_eq!(
            past.failure,
            Some(format!(
                "transient: the provider asked for {asked} s before another call, \
                 and the run's time ends before that; not tried again"
            ))
        );
        assert_eq!(past.retries, []);
        assert!(!past.again, "{asked}");
    }

    // Longer than a step waits and than the run has: the first is said.
    let both = after_one_refusal(minute(), Failure::Throttled(900));
    assert!(
        both.failure
            .unwrap()
            .contains("longer than the 300 s a step waits")
    );

    // What the run has left is counted from its start, not from the failure:
    // half a minute in, 29 s still fit and 30 s do not.
    let half = |asked| after_one_refusal_at(minute(), Failure::Throttled(asked), 30_000, None);
    let fits = half(29);
    assert_eq!(fits.run, "running");
    assert_eq!(fits.retries, [(30_000, Some(59_000))]);
    let past = half(30);
    assert_eq!(past.run, "dead_letter");
    assert!(
        past.failure
            .unwrap()
            .ends_with("and the run's time ends before that; not tried again")
    );
    assert_eq!(past.retries, []);
    assert!(!past.again);

    // A failure that names no wait is tried again as it was before.
    let plain = after_one_refusal(minute(), Failure::Transient);
    assert_eq!(
        (plain.run.as_str(), plain.step.as_str()),
        ("running", "ready")
    );
    assert_eq!(plain.failure.as_deref(), Some("transient"));
    assert_eq!(plain.retries, [(10, Some(110))]);
}

#[test]
fn a_reason_is_said_after_what_was_asked_and_what_was_done() {
    let said = |cause, reason| after_one_refusal_at(None, cause, 10, Some(reason)).failure;
    assert_eq!(
        said(Failure::Throttled(7), "provider returned HTTP 429").as_deref(),
        Some(
            "transient: the provider asked for 7 s before another call; \
             scheduled 7 s after this one: provider returned HTTP 429"
        )
    );
    assert_eq!(
        said(Failure::Throttled(900), "provider returned HTTP 429").as_deref(),
        Some(
            "transient: the provider asked for 900 s before another call, \
             longer than the 300 s a step waits; not tried again: provider returned HTTP 429"
        )
    );
    assert_eq!(
        said(Failure::Transient, "provider returned HTTP 500").as_deref(),
        Some("transient: provider returned HTTP 500")
    );
    // No reason: nothing after what was done.
    assert_eq!(
        said(Failure::Throttled(7), "").as_deref(),
        Some(
            "transient: the provider asked for 7 s before another call; \
             scheduled 7 s after this one"
        )
    );
}

#[test]
fn a_retry_nobody_asked_to_wait_for_keeps_its_own_short_delay() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let run = db.submit(admission(None), 0).unwrap();
    let first = db.claim("w1", 0).unwrap().unwrap();
    db.fail(&first, Failure::Transient, 10).unwrap();
    let view = db.run(run.run_id).unwrap();
    let step = view
        .steps
        .iter()
        .find(|step| step.node_id == first.node.id)
        .unwrap();
    assert_eq!(step.failure.as_deref(), Some("transient"));
    let scheduled: Vec<_> = db
        .events(run.run_id, 0, 30)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "step.retry_scheduled")
        .map(|event| (event.time_ms, event.wake_ms))
        .collect();
    assert_eq!(scheduled, [(10, Some(110))]);
    // A provider that asks for no time at all changes nothing either.
    let second = db.claim("w1", 110).unwrap().unwrap();
    db.fail(&second, Failure::Throttled(0), 200).unwrap();
    assert!(db.claim("w1", 399).unwrap().is_none());
    assert!(db.claim("w1", 400).unwrap().is_some());
}

#[test]
fn admission_backpressure_keeps_known_idempotency_keys_retrievable() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let accepted = db.submit(admission(Some("repeat")), 0).unwrap();
    for _ in 1..MAX_OPEN_RUNS {
        db.submit(admission(None), 0).unwrap();
    }
    assert!(matches!(
        db.submit(admission(None), 1),
        Err(Error::Capacity)
    ));
    assert_eq!(
        db.submit(admission(Some("repeat")), 1).unwrap().run_id,
        accepted.run_id
    );
    let mut different = admission(Some("repeat"));
    different.input.clear();
    assert!(matches!(db.submit(different, 1), Err(Error::Conflict(_))));
}

#[test]
fn cancel_fences_leased_work_and_replay_preserves_source_revision() {
    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    let first = db.submit(admission(None), 1).unwrap();
    let lease = db.claim("w1", 1).unwrap().unwrap();
    assert!(matches!(
        db.replay(first.run_id, 2),
        Err(Error::Conflict(_))
    ));
    assert_eq!(db.cancel(first.run_id, 2).unwrap().state, "cancelled");
    assert_eq!(db.cancel(first.run_id, 3).unwrap().state, "cancelled");
    assert_eq!(db.finish(&lease, &lease.input, 3), Err(Error::StaleLease));
    assert_eq!(db.stats().unwrap().cancelled, 1);
    publish(&mut db, 42, Some(1));
    let second = db.replay(first.run_id, 4).unwrap();
    assert_ne!(first.run_id, second.run_id);
    assert_eq!(second.revision, 1);
    assert!(tick(&mut db, &PureExecutor, "w2", || 5).unwrap());
    assert!(tick(&mut db, &PureExecutor, "w2", || 6).unwrap());
    let replayed = db.run(second.run_id).unwrap();
    assert_eq!(replayed.output["set"]["value"], json!(7));
    assert_eq!(replayed.replay_of, Some(first.run_id));
    assert_eq!(db.stats().unwrap().succeeded, 1);
    assert!(
        db.events(second.run_id, 0, 20)
            .unwrap()
            .iter()
            .any(|event| event.kind == "run.replayed")
    );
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

#[path = "durable/model_providers.rs"]
mod model_providers;

#[path = "durable/permission.rs"]
mod permission;

#[path = "durable/agent_profiles.rs"]
mod agent_profiles;

#[path = "durable/workspace.rs"]
mod workspace;

#[path = "durable/session.rs"]
mod session;

#[path = "durable/phase6.rs"]
mod phase6;

#[path = "durable/phase7.rs"]
mod phase7;

#[path = "durable/phase8.rs"]
mod phase8;

#[path = "durable/phase100.rs"]
mod phase100;
#[path = "durable/phase103.rs"]
mod phase103;
#[path = "durable/phase105.rs"]
mod phase105;
#[path = "durable/phase108.rs"]
mod phase108;
#[path = "durable/phase115.rs"]
mod phase115;
#[path = "durable/phase163.rs"]
mod phase163;
#[path = "durable/phase168.rs"]
mod phase168;
#[path = "durable/phase180.rs"]
mod phase180;
#[path = "durable/phase37.rs"]
mod phase37;
#[path = "durable/phase38.rs"]
mod phase38;
#[path = "durable/phase39.rs"]
mod phase39;
#[path = "durable/phase40.rs"]
mod phase40;
#[path = "durable/phase41.rs"]
mod phase41;
#[path = "durable/phase42.rs"]
mod phase42;
#[path = "durable/phase50.rs"]
mod phase50;
#[path = "durable/phase51.rs"]
mod phase51;
#[path = "durable/phase52.rs"]
mod phase52;
#[path = "durable/phase53.rs"]
mod phase53;
#[path = "durable/phase54.rs"]
mod phase54;
#[path = "durable/phase55.rs"]
mod phase55;
#[path = "durable/phase56.rs"]
mod phase56;
#[path = "durable/phase77.rs"]
mod phase77;
#[path = "durable/phase82.rs"]
mod phase82;
#[path = "durable/phase9.rs"]
mod phase9;

#[test]
fn dlq_successful_replay_respects_a_later_operator_decision() {
    use reddington::studio_dlq::ReplayRequest;

    let path = Database::new();
    let mut db = path.open();
    publish(&mut db, 7, None);
    for decision in ["open", "dismissed", "deleted"] {
        let failed_run = db.submit(admission(None), 100).unwrap().run_id;
        let claim = db.claim("first", 100).unwrap().unwrap();
        db.fail(&claim, Failure::Stopped, 101).unwrap();
        let id = format!("dlq-{failed_run}");
        assert_eq!(db.get_dlq(&id, 102).unwrap().status, "open");
        let (_, replay) = db.replay_dlq(&id, ReplayRequest::default(), 103).unwrap();
        match decision {
            "dismissed" => {
                db.dismiss_dlq(&id, 104).unwrap();
            }
            "deleted" => db.delete_dlq(&id, 104).unwrap(),
            _ => {}
        }
        assert!(tick(&mut db, &PureExecutor, "replay", || 105).unwrap());
        assert!(tick(&mut db, &PureExecutor, "replay", || 106).unwrap());
        let outcome = db.settle_dlq_replay(&id, replay, 107).unwrap();
        assert!(outcome.ok);
        assert_eq!(outcome.state, "succeeded");
        match decision {
            "open" => {
                let entry = db.get_dlq(&id, 108).unwrap();
                assert_eq!(entry.status, "replayed");
                assert_eq!(entry.replayed_run_id, Some(replay));
            }
            "dismissed" => {
                let entry = db.get_dlq(&id, 108).unwrap();
                assert_eq!(entry.status, "dismissed");
                assert_eq!(entry.replayed_run_id, None);
                assert_eq!(entry.updated_at, 104);
            }
            _ => assert!(matches!(db.get_dlq(&id, 108), Err(Error::NotFound))),
        }
    }
}

#[test]
fn partial_dlq_replay_admission_rolls_back_if_restoration_fails() {
    use reddington::studio_dlq::ReplayRequest;

    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 7, None);
    let first = store.submit(admission(None), 10).unwrap().run_id;
    assert!(tick(&mut store, &PureExecutor, "initial", || 11).unwrap());
    let claim = store.claim("initial", 12).unwrap().unwrap();
    assert_eq!(claim.node.id, "set");
    store.fail(&claim, Failure::Stopped, 13).unwrap();
    let id = format!("dlq-{first}");
    assert_eq!(store.get_dlq(&id, 14).unwrap().status, "open");
    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER refuse_restore BEFORE UPDATE OF state ON steps
             WHEN NEW.state='succeeded' AND NEW.node_id='start'
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    let request = ReplayRequest {
        from_failed_node: true,
        ..Default::default()
    };
    assert!(store.replay_dlq(&id, request.clone(), 15).is_err());
    let count: i64 = control
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    let mut independent = database.open();
    assert!(independent.claim("external", 16).unwrap().is_none());
    control
        .execute_batch("DROP TRIGGER refuse_restore")
        .unwrap();
    let (_, replay) = store.replay_dlq(&id, request, 17).unwrap();
    let resumed = independent.claim("external", 18).unwrap().unwrap();
    assert_eq!(resumed.run_id, replay);
    assert_eq!(resumed.node.id, "set");
}

#[test]
fn linked_dlq_success_is_repaired_after_reopening_without_reexecuting() {
    use reddington::studio_dlq::ReplayRequest;

    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 7, None);
    let first = store.submit(admission(None), 10).unwrap().run_id;
    assert!(tick(&mut store, &PureExecutor, "initial", || 11).unwrap());
    let claim = store.claim("initial", 12).unwrap().unwrap();
    store.fail(&claim, Failure::Stopped, 13).unwrap();
    let id = format!("dlq-{first}");
    assert_eq!(store.get_dlq(&id, 14).unwrap().status, "open");

    let ordinary = store.replay(first, 15).unwrap().run_id;
    assert!(tick(&mut store, &PureExecutor, "ordinary", || 16).unwrap());
    assert!(tick(&mut store, &PureExecutor, "ordinary", || 17).unwrap());
    assert_eq!(store.run(ordinary).unwrap().state, "succeeded");
    assert_eq!(store.get_dlq(&id, 18).unwrap().status, "open");

    let (_, older) = store.replay_dlq(&id, ReplayRequest::default(), 19).unwrap();
    let (_, newer) = store.replay_dlq(&id, ReplayRequest::default(), 20).unwrap();
    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER refuse_dlq_projection BEFORE UPDATE ON dlq_entries
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    for now in 21..25 {
        assert!(tick(&mut store, &PureExecutor, "linked", || now).unwrap());
    }
    assert_eq!(store.run(older).unwrap().state, "succeeded");
    assert_eq!(store.run(newer).unwrap().state, "succeeded");
    drop(store);
    control
        .execute_batch("DROP TRIGGER refuse_dlq_projection")
        .unwrap();
    let mut store = database.open();
    let repaired = store.get_dlq(&id, 30).unwrap();
    assert_eq!(repaired.status, "replayed");
    assert_eq!(repaired.replayed_run_id, Some(newer));
    assert!(store.settle_dlq_replay(&id, older, 31).unwrap().ok);
    assert_eq!(store.get_dlq(&id, 32).unwrap().replayed_run_id, Some(newer));
    let count: i64 = control
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 4);
}

#[test]
fn partial_dlq_replay_refuses_changed_input_and_prefix() {
    use reddington::studio_dlq::ReplayRequest;

    let database = Database::new();
    let mut store = database.open();
    let graph = |prefix: i64, target: i64| {
        serde_json::from_value(json!({
            "schema_version": 1, "id": "demo", "name": "Counter",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "prefix", "kind": "set", "fields": {"saved_value": prefix}},
                {"id": "set", "kind": "set", "fields": {"value": target}}
            ],
            "edges": [{"from": "start", "to": "prefix"}, {"from": "prefix", "to": "set"}]
        }))
        .unwrap()
    };
    store
        .publish(Publication {
            workflow: graph(1, 7),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let failed = store.submit(admission(None), 10).unwrap().run_id;
    assert!(tick(&mut store, &PureExecutor, "initial", || 11).unwrap());
    assert!(tick(&mut store, &PureExecutor, "initial", || 12).unwrap());
    let claim = store.claim("initial", 13).unwrap().unwrap();
    assert_eq!(claim.node.id, "set");
    store.fail(&claim, Failure::Stopped, 14).unwrap();
    let id = format!("dlq-{failed}");
    assert_eq!(store.get_dlq(&id, 15).unwrap().status, "open");
    let request = ReplayRequest {
        from_failed_node: true,
        ..Default::default()
    };
    let mut changed = request.clone();
    changed.override_input = Some(serde_json::from_value(json!({"origin":"different"})).unwrap());
    assert!(matches!(
        store.replay_dlq(&id, changed, 16),
        Err(Error::Conflict(_))
    ));
    store
        .publish(Publication {
            workflow: graph(2, 9),
            expected_revision: Some(1),
            version_note: None,
        })
        .unwrap();
    assert!(matches!(
        store.replay_dlq(&id, request.clone(), 17),
        Err(Error::Conflict(_))
    ));
    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let count: i64 = control
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
    store
        .publish(Publication {
            workflow: graph(1, 9),
            expected_revision: Some(2),
            version_note: None,
        })
        .unwrap();
    let (_, replay) = store.replay_dlq(&id, request, 18).unwrap();
    let resumed = store.claim("external", 19).unwrap().unwrap();
    assert_eq!(resumed.run_id, replay);
    assert_eq!(resumed.node.id, "set");
    assert_eq!(resumed.input["saved_value"], json!(1));
}

#[path = "durable/phase177.rs"]
mod phase177;

#[path = "durable/phase178.rs"]
mod phase178;

#[path = "durable/phase179.rs"]
mod phase179;

/// A run that stops at a wait of one minute, armed at 10 ms.
fn held_at_a_wait(db: &mut SqliteStore) -> i64 {
    db.publish(Publication {
        workflow: serde_json::from_value(json!({
            "schema_version":4,"id":"demo","name":"Held",
            "nodes":[{"id":"start","kind":"manual"},
                     {"id":"pause","kind":"wait","wait_ms":60_000},
                     {"id":"after","kind":"set","fields":{"went_on":true}}],
            "edges":[{"from":"start","from_port":"main","to":"pause"},
                     {"from":"pause","from_port":"main","to":"after"}]
        }))
        .unwrap(),
        expected_revision: None,
        version_note: None,
    })
    .unwrap();
    let run = db.submit(admission(None), 0).unwrap().run_id;
    assert!(tick(db, &PureExecutor, "w1", || 5).unwrap());
    assert!(tick(db, &PureExecutor, "w1", || 10).unwrap());
    assert!(!tick(db, &PureExecutor, "w1", || 11).unwrap());
    let view = db.run(run).unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    assert_eq!(
        (view.state.as_str(), pause.state.as_str()),
        ("running", "sleeping")
    );
    run
}

fn kinds_of(db: &SqliteStore, run: i64, node: &str) -> Vec<String> {
    db.events(run, 0, 100)
        .unwrap()
        .iter()
        .filter(|event| event.node_id.as_deref() == Some(node))
        .map(|event| event.kind.clone())
        .collect()
}

#[test]
fn a_call_ends_a_wait_before_its_time_and_hands_its_body_on() {
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);

    let view = db
        .resume_wait(run, "pause", Some(json!({"order": 41, "ok": true})), 2_000)
        .unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    assert_eq!(pause.state, "succeeded");
    assert_eq!(pause.timer_state.as_deref(), Some("resumed"));
    // What the step was given goes on, and beside it what ended the wait.
    assert_eq!(pause.output.as_ref().unwrap()["origin"], json!("fixture"));
    assert_eq!(
        pause.output.as_ref().unwrap()["resumed"],
        json!({"by": "call", "at_ms": 2_000, "body": {"order": 41, "ok": true}})
    );
    assert_eq!(
        kinds_of(&db, run, "pause"),
        [
            "step.claimed",
            "step.wait_armed",
            "step.wait_resumed",
            "step.succeeded"
        ]
    );
    let resumed = db
        .events(run, 0, 100)
        .unwrap()
        .into_iter()
        .find(|event| event.kind == "step.wait_resumed")
        .unwrap();
    assert_eq!((resumed.time_ms, resumed.wake_ms), (2_000, Some(60_010)));

    // The next step runs now, long before the minute is over, and sees it.
    assert!(tick(&mut db, &PureExecutor, "w1", || 2_001).unwrap());
    let view = db.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["after"]["went_on"], json!(true));
    assert_eq!(view.output["after"]["resumed"]["body"]["order"], json!(41));

    // When the wait's own time comes, nothing happens a second time.
    assert!(!tick(&mut db, &PureExecutor, "w1", || 60_010).unwrap());
    assert!(!tick(&mut db, &PureExecutor, "w1", || 90_000).unwrap());
    assert_eq!(
        kinds_of(&db, run, "pause"),
        [
            "step.claimed",
            "step.wait_armed",
            "step.wait_resumed",
            "step.succeeded"
        ]
    );
    assert_eq!(
        kinds_of(&db, run, "after"),
        ["step.claimed", "step.succeeded"]
    );
}

#[test]
fn a_wait_is_ended_once_and_only_while_it_waits() {
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);
    let events = |db: &SqliteStore| db.events(run, 0, 100).unwrap().len();
    let before = events(&db);
    let conflict = |result: reddington::model::Result<reddington::model::RunView>| {
        assert!(
            matches!(result, Err(Error::Conflict(_))),
            "{:?}",
            result.err()
        );
    };

    // Not a wait, not yet reached, not a step, not a run, not an id.
    conflict(db.resume_wait(run, "start", None, 100));
    conflict(db.resume_wait(run, "after", None, 100));
    conflict(db.resume_wait(run, "nowhere", None, 100));
    assert!(matches!(
        db.resume_wait(run + 1, "pause", None, 100),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        db.resume_wait(run, "not an id", None, 100),
        Err(Error::Invalid(_))
    ));
    assert_eq!(events(&db), before);
    let view = db.run(run).unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    assert_eq!(
        (pause.state.as_str(), pause.timer_state.as_deref()),
        ("sleeping", Some("pending"))
    );

    // With no body, the step says so; a second call changes nothing.
    let view = db.resume_wait(run, "pause", None, 200).unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    assert_eq!(
        pause.output.as_ref().unwrap()["resumed"],
        json!({"by": "call", "at_ms": 200, "body": null})
    );
    let after_first = events(&db);
    conflict(db.resume_wait(run, "pause", Some(json!({"again": true})), 300));
    assert_eq!(events(&db), after_first);
    assert!(tick(&mut db, &PureExecutor, "w1", || 301).unwrap());
    assert!(!tick(&mut db, &PureExecutor, "w1", || 302).unwrap());
    let view = db.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.output["after"]["resumed"]["body"], json!(null));
    conflict(db.resume_wait(run, "pause", None, 400));
}

#[test]
fn a_wait_that_ended_by_itself_or_was_cancelled_is_not_ended_by_a_call() {
    // Its time came first.
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);
    assert!(tick(&mut db, &PureExecutor, "w1", || 60_010).unwrap());
    assert!(matches!(
        db.resume_wait(run, "pause", Some(json!({"late": true})), 60_011),
        Err(Error::Conflict(_))
    ));
    let view = db.run(run).unwrap();
    assert_eq!(view.state, "succeeded");
    assert!(view.output["after"].get("resumed").is_none());
    assert_eq!(
        kinds_of(&db, run, "pause"),
        [
            "step.claimed",
            "step.wait_armed",
            "step.wait_elapsed",
            "step.succeeded"
        ]
    );

    // The run was cancelled while it waited: it stays cancelled.
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);
    db.cancel(run, 500).unwrap();
    assert!(matches!(
        db.resume_wait(run, "pause", None, 501),
        Err(Error::Conflict(_))
    ));
    let view = db.run(run).unwrap();
    assert_eq!(view.state, "cancelled");
    assert!(view.steps.iter().all(|step| step.state != "ready"));
    assert!(!tick(&mut db, &PureExecutor, "w1", || 60_010).unwrap());
}

/// The worker is late: the wait's time has come and nothing has ended it yet.
/// The time wins. A call at that instant or after it changes nothing, and
/// the wait ends by its time as if the call had never been made.
#[test]
fn a_call_at_or_after_the_waits_time_is_refused_and_the_time_ends_it() {
    for late in [60_010, 60_011, 90_000] {
        let path = Database::new();
        let mut db = path.open();
        let run = held_at_a_wait(&mut db);
        let before = db.run(run).unwrap();
        let events_before = db.events(run, 0, 100).unwrap().len();

        // No tick in between: the timer is still pending when the call comes.
        let refused = db.resume_wait(run, "pause", Some(json!({"late": true})), late);
        match refused {
            Err(Error::Conflict(reason)) => assert_eq!(
                reason,
                "this wait's time has come: it carries on by itself, and a call no longer ends it"
            ),
            other => panic!("a call at {late} was not refused: {other:?}"),
        }
        // Nothing changed: the step still sleeps on its pending timer.
        let view = db.run(run).unwrap();
        let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
        assert_eq!(
            (view.state.as_str(), pause.state.as_str()),
            ("running", "sleeping")
        );
        assert_eq!(pause.timer_state.as_deref(), Some("pending"));
        assert_eq!(pause.output, None);
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::to_value(&before).unwrap()
        );
        assert_eq!(db.events(run, 0, 100).unwrap().len(), events_before);
        // A second late call is refused the same way.
        assert!(matches!(
            db.resume_wait(run, "pause", None, late),
            Err(Error::Conflict(_))
        ));

        // The worker comes back: the wait ends by its time, once.
        assert!(tick(&mut db, &PureExecutor, "w1", || late + 1).unwrap());
        assert!(!tick(&mut db, &PureExecutor, "w1", || late + 2).unwrap());
        let view = db.run(run).unwrap();
        assert_eq!(view.state, "succeeded");
        let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
        assert_eq!(pause.timer_state.as_deref(), Some("resumed"));
        assert!(pause.output.as_ref().unwrap().get("resumed").is_none());
        assert_eq!(view.output["after"]["went_on"], json!(true));
        assert!(view.output["after"].get("resumed").is_none());
        assert_eq!(
            kinds_of(&db, run, "pause"),
            [
                "step.claimed",
                "step.wait_armed",
                "step.wait_elapsed",
                "step.succeeded"
            ]
        );
        assert_eq!(
            kinds_of(&db, run, "after"),
            ["step.claimed", "step.succeeded"]
        );
        // And a call after that is refused as for any wait that is over.
        assert!(matches!(
            db.resume_wait(run, "pause", Some(json!({"late": true})), late + 3),
            Err(Error::Conflict(_))
        ));
    }

    // A millisecond before its time, the call still ends it.
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);
    let view = db
        .resume_wait(run, "pause", Some(json!({"just": "in time"})), 60_009)
        .unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    assert_eq!(
        pause.output.as_ref().unwrap()["resumed"],
        json!({"by": "call", "at_ms": 60_009, "body": {"just": "in time"}})
    );
    assert!(tick(&mut db, &PureExecutor, "w1", || 60_010).unwrap());
    assert!(!tick(&mut db, &PureExecutor, "w1", || 60_011).unwrap());
    assert_eq!(
        kinds_of(&db, run, "pause"),
        [
            "step.claimed",
            "step.wait_armed",
            "step.wait_resumed",
            "step.succeeded"
        ]
    );
}

#[test]
fn what_a_call_hands_a_wait_is_kept_without_secrets() {
    let path = Database::new();
    let mut db = path.open();
    let run = held_at_a_wait(&mut db);
    // Built here so that the repository holds no key-shaped text.
    let key = format!("sk-{}", "a1B2c3D4".repeat(5));
    let view = db
        .resume_wait(
            run,
            "pause",
            Some(json!({"note": format!("use {key} for it"), "n": 2})),
            700,
        )
        .unwrap();
    let pause = view.steps.iter().find(|s| s.node_id == "pause").unwrap();
    let kept = serde_json::to_string(pause.output.as_ref().unwrap()).unwrap();
    assert!(!kept.contains(&key), "{kept}");
    assert_eq!(
        pause.output.as_ref().unwrap()["resumed"]["body"]["n"],
        json!(2)
    );
}
