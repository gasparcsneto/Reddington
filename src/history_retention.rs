//! Opt-in keep times for history the Studio would otherwise keep for ever:
//! chat threads, traces of what ran, the audit log, and what runs carried.
//!
//! Nothing here is on unless the operator sets a keep time. With none set,
//! `purge_history` deletes nothing and the Studio remembers everything, as
//! it always did.
//!
//! What a keep time removes is whole rows past their age, oldest first, a
//! bounded number per pass so one pass never holds the store for long. What
//! is deliberately left alone, whatever its age:
//!
//! - pinned chat threads, which the user asked to keep;
//! - dead-letter entries still open, which wait for someone to act;
//! - runs that have not ended.
//!
//! A run past its keep time is not removed like the rest: it keeps its row
//! and loses its input and outputs. `crate::run_expiry` says what goes.
//!
//! Every pass that removes something writes one audit entry per workspace
//! with the counts, in the same transaction as the deletes: either both
//! happen or neither does. The entry holds numbers, never content.
use crate::model::Result;
use crate::sqlite::SqliteStore;
use crate::studio_audit::AuditDraft;
use crate::studio_workspaces::DEFAULT_WORKSPACE;
use rusqlite::params;
use serde_json::json;
use std::collections::BTreeMap;

const DAY_MS: i64 = 86_400_000;

/// Keep times in milliseconds. `None` keeps that class for ever.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// Chat threads that are not pinned, by their last activity.
    pub chat_ms: Option<i64>,
    /// Agent step traces, trigger history, notifications, channel messages,
    /// closed dead-letter entries, and arena, eval and workflow test runs.
    pub trace_ms: Option<i64>,
    /// Audit events.
    pub audit_ms: Option<i64>,
    /// The input and outputs of runs, by when the run ended.
    pub run_ms: Option<i64>,
    /// The input and outputs of runs, by how many runs ended after it:
    /// the runs that ended last, this many, keep theirs.
    pub run_count: Option<u64>,
}

impl Policy {
    pub fn from_days(chat: Option<u64>, trace: Option<u64>, audit: Option<u64>) -> Self {
        let ms = |days: Option<u64>| days.map(|days| days as i64 * DAY_MS);
        Self {
            chat_ms: ms(chat),
            trace_ms: ms(trace),
            audit_ms: ms(audit),
            run_ms: None,
            run_count: None,
        }
    }

    /// The same policy with a keep time for what runs carried.
    pub fn with_run_days(mut self, days: Option<u64>) -> Self {
        self.run_ms = days.map(|days| days as i64 * DAY_MS);
        self
    }

    /// The same policy with a number of ended runs whose content is kept.
    pub fn with_run_count(mut self, runs: Option<u64>) -> Self {
        self.run_count = runs;
        self
    }

    pub fn is_off(&self) -> bool {
        self.chat_ms.is_none()
            && self.trace_ms.is_none()
            && self.audit_ms.is_none()
            && self.run_ms.is_none()
            && self.run_count.is_none()
    }

