//! The Studio's scoped control plane for one persisted run.
use super::{HistoryActionKind, check_scope, has_blocking_effects, supports_bulk_replay};
use crate::access_roles::StudioRole;
use crate::model::{Error, NodeKind, Result, Revision, Workflow, valid_id};
use crate::sqlite::{SqliteStore, check_admission, encode, open_run_count, revision, seed_run};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

pub(super) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    // Keep just the digest of the intent and the two run identities. Normal
    // run retention clears payloads without reopening an admitted intent.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_diagnostic_replays (
             workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
             actor TEXT NOT NULL,
             request_key BLOB NOT NULL,
             source_run_id INTEGER NOT NULL REFERENCES runs(id),
             replay_run_id INTEGER NOT NULL REFERENCES runs(id),
             PRIMARY KEY (workspace_id,actor,request_key)
         ) STRICT;",
    )?;
    Ok(())
}

#[derive(Serialize)]
pub struct RunDiagnostics {
    run_id: i64,
    workflow_id: String,
    workspace_id: String,
    revision: i64,
    state: String,
    source: String,
    attempt: Option<u32>,
    waiting: bool,
    can_cancel: bool,
    replay: DiagnosticReplay,
}

#[derive(Serialize)]
struct DiagnosticReplay {
    eligible: bool,
    reason: Option<&'static str>,
}

struct DiagnosticSource {
    workflow_id: String,
    revision: i64,
    state: String,
    source: String,
    attempt: Option<u32>,
    waiting: bool,
}

pub(crate) fn require_run_diagnostics_scope(
    db: &Connection,
    run: i64,
    workspace: &str,
) -> Result<()> {
    if !valid_id(workspace) {
        return Err(Error::Invalid("invalid workspace id".into()));
    }
    // Respect preserved admission scopes where we have them. Older runs
    // without one use the same workflow scope as the Studio history.
    let found = db.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM runs r JOIN workflows w ON w.id=r.workflow_id
             WHERE r.id=?1 AND COALESCE(w.workspace_id,'default')=?2
               AND (r.reuse_workspace_id IS NULL OR r.reuse_workspace_id=?2)
               AND NOT EXISTS(SELECT 1 FROM chat_run_origins o
                              WHERE o.run_id=r.id AND o.workspace_id<>?2)
               AND NOT EXISTS(SELECT 1 FROM run_history_removed h WHERE h.run_id=r.id))",
        params![run, workspace],
        |row| row.get::<_, bool>(0),
    )?;
    if !found {
        return Err(Error::NotFound);
    }
    Ok(())
}

fn diagnostic_source(db: &Connection, run: i64) -> Result<DiagnosticSource> {
    db.query_row(
        "SELECT r.workflow_id, r.revision, r.state, r.trigger_source, r.replay_of IS NOT NULL,
                EXISTS(SELECT 1 FROM chat_run_origins o WHERE o.run_id=r.id),
                (SELECT MAX(NULLIF(s.attempt,0)) FROM steps s WHERE s.run_id=r.id),
                EXISTS(SELECT 1 FROM workflow_wait_timers t WHERE t.run_id=r.id AND t.state='pending')
         FROM runs r WHERE r.id=?1",
        [run],
        |row| {
            let trigger: Option<String> = row.get(3)?;
            let replayed: bool = row.get(4)?;
            let chat: bool = row.get(5)?;
            let state: String = row.get(2)?;
            let waiting = state == "waiting_human" || row.get(7)?;
            let source = if chat {
                "workflow_chat"
            } else if replayed {
                "replay"
            } else {
                match trigger.as_deref() {
                    None | Some("manual") => "manual",
                    Some(kind @ ("schedule" | "webhook" | "api" | "form" | "chat" | "mcp" | "mcp_tool" | "error")) => kind,
                    _ => "other",
                }
            };
            Ok(DiagnosticSource {
                workflow_id: row.get(0)?,
                revision: row.get(1)?,
                state,
                source: source.to_owned(),
                attempt: row.get(6)?,
                waiting,
            })
        },
    )
    .map_err(Into::into)
}

