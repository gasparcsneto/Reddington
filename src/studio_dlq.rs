//! Dead-letter queue capture, replay, and error-workflow fallback.
use crate::model::{Error, Payload, Result, StartRun, valid_id, validate_payload};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::{SqliteStore, decode, encode, finish_step};
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 47;
const _: () = assert!(SCHEMA_VERSION > crate::workspace_tables::SCHEMA_VERSION);
const MAX_LIST: u32 = 200;
const DEFAULT_LIST: u32 = 50;
pub const ERROR_HANDLER_FLAG: &str = "_reddington_error_handler";
const REPLAY_EVENT: &str = "run.dlq_replay";

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS dlq_entries (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    run_id INTEGER NOT NULL UNIQUE,
    source TEXT NOT NULL CHECK(source IN ('manual','webhook','cron','api','app')),
    failed_node_id TEXT,
    failed_node_kind TEXT,
    error_message TEXT NOT NULL,
    input_payload_json TEXT NOT NULL,
    node_outputs_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('open','replayed','dismissed')),
    replayed_run_id INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS dlq_entries_workspace
    ON dlq_entries(workspace_id, status, created_at DESC, id);
CREATE INDEX IF NOT EXISTS dlq_entries_workflow
    ON dlq_entries(workflow_id, status, created_at DESC);