    /// The policy as shown in `/api/system/health`: days (and a number of
    /// runs), or `null` for "kept for ever".
    pub fn days(&self) -> serde_json::Value {
        let days = |ms: Option<i64>| ms.map(|ms| ms / DAY_MS);
        json!({
            "chat_days": days(self.chat_ms),
            "trace_days": days(self.trace_ms),
            "audit_days": days(self.audit_ms),
            "run_days": days(self.run_ms),
            "run_count": self.run_count,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Chat,
    Trace,
    Audit,
}

/// One table a keep time applies to. Every field is a constant of this
/// module: no SQL here is built from data.
struct Rule {
    class: Class,
    table: &'static str,
    /// The column that says how old a row is.
    stamp: &'static str,
    /// Rows that match are eligible; the rest stay whatever their age.
    eligible: &'static str,
    /// SQL giving the row's workspace, for the audit entry.
    workspace: &'static str,
}

const RULES: &[Rule] = &[
    Rule {
        class: Class::Chat,
        table: "chat_sessions",
        stamp: "updated_at",
        eligible: "pinned=0",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "run_agent_steps",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "trigger_events",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "notifications",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "channel_messages",
        stamp: "created_ms",
        eligible: "1",
        workspace: "'default'",
    },
    Rule {
        class: Class::Trace,
        table: "dlq_entries",
        stamp: "updated_at",
        eligible: "status<>'open'",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "arena_runs",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "eval_runs",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Trace,
        table: "workflow_test_runs",
        stamp: "created_at",
        // The release gate reads these: they stay while the workflow is held to its tests.
        eligible: "NOT EXISTS(SELECT 1 FROM published_apps AS app WHERE app.workflow_id=workflow_test_runs.workflow_id AND app.require_tests=1)",
        workspace: "workspace_id",
    },
    Rule {
        class: Class::Audit,
        table: "audit_events",
        stamp: "created_at",
        eligible: "1",
        workspace: "workspace_id",
    },
];

/// A workspace id that is safe to file an audit entry under.
fn known_workspace(workspace: String) -> String {
    if crate::studio_workspaces::resolve_workspace_id(Some(&workspace))
        .is_ok_and(|id| id == workspace)
    {
        workspace
    } else {
        DEFAULT_WORKSPACE.to_owned()
    }
}

/// Tables a keep time covers, for documentation and tests.
pub fn covered_tables() -> Vec<&'static str> {
    RULES.iter().map(|rule| rule.table).collect()
}

/// What one pass removed: rows per table, in total.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Purged {
    pub rows: BTreeMap<&'static str, usize>,
}

impl Purged {
    pub fn total(&self) -> usize {
        self.rows.values().sum()
    }
}

impl SqliteStore {
    /// Removes history past its keep time, at most `batch` rows per table.
    /// Rows left over go in the next pass. With no keep time set, by the
    /// instance or by a workflow, this counts the revisions and writes nothing.
    pub fn purge_history(&mut self, now: i64, policy: &Policy, batch: usize) -> Result<Purged> {
        if batch == 0 {
            return Ok(Purged::default());
        }
        // Which workflows ask for a keep time of their own, and which of
        // their runs are past it: plain reads, before any lock is taken.
        crate::workflow_run_keep::refresh(&self.connection, &mut self.workflow_run_keep)?;
        let found = if self.workflow_run_keep.any() {
            Some(crate::workflow_run_keep::find(
                &self.connection,
                &self.workflow_run_keep,
                now,
                batch,
            )?)
        } else {
            None
        };
        if policy.is_off() && found.as_ref().is_none_or(|found| found.due.is_empty()) {
            // Nothing to remove: no transaction. What the look learned is kept.
            if let Some(found) = found {
                self.workflow_run_keep = found.next;
            }
            return Ok(Purged::default());
        }
        let due_by_workflow: &[(i64, String)] = found.as_ref().map_or(&[], |found| &found.due);
        let previous: i64 = self
            .connection
            .query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
        self.connection.pragma_update(None, "secure_delete", 1)?;
        let outcome = match self.connection.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => {
                let outcome =
                    self.purge_history_in_transaction(now, policy, batch, due_by_workflow);
                let closed = match &outcome {
                    Ok(_) => self.connection.execute_batch("COMMIT"),
                    Err(_) => self.connection.execute_batch("ROLLBACK"),
                };
                if closed.is_err() {
                    // A commit that failed leaves the transaction open: end it, changing nothing.
                    let _ = self.connection.execute_batch("ROLLBACK");
                }
                outcome.and_then(|purged| Ok(closed.map(|()| purged)?))
            }
            Err(error) => Err(error.into()),
        };
        // Whatever happened, the connection goes back to how it deletes otherwise.
        let _ = self
            .connection
            .pragma_update(None, "secure_delete", previous);
        let (purged, progress) = outcome?;
        // Committed: the next pass starts where this one ended.
        if let Some(progress) = progress {
            self.run_expiry = progress;
        }
        if let Some(found) = found {
            self.workflow_run_keep = found.next;
        }
        if purged.total() > 0 {
            // Best effort: a reader in another process can keep the log from being emptied now.
            let _ = self
                .connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok(purged)
    }