/// The diagnostic path intentionally excludes callbacks and error workflows,
/// even when the history batch operation could admit the original graph.
fn diagnostic_local_workflow(workflow: &Workflow) -> bool {
    workflow.error_workflow_id.is_none()
        && !crate::permission::workflow_blocks_execution(workflow)
        && workflow.nodes.iter().all(|node| {
            supports_bulk_replay(node) && !(node.kind == NodeKind::Wait && node.wait_for_signal)
        })
}

type DiagnosticReplayPlan = std::result::Result<Revision, &'static str>;

fn diagnostic_replay_plan(
    db: &Connection,
    run: i64,
    source: &DiagnosticSource,
) -> Result<DiagnosticReplayPlan> {
    if crate::workflow_human_input::run_is_open(&source.state) {
        return Ok(Err("run_open"));
    }
    let external_mail = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM notify_email_receipts
                       WHERE run_id=?1 AND state IN ('started','unknown','sent'))",
        [run],
        |row| row.get::<_, bool>(0),
    )?;
    if has_blocking_effects(db, run, HistoryActionKind::Replay)? || external_mail {
        return Ok(Err("effects_need_reconciliation"));
    }
    if !matches!(
        source.state.as_str(),
        "succeeded" | "dead_letter" | "cancelled"
    ) || crate::run_expiry::expired_ms(db, run)?.is_some()
    {
        return Ok(Err("source_unavailable"));
    }
    match crate::workflow_checkpoint_resume::require_not_continuation(db, run) {
        Ok(()) => {}
        Err(Error::Conflict(_)) => return Ok(Err("source_unavailable")),
        Err(error) => return Err(error),
    }
    let selected = revision(db, &source.workflow_id, Some(source.revision))?;
    if !diagnostic_local_workflow(&selected.workflow) {
        return Ok(Err("unsupported_workflow"));
    }
    match check_admission(&selected, None) {
        Ok(()) => Ok(Ok(selected)),
        Err(Error::Invalid(_) | Error::Conflict(_) | Error::Forbidden) => {
            Ok(Err("unsupported_workflow"))
        }
        Err(error) => Err(error),
    }
}

impl SqliteStore {
    pub fn require_run_diagnostics_scope(&self, run: i64, workspace: &str) -> Result<()> {
        require_run_diagnostics_scope(&self.connection, run, workspace)
    }

    pub fn run_can_detach(&self, run: i64, workspace: &str) -> Result<bool> {
        let tx = self.connection.unchecked_transaction()?;
        require_run_diagnostics_scope(&tx, run, workspace)?;
        let (workflow_id, number) = tx.query_row(
            "SELECT workflow_id,revision FROM runs WHERE id=?1",
            [run],
            |row| Ok((row.get::<_, String>(0)?, row.get(1)?)),
        )?;
        let selected = revision(&tx, &workflow_id, Some(number))?;
        Ok(diagnostic_local_workflow(&selected.workflow))
    }

    pub fn run_diagnostics(
        &self,
        run: i64,
        workspace: &str,
        role: StudioRole,
        supervision: bool,
    ) -> Result<RunDiagnostics> {
        let tx = self.connection.unchecked_transaction()?;
        require_run_diagnostics_scope(&tx, run, workspace)?;
        let source = diagnostic_source(&tx, run)?;
        let reason = if role != StudioRole::Owner {
            Some("owner_required")
        } else if supervision {
            Some("supervision_required")
        } else {
            diagnostic_replay_plan(&tx, run, &source)?.err()
        };
        let can_cancel =
            role >= StudioRole::Editor && crate::workflow_human_input::run_is_open(&source.state);
        Ok(RunDiagnostics {
            run_id: run,
            workflow_id: source.workflow_id,
            workspace_id: workspace.to_owned(),
            revision: source.revision,
            state: source.state,
            source: source.source,
            attempt: source.attempt,
            waiting: source.waiting,
            can_cancel,
            replay: DiagnosticReplay {
                eligible: reason.is_none(),
                reason,
            },
        })
    }