-- A failed run whose entry a person deleted. Without it the next sweep would
-- find the run without an entry, add it again and start its error workflow
-- once more.
CREATE TABLE IF NOT EXISTS dlq_removed_runs (
    run_id INTEGER PRIMARY KEY,
    removed_at INTEGER NOT NULL
) STRICT;
PRAGMA user_version=47;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DlqEntry {
    pub id: String,
    pub workspace_id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub run_id: i64,
    pub source: String,
    pub failed_node_id: Option<String>,
    pub failed_node_kind: Option<String>,
    pub error_message: String,
    pub input_payload: Value,
    pub node_outputs: Value,
    pub status: String,
    pub replayed_run_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct DlqListQuery {
    pub workspace_id: Option<String>,
    pub status: Option<String>,
    pub workflow_id: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ReplayRequest {
    #[serde(default)]
    pub override_input: Option<Payload>,
    #[serde(default)]
    pub from_failed_node: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReplayResponse {
    pub ok: bool,
    pub dlq_id: String,
    pub run_id: i64,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_node_id: Option<String>,
}

impl SqliteStore {
    pub fn capture_open_failures(&mut self, now: i64) -> Result<Vec<String>> {
        let run_ids = {
            let mut statement = self.connection.prepare(
                "SELECT id FROM runs
                 WHERE state='dead_letter'
                   AND id NOT IN (SELECT run_id FROM dlq_entries)
                   AND id NOT IN (SELECT run_id FROM dlq_removed_runs)
                 ORDER BY id",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut captured = Vec::new();
        for run_id in run_ids {
            if let Some(id) = self.capture_run_failure(run_id, now)? {
                captured.push(id);
            }
        }
        Ok(captured)
    }

    pub fn capture_run_failure(&mut self, run_id: i64, now: i64) -> Result<Option<String>> {
        let view = match self.run(run_id) {
            Ok(view) => view,
            Err(Error::NotFound) => return Ok(None),
            Err(error) => return Err(error),
        };
        if view.state != "dead_letter" {
            return Ok(None);
        }
        if self.dlq_entry_for_run(run_id)?.is_some() {
            return Ok(None);
        }
        let removed: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM dlq_removed_runs WHERE run_id=?1)",
            [run_id],
            |row| row.get(0),
        )?;
        if removed {
            return Ok(None);
        }
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
        let failed = view
            .steps
            .iter()
            .find(|step| step.state == "dead_letter")
            .or_else(|| view.steps.iter().find(|step| step.failure.is_some()));
        let failed_node_id = failed.map(|step| step.node_id.clone());
        let failed_node_kind = failed_node_id.as_ref().and_then(|id| {
            workflow
                .node(id)
                .map(|node| format!("{:?}", node.kind).to_ascii_lowercase())
        });
        let error_message = failed
            .and_then(|step| step.failure.clone())
            .unwrap_or_else(|| "workflow run failed".into());
        let mut outputs = serde_json::Map::new();
        for step in &view.steps {
            if let Some(output) = &step.output {
                outputs.insert(step.node_id.clone(), Value::Object(output.clone()));
            }
        }
        let source = self.run_dlq_source(run_id)?;
        let id = format!("dlq-{run_id}");
        self.connection.execute(
            "INSERT INTO dlq_entries(
                id, workspace_id, workflow_id, workflow_name, run_id, source,
                failed_node_id, failed_node_kind, error_message, input_payload_json,
                node_outputs_json, status, replayed_run_id, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,'open',NULL,?12,?12)",
            params![
                id,
                workspace_id,
                view.workflow_id,
                workflow.name,
                run_id,
                source,
                failed_node_id,
                failed_node_kind,
                clip_error(&error_message),
                encode(&view.input)?,
                serde_json::to_string(&Value::Object(outputs)).unwrap_or_else(|_| "{}".into()),
                now
            ],
        )?;
        self.maybe_trigger_error_workflow(&workflow, &view, &error_message, failed_node_id, now)?;
        Ok(Some(id))
    }

    pub fn list_dlq(&mut self, query: &DlqListQuery, now: i64) -> Result<Vec<DlqEntry>> {
        self.capture_open_failures(now)?;
        self.reconcile_dlq_replays(None, now)?;
        let workspace = query
            .workspace_id
            .as_deref()
            .map(|value| resolve_workspace_id(Some(value)))
            .transpose()?;
        if let Some(workspace_id) = &workspace {
            self.require_workspace(workspace_id)?;
        }
        if let Some(status) = query.status.as_deref()
            && !matches!(status, "open" | "replayed" | "dismissed")
        {
            return Err(Error::Invalid("invalid DLQ status".into()));
        }
        if let Some(workflow_id) = query.workflow_id.as_deref()
            && !valid_id(workflow_id)
        {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let limit = query.limit.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let mut statement = self.connection.prepare(
            "SELECT id, workspace_id, workflow_id, workflow_name, run_id, source,
                    failed_node_id, failed_node_kind, error_message, input_payload_json,
                    node_outputs_json, status, replayed_run_id, created_at, updated_at
             FROM dlq_entries
             WHERE (?1 IS NULL OR workspace_id=?1)
               AND (?2 IS NULL OR status=?2)
               AND (?3 IS NULL OR workflow_id=?3)
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![workspace, query.status, query.workflow_id, limit],
            row_entry,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_dlq(&mut self, id: &str, now: i64) -> Result<DlqEntry> {
        self.capture_open_failures(now)?;
        self.reconcile_dlq_replays(Some(id), now)?;
        self.dlq_entry(id)
    }

    pub fn dismiss_dlq(&mut self, id: &str, now: i64) -> Result<DlqEntry> {
        let entry = self.dlq_entry(id)?;
        crate::workflow_checkpoint_resume::require_not_continuation(
            &self.connection,
            entry.run_id,
        )?;
        if entry.status == "dismissed" {
            return Ok(entry);
        }
        self.connection.execute(
            "UPDATE dlq_entries SET status='dismissed', updated_at=?2 WHERE id=?1",
            params![id, now.max(entry.created_at)],
        )?;
        let dismissed = self.dlq_entry(id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &dismissed.workspace_id,
                entity_type: "dlq",
                entity_id: &dismissed.id,
                entity_name: &dismissed.workflow_name,
                action: "dismiss",
                summary: "Dismissed dead-letter entry",
                metadata: serde_json::json!({
                    "workflow_id": dismissed.workflow_id,
                    "run_id": dismissed.run_id,
                }),
            },
            now,
        );
        Ok(dismissed)
    }

    pub fn delete_dlq(&mut self, id: &str, now: i64) -> Result<()> {
        let tx = self.write()?;
        let run_id: Option<i64> = tx
            .query_row("SELECT run_id FROM dlq_entries WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?;
        let Some(run_id) = run_id else {
            return Err(Error::NotFound);
        };
        // The run stays failed; what goes is its entry, for good.
        tx.execute(
            "INSERT OR IGNORE INTO dlq_removed_runs(run_id, removed_at) VALUES(?1, ?2)",
            params![run_id, now],
        )?;
        tx.execute("DELETE FROM dlq_entries WHERE id=?1", [id])?;
        tx.execute(
            "DELETE FROM dlq_removed_runs WHERE run_id NOT IN (SELECT id FROM runs)",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn replay_dlq(
        &mut self,
        id: &str,
        request: ReplayRequest,
        now: i64,
    ) -> Result<(ReplayResponse, i64)> {
        let entry = self.dlq_entry(id)?;
        if entry.status == "dismissed" {
            return Err(Error::Conflict(
                "dismissed DLQ entries cannot be replayed".into(),
            ));
        }
        let input = match request.override_input {
            Some(payload) => payload,
            None => decode(
                &serde_json::to_string(&entry.input_payload).unwrap_or_else(|_| "{}".into()),
            )?,
        };
        validate_payload(&input)?;
        let stop_after = self.replayed_stop(&entry)?;
        let admission =
            self.submit_linked_replay(&entry, input, stop_after, request.from_failed_node, now)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &entry.workspace_id,
                entity_type: "dlq",
                entity_id: &entry.id,
                entity_name: &entry.workflow_name,
                action: "replay",
                summary: "Replayed dead-letter entry",
                metadata: serde_json::json!({
                    "workflow_id": entry.workflow_id,
                    "run_id": admission.run_id,
                }),
            },
            now,
        );
        Ok((
            ReplayResponse {
                ok: false,
                dlq_id: entry.id,
                run_id: admission.run_id,
                state: "queued".into(),
                error: None,
                failed_node_id: entry.failed_node_id,
            },
            admission.run_id,
        ))
    }

    pub fn settle_dlq_replay(&mut self, id: &str, run_id: i64, now: i64) -> Result<ReplayResponse> {
        let view = self.run(run_id)?;
        if view.state == "succeeded" {
            // A successful replay does not undo a later operator dismissal
            // or deletion. The run result is independent of the entry state.
            self.connection.execute(
                "UPDATE dlq_entries
                 SET status='replayed', replayed_run_id=?2, updated_at=MAX(updated_at,?3)
                 WHERE id=?1 AND status!='dismissed'
                   AND (replayed_run_id IS NULL OR replayed_run_id<?2)",
                params![id, run_id, now],
            )?;
            return Ok(ReplayResponse {
                ok: true,
                dlq_id: id.to_owned(),
                run_id,
                state: view.state,
                error: None,
                failed_node_id: None,
            });
        }
        if !matches!(view.state.as_str(), "dead_letter" | "cancelled" | "failed") {
            // Not over yet: nothing failed, and nothing is settled.
            return Ok(ReplayResponse {
                ok: false,
                dlq_id: id.to_owned(),
                run_id,
                state: view.state,
                error: Some(
                    "the replay is still running; this entry is settled when it ends".into(),
                ),
                failed_node_id: None,
            });
        }
        let _ = self.capture_run_failure(run_id, now)?;
        let failed = view
            .steps
            .iter()
            .find(|step| step.state == "dead_letter")
            .cloned();
        Ok(ReplayResponse {
            ok: false,
            dlq_id: id.to_owned(),
            run_id,
            state: view.state,
            error: failed
                .as_ref()
                .and_then(|step| step.failure.clone())
                .or(Some("replay failed".into())),
            failed_node_id: failed.map(|step| step.node_id),
        })
    }

    /// Best-effort projection after a worker has committed a step. The
    /// run's durable link is the authority, not the HTTP request or watcher.
    pub(crate) fn settle_linked_replay_success(&mut self, run_id: i64, now: i64) -> Result<()> {
        let source: Option<i64> = self
            .connection
            .query_row(
                "SELECT replay_of FROM runs WHERE id=?1 AND state='succeeded'
                   AND replay_of IS NOT NULL
                   AND EXISTS(SELECT 1 FROM events WHERE run_id=?1 AND kind=?2)",
                params![run_id, REPLAY_EVENT],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(source) = source {
            self.connection.execute(
                "UPDATE dlq_entries
                 SET status='replayed', replayed_run_id=?2, updated_at=MAX(updated_at,?3)
                 WHERE run_id=?1 AND status!='dismissed'
                   AND (replayed_run_id IS NULL OR replayed_run_id<?2)",
                params![source, run_id, now],
            )?;
        }
        Ok(())
    }

    /// Repair a missed projection on the next entry/list read, including
    /// after restart. Ordinary run replays lack the explicit DLQ marker.
    fn reconcile_dlq_replays(&mut self, id: Option<&str>, now: i64) -> Result<()> {
        self.connection.execute(
            "WITH latest AS MATERIALIZED (
                SELECT r.replay_of AS source, MAX(r.id) AS replay
                FROM runs r JOIN dlq_entries d ON d.run_id=r.replay_of
                WHERE r.state='succeeded' AND d.status!='dismissed'
                  AND (?1 IS NULL OR d.id=?1)
                  AND (d.replayed_run_id IS NULL OR r.id>d.replayed_run_id)
                  AND EXISTS(SELECT 1 FROM events e WHERE e.run_id=r.id AND e.kind=?2)
                GROUP BY r.replay_of
             )
             UPDATE dlq_entries
             SET status='replayed',
                 replayed_run_id=(SELECT replay FROM latest WHERE source=dlq_entries.run_id),
                 updated_at=MAX(updated_at,?3)
             WHERE status!='dismissed' AND run_id IN (SELECT source FROM latest)",
            params![id, REPLAY_EVENT, now],
        )?;
        Ok(())
    }

    /// A replay runs no more than the failed run was asked for: one that
    /// stopped after a node stops after it again. The replay uses the
    /// workflow as it is now, so the node has to be in it still.
    fn replayed_stop(&self, entry: &DlqEntry) -> Result<Option<String>> {
        let Some(node) = crate::workflow_stop_after::target(&self.connection, entry.run_id)? else {
            return Ok(None);
        };
        let workflow = WorkflowStore::revision(self, &entry.workflow_id, None)?.workflow;
        if workflow.node(&node).is_none() {
            return Err(Error::Conflict(format!(
                "the failed run stopped after `{node}`, which the workflow no longer has; run the workflow instead"
            )));
        }
        Ok(Some(node))
    }

    fn submit_linked_replay(
        &mut self,
        entry: &DlqEntry,
        input: Payload,
        stop_after: Option<String>,
        from_failed_node: bool,
        now: i64,
    ) -> Result<crate::model::Admission> {
        let restoration =
            if from_failed_node && let Some(failed_node_id) = entry.failed_node_id.as_deref() {
                let original = self.run(entry.run_id)?;
                let pinned =
                    WorkflowStore::revision(self, &original.workflow_id, Some(original.revision))?;
                let workflow = pinned.workflow;
                let skip = downstream_inclusive(&workflow, failed_node_id);
                Some((original, workflow, skip))
            } else {
                None
            };
        let request = StartRun {
            stop_after,
            workflow_id: entry.workflow_id.clone(),
            input,
            idempotency_key: None,
            revision: None,
        };
        let encoded = encode(&request.input)?;
        let tx = self.write()?;
        // An external worker cannot claim a partially restored run. The
        // admission and every restored ready step commit together.
        let available: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM dlq_entries WHERE id=?1 AND run_id=?2 AND status!='dismissed')",
            params![entry.id, entry.run_id],
            |row| row.get(0),
        )?;
        if !available {
            return Err(Error::Conflict(
                "DLQ entry is no longer available for replay".into(),
            ));
        }
        let selected = crate::sqlite::check_new_run(&tx, &request, None)?;
        if let Some((original, previous, skip)) = &restoration {
            crate::run_expiry::require_content(
                &tx,
                original.id,
                "start a full replay instead of restoring removed outputs",
            )?;
            validate_replay_prefix(
                original,
                previous,
                &selected.workflow,
                skip,
                &request.input,
                entry.failed_node_id.as_deref().ok_or(Error::NotFound)?,
            )?;
        }
        let run_id = crate::sqlite::enqueue_run(
            &tx,
            &request,
            &selected,
            &encoded,
            now,
            Some(entry.run_id),
        )?;
        crate::sqlite::event(&tx, run_id, None, REPLAY_EVENT, now)?;
        if let Some((original, workflow, skip)) = restoration {
            for _ in 0..workflow.nodes.len().saturating_mul(2).max(1) {
                let ready = {
                    let mut statement = tx.prepare(
                        "SELECT node_id FROM steps WHERE run_id=?1 AND state='ready' ORDER BY node_id",
                    )?;
                    let rows = statement.query_map([run_id], |row| row.get::<_, String>(0))?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                let mut progressed = false;
                for node_id in ready {
                    if skip.contains(&node_id) {
                        continue;
                    }
                    let Some(step) = original.steps.iter().find(|step| step.node_id == node_id)
                    else {
                        continue;
                    };
                    if step.state != "succeeded" {
                        continue;
                    }
                    let Some(output) = &step.output else {
                        continue;
                    };
                    finish_step(&tx, run_id, &node_id, output, now)?;
                    progressed = true;
                    break;
                }
                if !progressed {
                    break;
                }
            }
        }
        tx.commit()?;
        self.refresh_delegation_traces(run_id, now)?;
        let _ = self.settle_linked_replay_success(run_id, now);
        Ok(crate::model::Admission {
            run_id,
            revision: selected.revision,
            reused: false,
        })
    }

    fn maybe_trigger_error_workflow(
        &mut self,
        workflow: &crate::model::Workflow,
        view: &crate::model::RunView,
        error: &str,
        failed_node_id: Option<String>,
        now: i64,
    ) -> Result<()> {
        let Some(error_workflow_id) = workflow.error_workflow_id.as_deref() else {
            return Ok(());
        };
        if error_workflow_id == workflow.id {
            return Ok(());
        }
        if view
            .input
            .get(ERROR_HANDLER_FLAG)
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Ok(());
        }
        if WorkflowStore::revision(self, error_workflow_id, None).is_err() {
            return Ok(());
        }
        let mut input = Payload::new();
        input.insert("error".into(), json!(clip_error(error)));
        input.insert(
            "failed_node_id".into(),
            failed_node_id.map(Value::String).unwrap_or(Value::Null),
        );
        input.insert(
            "source_workflow_id".into(),
            Value::String(workflow.id.clone()),
        );
        input.insert("run_id".into(), json!(view.id));
        input.insert("input".into(), Value::Object(view.input.clone()));
        input.insert(ERROR_HANDLER_FLAG.into(), Value::Bool(true));
        if validate_payload(&input).is_err() {
            input.remove("input");
        }
        let _ = ExecutionQueue::submit(
            self,
            StartRun {
                stop_after: None,
                workflow_id: error_workflow_id.to_owned(),
                input,
                idempotency_key: None,
                revision: None,
            },
            now,
        );
        Ok(())
    }

    fn run_dlq_source(&self, run_id: i64) -> Result<String> {
        let source: String = self
            .connection
            .query_row(
                "SELECT COALESCE(trigger_source,'manual') FROM runs WHERE id=?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "manual".into());
        Ok(match source.as_str() {
            "webhook" => "webhook",
            "schedule" | "cron" => "cron",
            "api" => "api",
            "app" => "app",
            _ => "manual",
        }
        .into())
    }

    fn dlq_entry(&self, id: &str) -> Result<DlqEntry> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid DLQ id".into()));
        }
        self.connection
            .query_row(
                "SELECT id, workspace_id, workflow_id, workflow_name, run_id, source,
                        failed_node_id, failed_node_kind, error_message, input_payload_json,
                        node_outputs_json, status, replayed_run_id, created_at, updated_at
                 FROM dlq_entries WHERE id=?1",
                [id],
                row_entry,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn dlq_entry_for_run(&self, run_id: i64) -> Result<Option<DlqEntry>> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, workspace_id, workflow_id, workflow_name, run_id, source,
                        failed_node_id, failed_node_kind, error_message, input_payload_json,
                        node_outputs_json, status, replayed_run_id, created_at, updated_at
                 FROM dlq_entries WHERE run_id=?1",
                [run_id],
                row_entry,
            )
            .optional()?)
    }
}

/// Reusing a saved prefix with changed document inputs or node bindings
/// would silently inject stale results. Require an explicit full replay.
fn validate_replay_prefix(
    original: &crate::model::RunView,
    previous: &crate::model::Workflow,
    selected: &crate::model::Workflow,
    skip: &BTreeSet<String>,
    input: &Payload,
    failed_node: &str,
) -> Result<()> {
    let refuse = || {
        Error::Conflict(
            "partial replay cannot restore a changed input or prefix; start a full replay instead"
                .into(),
        )
    };
    if &original.input != input
        || previous.schema_version != selected.schema_version
        || previous.permission_mode != selected.permission_mode
        || selected.node(failed_node).is_none()
    {
        return Err(refuse());
    }
    for step in &original.steps {
        if step.state != "succeeded" || step.output.is_none() || skip.contains(&step.node_id) {
            continue;
        }
        let id = &step.node_id;
        if previous.node(id) != selected.node(id) {
            return Err(refuse());
        }
        let before: Vec<_> = previous
            .edges
            .iter()
            .filter(|edge| &edge.to == id)
            .collect();
        let after: Vec<_> = selected
            .edges
            .iter()
            .filter(|edge| &edge.to == id)
            .collect();
        if before.len() != after.len() || before.iter().any(|edge| !after.contains(edge)) {
            return Err(refuse());
        }
    }
    Ok(())
}

fn downstream_inclusive(workflow: &crate::model::Workflow, node_id: &str) -> BTreeSet<String> {
    let mut skip = BTreeSet::new();
    let mut pending = vec![node_id.to_owned()];
    while let Some(current) = pending.pop() {
        if !skip.insert(current.clone()) {
            continue;
        }
        for edge in workflow.edges.iter().filter(|edge| edge.from == current) {
            pending.push(edge.to.clone());
        }
    }
    skip
}

fn clip_error(text: &str) -> String {
    text.chars().take(2_000).collect()
}

fn row_entry(row: &Row<'_>) -> rusqlite::Result<DlqEntry> {
    let input: String = row.get(9)?;
    let outputs: String = row.get(10)?;
    Ok(DlqEntry {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        workflow_id: row.get(2)?,
        workflow_name: row.get(3)?,
        run_id: row.get(4)?,
        source: row.get(5)?,
        failed_node_id: row.get(6)?,
        failed_node_kind: row.get(7)?,
        error_message: row.get(8)?,
        input_payload: serde_json::from_str(&input).unwrap_or(Value::Object(Default::default())),
        node_outputs: serde_json::from_str(&outputs).unwrap_or(Value::Object(Default::default())),
        status: row.get(11)?,
        replayed_run_id: row.get(12)?,
        created_at: row.get(13)?,
        updated_at: row.get(14)?,
    })
}