    fn purge_history_in_transaction(
        &mut self,
        now: i64,
        policy: &Policy,
        batch: usize,
        due_by_workflow: &[(i64, String)],
    ) -> Result<(Purged, Option<crate::run_expiry::Progress>)> {
        let mut purged = Purged::default();
        // workspace -> table -> rows
        let mut by_workspace: BTreeMap<String, BTreeMap<&'static str, usize>> = BTreeMap::new();
        for rule in RULES {
            let keep = match rule.class {
                Class::Chat => policy.chat_ms,
                Class::Trace => policy.trace_ms,
                Class::Audit => policy.audit_ms,
            };
            let Some(keep) = keep else { continue };
            let cutoff = now - keep;
            let picked = format!(
                "SELECT rowid FROM {table} WHERE {stamp} < ?1 AND {eligible} ORDER BY {stamp} LIMIT ?2",
                table = rule.table,
                stamp = rule.stamp,
                eligible = rule.eligible,
            );
            let counts: Vec<(String, usize)> = {
                let mut statement = self.connection.prepare(&format!(
                    "SELECT {workspace}, COUNT(*) FROM {table} WHERE rowid IN ({picked}) GROUP BY 1",
                    workspace = rule.workspace,
                    table = rule.table,
                ))?;
                statement
                    .query_map(params![cutoff, batch as i64], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
                    })?
                    .collect::<rusqlite::Result<_>>()?
            };
            if counts.is_empty() {
                continue;
            }
            if rule.table == "chat_sessions" {
                // Messages go with their thread; count them, per workspace, before they do.
                let messages: Vec<(String, usize)> = {
                    let mut statement = self.connection.prepare(&format!(
                        "SELECT s.workspace_id, COUNT(*) FROM chat_messages m
                         JOIN chat_sessions s ON s.id=m.session_id
                         WHERE s.rowid IN ({picked}) GROUP BY 1"
                    ))?;
                    statement
                        .query_map(params![cutoff, batch as i64], |row| {
                            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
                        })?
                        .collect::<rusqlite::Result<_>>()?
                };
                self.connection.execute(
                    &format!(
                        "DELETE FROM chat_messages WHERE session_id IN (
                             SELECT id FROM chat_sessions WHERE rowid IN ({picked}))"
                    ),
                    params![cutoff, batch as i64],
                )?;
                for (workspace, rows) in messages {
                    *purged.rows.entry("chat_messages").or_default() += rows;
                    *by_workspace
                        .entry(known_workspace(workspace))
                        .or_default()
                        .entry("chat_messages")
                        .or_default() += rows;
                }
            }
            let deleted = self.connection.execute(
                &format!(
                    "DELETE FROM {table} WHERE rowid IN ({picked})",
                    table = rule.table
                ),
                params![cutoff, batch as i64],
            )?;
            purged.rows.insert(rule.table, deleted);
            for (workspace, rows) in counts {
                *by_workspace
                    .entry(known_workspace(workspace))
                    .or_default()
                    .entry(rule.table)
                    .or_default() += rows;
            }
        }
        // Runs keep their row: what a pass counts for them is runs whose
        // content it removed.
        let mut progress = None;
        // A run is due when it is past the keep time or over the count,
        // whichever is set; with both, whichever comes first.
        let by_age = policy.run_ms.map(|keep| now - keep);
        let by_count = match policy.run_count {
            Some(runs) => crate::run_expiry::count_cutoff(&self.connection, runs)?,
            None => None,
        };
        if policy.run_ms.is_some() || policy.run_count.is_some() {
            // With neither bound reached (fewer runs than the count), nothing ended before this.
            let cutoff = by_age.max(by_count).unwrap_or(i64::MIN);
            let pass =
                crate::run_expiry::expire(&self.connection, self.run_expiry, now, cutoff, batch)?;
            for workspace in pass.workspaces {
                *purged.rows.entry("runs").or_default() += 1;
                *by_workspace
                    .entry(known_workspace(workspace))
                    .or_default()
                    .entry("runs")
                    .or_default() += 1;
            }
            progress = Some(pass.next);
        }
        // Runs whose own workflow asked for less than the instance keeps.
        // After the pass above, in the same transaction: a run it took is
        // marked and is not taken twice.
        // workspace -> runs
        let mut asked_by_workflow: BTreeMap<String, usize> = BTreeMap::new();
        if !due_by_workflow.is_empty() {
            let taken = crate::workflow_run_keep::take(&self.connection, due_by_workflow, now)?;
            for workspace in taken {
                let workspace = known_workspace(workspace);
                *purged.rows.entry("runs").or_default() += 1;
                *by_workspace
                    .entry(workspace.clone())
                    .or_default()
                    .entry("runs")
                    .or_default() += 1;
                *asked_by_workflow.entry(workspace).or_default() += 1;
            }
        }
        for (workspace, rows) in by_workspace {
            let total: usize = rows.values().sum();
            self.record_audit(
                AuditDraft {
                    workspace_id: &workspace,
                    entity_type: "workspace",
                    entity_id: "history-retention",
                    entity_name: "History retention",
                    action: "delete",
                    summary: &format!("Retention removed {total} records past their keep time"),
                    metadata: {
                        let mut metadata = json!({
                            "removed": rows,
                            "policy": policy.days(),
                            "by": "retention policy",
                        });
                        // How many of the runs went by their workflow's own setting.
                        if let Some(runs) = asked_by_workflow.get(&workspace) {
                            metadata["runs_by_workflow_setting"] = json!(runs);
                        }
                        metadata
                    },
                },
                now,
            )?;
        }
        Ok((purged, progress))
    }
}