    pub fn replay_diagnostic_run(
        &mut self,
        source_run: i64,
        workspace: &str,
        actor: &str,
        key: &str,
        now: i64,
    ) -> Result<i64> {
        check_scope(workspace, actor)?;
        if !valid_id(key) {
            return Err(Error::Invalid("invalid replay intent".into()));
        }
        let request_key = Sha256::digest(key.as_bytes());
        let tx = self.write()?;
        require_run_diagnostics_scope(&tx, source_run, workspace)?;
        let prior: Option<(i64, i64)> = tx
            .query_row(
                "SELECT source_run_id,replay_run_id FROM run_diagnostic_replays
                 WHERE workspace_id=?1 AND actor=?2 AND request_key=?3",
                params![workspace, actor, &request_key[..]],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((source, replay)) = prior {
            if source != source_run {
                return Err(Error::Conflict("replay_intent_conflict".into()));
            }
            require_run_diagnostics_scope(&tx, replay, workspace)?;
            return Ok(replay);
        }
        let source = diagnostic_source(&tx, source_run)?;
        let selected = match diagnostic_replay_plan(&tx, source_run, &source)? {
            Ok(selected) => selected,
            Err(reason) => return Err(Error::Conflict(reason.into())),
        };
        let request = Self::read_replay_request(&tx, source_run)?;
        if open_run_count(&tx)? >= crate::model::MAX_OPEN_RUNS {
            return Err(Error::Capacity);
        }
        if !crate::run_month::admit(&tx, &request.workflow_id, now)? {
            return Err(Error::Conflict("workspace_run_budget_reached".into()));
        }
        let input = encode(&request.input)?;
        let replay = seed_run(&tx, &request, &selected, &input, now, Some(source_run))?;
        crate::workflow_partial_run::record_workspace(&tx, replay)?;
        crate::sqlite::event(&tx, replay, None, "run.replayed", now)?;
        crate::permission::settle_run(&tx, replay, now)?;
        tx.execute(
            "INSERT INTO run_diagnostic_replays(workspace_id,actor,request_key,source_run_id,replay_run_id)
             VALUES (?1,?2,?3,?4,?5)",
            params![workspace, actor, &request_key[..], source_run, replay],
        )?;
        tx.commit()?;
        Ok(replay)
    }

    pub fn cancel_diagnostic_run(&mut self, run: i64, workspace: &str, now: i64) -> Result<()> {
        let tx = self.write()?;
        require_run_diagnostics_scope(&tx, run, workspace)?;
        let state: String = tx.query_row("SELECT state FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })?;
        if state != "cancelled" {
            if !crate::workflow_human_input::run_is_open(&state) {
                return Err(Error::Conflict(
                    "run has already reached a terminal state".into(),
                ));
            }
            crate::sqlite::cancel_open_run(&tx, run, now)?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod diagnostics_tests {
    use super::*;
    use crate::model::{Publication, StartRun};
    use crate::ports::{ExecutionQueue, WorkflowStore};
    use serde_json::json;
    use std::sync::{Arc, Barrier};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn publish(store: &mut SqliteStore, previous: Option<i64>, name: &str) {
        store
            .publish(Publication {
                workflow: serde_json::from_value(json!({
                    "schema_version": 1, "id": "diagnostic-fixture", "name": name,
                    "nodes": [{"id": "start", "kind": "manual"}], "edges": []
                }))
                .unwrap(),
                expected_revision: previous,
                version_note: None,
            })
            .unwrap();
    }

    fn create_run(store: &mut SqliteStore) -> i64 {
        store
            .submit(
                StartRun {
                    workflow_id: "diagnostic-fixture".into(),
                    input: serde_json::from_value(json!({"fixture": "saved input"})).unwrap(),
                    idempotency_key: None,
                    revision: None,
                    stop_after: None,
                },
                10,
            )
            .unwrap()
            .run_id
    }

    #[test]
    fn scope_and_authority_gate_run_information_and_actions() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        publish(&mut store, None, "Fixture");
        let run = create_run(&mut store);
        store
            .create_studio_workspace(
                serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap(),
                11,
            )
            .unwrap();
        assert!(matches!(
            store.run_diagnostics(run, "other", StudioRole::Owner, false),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            store.cancel_diagnostic_run(run, "other", 12),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            store.replay_diagnostic_run(run, "other", "@owner", "intent", 13),
            Err(Error::NotFound)
        ));

        let readable = store
            .run_diagnostics(run, "default", StudioRole::Viewer, false)
            .unwrap();
        let sanitized = serde_json::to_value(readable).unwrap();
        assert_eq!(sanitized["replay"]["reason"], "owner_required");
        assert_eq!(sanitized["can_cancel"], false);
        assert!(sanitized.get("input").is_none());
        assert!(sanitized.get("output").is_none());
        assert!(sanitized.get("receipts").is_none());

        // Cancel a leased step and prove it cannot later publish work.
        let claim = store.claim("worker", 14).unwrap().unwrap();
        store.cancel_diagnostic_run(run, "default", 15).unwrap();
        assert!(matches!(
            store.finish(&claim, &Default::default(), 16),
            Err(Error::StaleLease)
        ));
        let diagnosed = store
            .run_diagnostics(run, "default", StudioRole::Owner, false)
            .unwrap();
        assert_eq!(diagnosed.state, "cancelled");
        assert_eq!(diagnosed.attempt, Some(1));
        assert!(diagnosed.replay.eligible);

        // Moving a manually admitted workflow does not silently move its
        // saved inputs or the diagnostic's permission to replay them.
        store
            .assign_workflow_workspace("diagnostic-fixture", "other")
            .unwrap();
        assert!(matches!(
            store.run_diagnostics(run, "other", StudioRole::Owner, false),
            Err(Error::NotFound)
        ));
    }

    #[test]
    fn started_indeterminate_and_acknowledged_effects_block_diagnostic_replay() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        publish(&mut store, None, "Fixture");
        let run = create_run(&mut store);
        store.cancel_diagnostic_run(run, "default", 20).unwrap();
        store
            .connection
            .execute(
                "INSERT INTO workflow_dispatch_receipts(operation_id,run_id,node_id,workflow_id,
                    workspace_id,revision,epoch,attempt,position,tool,state,started_ms)
                 VALUES ('fixture',?1,'start','diagnostic-fixture','default',1,1,1,0,
                         'http_request','started',11)",
                [run],
            )
            .unwrap();
        for state in ["started", "indeterminate", "acknowledged"] {
            store
                .connection
                .execute("UPDATE workflow_dispatch_receipts SET state=?1", [state])
                .unwrap();
            let diagnosed = store
                .run_diagnostics(run, "default", StudioRole::Owner, false)
                .unwrap();
            assert_eq!(diagnosed.replay.reason, Some("effects_need_reconciliation"));
            assert!(matches!(
                store.replay_diagnostic_run(run, "default", "@owner", "intent", 21),
                Err(Error::Conflict(reason)) if reason == "effects_need_reconciliation"
            ));
        }
        assert!(matches!(store.run(run + 1), Err(Error::NotFound)));
    }

    #[test]
    fn concurrent_same_intent_keeps_original_revision_and_input_across_reopen() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "reddington-diagnostics-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("workflows.sqlite");
        let mut first = SqliteStore::open(&path).unwrap();
        publish(&mut first, None, "Original");
        let run = create_run(&mut first);
        first.cancel_diagnostic_run(run, "default", 20).unwrap();
        publish(&mut first, Some(1), "Edited");
        let another = create_run(&mut first);
        first.cancel_diagnostic_run(another, "default", 25).unwrap();

        let barrier = Arc::new(Barrier::new(2));
        let callers = [first, SqliteStore::open(&path).unwrap()].map(|mut store| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store
                    .replay_diagnostic_run(run, "default", "@owner", "same-intent", 30)
                    .unwrap()
            })
        });
        let [replay, concurrent] = callers.map(|thread| thread.join().unwrap());
        assert_eq!(replay, concurrent);
        let mut reopened = SqliteStore::open(&path).unwrap();
        assert_eq!(
            reopened
                .replay_diagnostic_run(run, "default", "@owner", "same-intent", 40)
                .unwrap(),
            replay
        );
        assert!(matches!(
            reopened.replay_diagnostic_run(another, "default", "@owner", "same-intent", 41),
            Err(Error::Conflict(reason)) if reason == "replay_intent_conflict"
        ));
        assert!(matches!(reopened.run(replay + 1), Err(Error::NotFound)));
        let produced = reopened.run(replay).unwrap();
        assert_eq!(produced.revision, 1);
        assert_eq!(produced.replay_of, Some(run));
        assert_eq!(produced.input, reopened.run(run).unwrap().input);
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
