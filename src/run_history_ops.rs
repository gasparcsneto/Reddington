//! Workspace-scoped saved history filters and operator maintenance of retained runs.
use crate::model::{Error, Node, NodeKind, Result, valid_id};
use crate::sqlite::{
    SqliteStore, check_admission, decode, encode, open_run_count, revision, seed_run,
};
use crate::studio_triggers::{HistoryQuery, MAX_HISTORY, history_filters};
use crate::workflow_loop::{LoopActionKind, LoopMode};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

mod diagnostics;
pub use diagnostics::RunDiagnostics;
pub(crate) use diagnostics::require_run_diagnostics_scope;

const MAX_PRESETS: u32 = 32;
const MAX_TARGETS: usize = 1000;
const STEP_SIZE: u32 = 12;
const PREVIEW_LIFETIME_MS: i64 = 900_000;
const MAX_PENDING_ACTIONS: u32 = 8;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_history_presets (
             workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
             actor TEXT NOT NULL,
             id TEXT NOT NULL,
             name TEXT NOT NULL,
             filters TEXT NOT NULL,
             generation INTEGER NOT NULL,
             PRIMARY KEY(workspace_id,actor,id)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS run_history_removed (
             run_id INTEGER PRIMARY KEY REFERENCES runs(id),
             workspace_id TEXT NOT NULL,
             operator TEXT NOT NULL,
             removed_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS run_history_actions (
             id INTEGER PRIMARY KEY,
             workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
             actor TEXT NOT NULL,
             request_key TEXT NOT NULL,
             request TEXT NOT NULL,
             expected INTEGER NOT NULL,
             kind TEXT NOT NULL CHECK (kind IN ('remove','replay')),
             created_ms INTEGER NOT NULL,
             started_ms INTEGER,
             UNIQUE(workspace_id,actor,request_key)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS run_history_targets (
             action_id INTEGER NOT NULL REFERENCES run_history_actions(id) ON DELETE CASCADE,
             run_id INTEGER NOT NULL REFERENCES runs(id),
             state TEXT NOT NULL CHECK (state IN ('pending','done','refused')),
             new_run_id INTEGER REFERENCES runs(id),
             reason TEXT,
             PRIMARY KEY(action_id,run_id)
         ) STRICT;
         CREATE INDEX IF NOT EXISTS run_history_pending ON run_history_targets(action_id,run_id)
             WHERE state='pending';",
    )?;
    diagnostics::migrate(tx)
}

#[derive(Serialize)]
pub struct HistoryPreset {
    pub id: String,
    pub name: String,
    pub filters: HistoryQuery,
    pub generation: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveHistoryPreset {
    pub name: String,
    pub filters: String,
    pub expected_generation: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveHistoryPreset {
    pub expected_generation: i64,
}

fn check_scope(workspace: &str, actor: &str) -> Result<()> {
    if !valid_id(workspace)
        || !(actor == "local-operator" || actor.strip_prefix('@').is_some_and(valid_id))
    {
        return Err(Error::Invalid("invalid run history scope".into()));
    }
    Ok(())
}

fn history_preset(
    db: &Connection,
    workspace: &str,
    actor: &str,
    id: &str,
) -> Result<Option<HistoryPreset>> {
    let stored: Option<(String, String, i64)> = db
        .query_row(
            "SELECT name,filters,generation FROM run_history_presets
         WHERE workspace_id=?1 AND actor=?2 AND id=?3",
            params![workspace, actor, id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    stored
        .map(|(name, raw, generation)| {
            Ok(HistoryPreset {
                id: id.to_owned(),
                name,
                filters: decode(&raw)?,
                generation,
            })
        })
        .transpose()
}

impl SqliteStore {
    pub fn history_presets(&self, workspace: &str, actor: &str) -> Result<Vec<HistoryPreset>> {
        check_scope(workspace, actor)?;
        self.require_workspace(workspace)?;
        let mut query = self.connection.prepare(
            "SELECT id,name,filters,generation FROM run_history_presets
             WHERE workspace_id=?1 AND actor=?2 ORDER BY name,id",
        )?;
        let stored = query
            .query_map(params![workspace, actor], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get::<_, String>(2)?,
                    row.get(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        stored
            .into_iter()
            .map(|(id, name, raw, generation)| {
                Ok(HistoryPreset {
                    id,
                    name,
                    filters: decode(&raw)?,
                    generation,
                })
            })
            .collect()
    }

    pub fn save_history_preset(
        &mut self,
        workspace: &str,
        actor: &str,
        id: &str,
        update: SaveHistoryPreset,
    ) -> Result<HistoryPreset> {
        check_scope(workspace, actor)?;
        let name = update.name.trim();
        if !valid_id(id)
            || name.is_empty()
            || name.chars().count() > 64
            || name.chars().any(char::is_control)
            || update.filters.len() > 4096
        {
            return Err(Error::Invalid("invalid run history preset".into()));
        }
        crate::workflow_nodes::reject_secret_value(&serde_json::json!(name))?;
        let filters = scoped_filters(&update.filters, workspace)?;
        self.require_workspace(workspace)?;
        let tx = self.write()?;
        let probe = HistoryQuery {
            limit: Some(1),
            ..filters.clone()
        };
        Self::read_run_history(&tx, &probe)?;
        let previous = history_preset(&tx, workspace, actor, id)?;
        if previous.as_ref().map(|filter| filter.generation) != update.expected_generation {
            return Err(Error::Conflict(
                "saved filter changed in another editor".into(),
            ));
        }
        if previous.is_none() {
            let count: u32 = tx.query_row(
                "SELECT COUNT(*) FROM run_history_presets WHERE workspace_id=?1 AND actor=?2",
                params![workspace, actor],
                |row| row.get(0),
            )?;
            if count >= MAX_PRESETS {
                return Err(Error::Capacity);
            }
        }
        let generation = previous.map_or(Ok(1), |filter| {
            filter
                .generation
                .checked_add(1)
                .filter(|next| *next <= crate::model::MAX_JSON_REVISION)
                .ok_or(Error::Capacity)
        })?;
        tx.execute(
            "INSERT INTO run_history_presets(workspace_id,actor,id,name,filters,generation)
             VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(workspace_id,actor,id)
             DO UPDATE SET name=excluded.name,filters=excluded.filters,generation=excluded.generation",
            params![workspace, actor, id, name, encode(&filters)?, generation],
        )?;
        tx.commit()?;
        Ok(HistoryPreset {
            id: id.to_owned(),
            name: name.to_owned(),
            filters,
            generation,
        })
    }

    pub fn remove_history_preset(
        &mut self,
        workspace: &str,
        actor: &str,
        id: &str,
        generation: i64,
    ) -> Result<()> {
        check_scope(workspace, actor)?;
        if !valid_id(id) || generation < 1 {
            return Err(Error::Invalid("invalid run history preset".into()));
        }
        let tx = self.write()?;
        let found = history_preset(&tx, workspace, actor, id)?.ok_or(Error::NotFound)?;
        if found.generation != generation {
            return Err(Error::Conflict(
                "saved filter changed in another editor".into(),
            ));
        }
        tx.execute(
            "DELETE FROM run_history_presets WHERE workspace_id=?1 AND actor=?2 AND id=?3",
            params![workspace, actor, id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryActionKind {
    Remove,
    Replay,
}

impl HistoryActionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Remove => "remove",
            Self::Replay => "replay",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartHistoryAction {
    pub request_key: String,
    pub kind: HistoryActionKind,
    pub filters: Option<String>,
    pub run_ids: Option<Vec<i64>>,
}

#[derive(Serialize)]
#[serde(tag = "selection", rename_all = "snake_case")]
enum Selection {
    Runs { ids: Vec<i64> },
    Filters { filters: Box<HistoryQuery> },
}

#[derive(Serialize)]
pub struct HistoryAction {
    pub id: i64,
    pub kind: String,
    pub total: i64,
    pub started: bool,
    pub pending: i64,
    pub done: i64,
    pub refused: i64,
    pub issues: Vec<ActionIssue>,
}

#[derive(Serialize)]
pub struct ActionIssue {
    pub run_id: i64,
    pub reason: String,
}

fn scoped_filters(raw: &str, workspace: &str) -> Result<HistoryQuery> {
    if raw.len() > 4096 {
        return Err(Error::Invalid("run history filters are too long".into()));
    }
    let mut filters = history_filters(Some(raw))?;
    if filters.before.is_some()
        || filters.limit.is_some()
        || filters
            .workspace_id
            .as_deref()
            .is_some_and(|scope| scope != workspace)
        || filters
            .workflow_id
            .as_deref()
            .is_some_and(|id| !valid_id(id))
    {
        return Err(Error::Invalid(
            "select filters for this workspace without a page cursor".into(),
        ));
    }
    filters.workspace_id = Some(workspace.to_owned());
    Ok(filters)
}

fn source_info(db: &Connection, id: i64, workspace: &str) -> Result<Option<(String, bool)>> {
    Ok(db
        .query_row(
            "SELECT r.state, r.finished_ms IS NOT NULL
         FROM runs r JOIN workflows w ON w.id=r.workflow_id
         WHERE r.id=?1 AND COALESCE(w.workspace_id,'default')=?2",
            params![id, workspace],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

fn selection_ids(db: &Connection, selection: &Selection, workspace: &str) -> Result<Vec<i64>> {
    match selection {
        Selection::Runs { ids } => {
            for id in ids {
                source_info(db, *id, workspace)?.ok_or(Error::NotFound)?;
            }
            Ok(ids.clone())
        }
        Selection::Filters { filters } => {
            let mut filters = filters.as_ref().clone();
            filters.limit = Some(MAX_HISTORY);
            let mut targets = Vec::new();
            loop {
                let page = SqliteStore::read_run_history(db, &filters)?;
                let last_page = page.len() < MAX_HISTORY as usize;
                let next = page.last().map(|row| row.run_id);
                targets.extend(page.into_iter().map(|row| row.run_id));
                if targets.len() > MAX_TARGETS {
                    return Err(Error::Invalid(
                        "narrow the filters to at most 1000 matching runs".into(),
                    ));
                }
                if last_page {
                    return Ok(targets);
                }
                filters.before = next;
            }
        }
    }
}

fn action(db: &Connection, id: i64, workspace: &str, actor: &str) -> Result<HistoryAction> {
    let (kind, total, started, pending, done, refused) = db
        .query_row(
            "SELECT a.kind,a.expected,a.started_ms IS NOT NULL,
                COUNT(*) FILTER (WHERE t.state='pending'),
                COUNT(*) FILTER (WHERE t.state='done'),
                COUNT(*) FILTER (WHERE t.state='refused')
         FROM run_history_actions a LEFT JOIN run_history_targets t ON t.action_id=a.id
         WHERE a.id=?1 AND a.workspace_id=?2 AND a.actor=?3 GROUP BY a.id",
            params![id, workspace, actor],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    let mut rows = db.prepare(
        "SELECT run_id, reason FROM run_history_targets
         WHERE action_id=?1 AND state='refused' ORDER BY run_id LIMIT 12",
    )?;
    let issues = rows
        .query_map([id], |row| {
            Ok(ActionIssue {
                run_id: row.get(0)?,
                reason: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(HistoryAction {
        id,
        kind,
        total,
        started,
        pending,
        done,
        refused,
        issues,
    })
}

#[derive(Debug)]
enum Operation {
    Done(Option<i64>),
    Refused(&'static str),
    Busy,
}

fn has_blocking_effects(tx: &Connection, run: i64, kind: HistoryActionKind) -> Result<bool> {
    let replaying = kind == HistoryActionKind::Replay;
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_dispatch_receipts
                  WHERE run_id=?1 AND (state IN ('started','indeterminate')
                         OR (?2 AND state='acknowledged')))
             OR EXISTS(SELECT 1 FROM effects
                  WHERE run_id=?1 AND (state IN ('awaiting_approval','queued','leased')
                         OR failure IN ('lease_expired_outcome_unknown','transport_outcome_unknown')
                         OR (?2 AND state='confirmed')))",
        params![run, replaying],
        |row| row.get(0),
    )?)
}

fn remove_run(
    tx: &Transaction<'_>,
    run: i64,
    workspace: &str,
    actor: &str,
    now: i64,
) -> Result<Operation> {
    let already: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM run_history_removed WHERE run_id=?1)",
        [run],
        |row| row.get(0),
    )?;
    if already {
        return Ok(Operation::Done(None));
    }
    if has_blocking_effects(tx, run, HistoryActionKind::Remove)? {
        return Ok(Operation::Refused("unresolved external effects"));
    }
    if crate::run_expiry::expired_ms(tx, run)?.is_none() {
        let allowed: bool = tx.query_row(
            concat!(
                "SELECT ",
                crate::run_expiry::may_go!(),
                " FROM runs r WHERE r.id=?1"
            ),
            [run],
            |row| row.get(0),
        )?;
        if !allowed {
            return Ok(Operation::Refused("execution data is still needed"));
        }
        crate::run_expiry::remove(tx, run, now)?;
    }
    tx.execute("DELETE FROM run_annotations WHERE run_id=?1", [run])?;
    tx.execute("DELETE FROM run_tags WHERE run_id=?1", [run])?;
    tx.execute("DELETE FROM run_metadata WHERE run_id=?1", [run])?;
    tx.execute("DELETE FROM run_manual_baselines WHERE run_id=?1", [run])?;
    tx.execute(
        "INSERT INTO run_history_removed(run_id,workspace_id,operator,removed_ms)
         VALUES(?1,?2,?3,?4)",
        params![run, workspace, actor, now],
    )?;
    crate::sqlite::event(tx, run, None, "run.history_removed", now)?;
    Ok(Operation::Done(None))
}

fn supports_bulk_replay(node: &Node) -> bool {
    match node.kind {
        NodeKind::Manual
        | NodeKind::Trigger
        | NodeKind::Set
        | NodeKind::Condition
        | NodeKind::Switch
        | NodeKind::Join
        | NodeKind::Wait
        | NodeKind::Transform
        | NodeKind::Batch
        | NodeKind::Guardrail => true,
        NodeKind::Loop => node.loop_node.as_ref().is_some_and(|binding| {
            binding.action_kind == LoopActionKind::Template && binding.mode == LoopMode::Sequential
        }),
        _ => false,
    }
}

fn replay_run(tx: &Transaction<'_>, run: i64, now: i64) -> Result<Operation> {
    let request = match SqliteStore::read_replay_request(tx, run) {
        Ok(request) => request,
        Err(Error::Conflict(_)) => return Ok(Operation::Refused("execution cannot be replayed")),
        Err(error) => return Err(error),
    };
    let selected = revision(tx, &request.workflow_id, request.revision)?;
    if has_blocking_effects(tx, run, HistoryActionKind::Replay)? {
        return Ok(Operation::Refused("prior effects need reconciliation"));
    }
    // Preserve the original allowlist. Graphs with a newly admitted template
    // loop must not also restart a Wait that could issue a new callback.
    let has_loop = selected
        .workflow
        .nodes
        .iter()
        .any(|node| node.kind == NodeKind::Loop);
    if crate::permission::workflow_blocks_execution(&selected.workflow)
        || selected.workflow.nodes.iter().any(|node| {
            !supports_bulk_replay(node)
                || (has_loop && node.kind == NodeKind::Wait && node.wait_for_signal)
        })
    {
        return Ok(Operation::Refused(
            "bulk replay requires a local workflow without effects",
        ));
    }
    if let Err(error) = check_admission(&selected, None) {
        return match error {
            Error::Invalid(_) | Error::Conflict(_) | Error::Forbidden => {
                Ok(Operation::Refused("the saved workflow cannot be admitted"))
            }
            other => Err(other),
        };
    }
    if selected.workflow.item_mode {
        crate::workflow_items::validate_input(&request.input, request.stop_after.as_deref())?;
    }
    if open_run_count(tx)? >= crate::model::MAX_OPEN_RUNS {
        return Ok(Operation::Busy);
    }
    if !crate::run_month::admit(tx, &request.workflow_id, now)? {
        return Ok(Operation::Refused("workspace run budget reached"));
    }
    let input = encode(&request.input)?;
    let replay = seed_run(tx, &request, &selected, &input, now, Some(run))?;
    crate::permission::settle_run(tx, replay, now)?;
    Ok(Operation::Done(Some(replay)))
}

impl SqliteStore {
    pub fn start_history_action(
        &mut self,
        workspace: &str,
        actor: &str,
        request: StartHistoryAction,
        now: i64,
    ) -> Result<HistoryAction> {
        check_scope(workspace, actor)?;
        self.require_workspace(workspace)?;
        if !valid_id(&request.request_key) {
            return Err(Error::Invalid("invalid run history action key".into()));
        }
        let selection = match (request.run_ids, request.filters) {
            (Some(mut ids), None)
                if !ids.is_empty() && ids.len() <= MAX_TARGETS && ids.iter().all(|id| *id > 0) =>
            {
                ids.sort_unstable();
                if ids.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err(Error::Invalid("a run is selected more than once".into()));
                }
                Selection::Runs { ids }
            }
            (None, Some(raw)) => Selection::Filters {
                filters: Box::new(scoped_filters(&raw, workspace)?),
            },
            _ => {
                return Err(Error::Invalid(
                    "select runs or provide one set of filters".into(),
                ));
            }
        };
        let signature = encode(&(request.kind, &selection))?;
        let tx = self.write()?;
        let existing: Option<(i64, String)> = tx
            .query_row(
                "SELECT id,request FROM run_history_actions
             WHERE workspace_id=?1 AND actor=?2 AND request_key=?3",
                params![workspace, actor, request.request_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, held)) = existing {
            if held != signature {
                return Err(Error::Conflict(
                    "action key belongs to a different selection".into(),
                ));
            }
            return action(&tx, id, workspace, actor);
        }
        let pending: u32 = tx.query_row(
            "SELECT COUNT(*) FROM run_history_actions a
             WHERE a.workspace_id=?1 AND a.actor=?2 AND (a.started_ms IS NOT NULL OR a.created_ms>?3)
                AND EXISTS(SELECT 1 FROM run_history_targets t WHERE t.action_id=a.id AND t.state='pending')",
            params![workspace, actor, now.saturating_sub(PREVIEW_LIFETIME_MS)],
            |row| row.get(0),
        )?;
        if pending >= MAX_PENDING_ACTIONS {
            return Err(Error::Capacity);
        }
        let ids = selection_ids(&tx, &selection, workspace)?;
        if ids.is_empty() {
            return Err(Error::Invalid("no runs match this selection".into()));
        }
        tx.execute(
            "INSERT INTO run_history_actions(workspace_id,actor,request_key,request,expected,kind,created_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![workspace,actor,request.request_key,signature,ids.len(),request.kind.as_str(),now],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut insert = tx.prepare(
                "INSERT INTO run_history_targets(action_id,run_id,state,reason)
                 VALUES(?1,?2,?3,?4)",
            )?;
            for run in ids {
                let (state, ended) = source_info(&tx, run, workspace)?.ok_or(Error::NotFound)?;
                let reason = if !ended {
                    Some("run was still active during selection")
                } else if request.kind == HistoryActionKind::Replay && state != "dead_letter" {
                    Some("bulk replay only applies to failed runs")
                } else {
                    None
                };
                insert.execute(params![
                    id,
                    run,
                    if reason.is_some() {
                        "refused"
                    } else {
                        "pending"
                    },
                    reason
                ])?;
            }
        }
        let created = action(&tx, id, workspace, actor)?;
        tx.commit()?;
        Ok(created)
    }

    pub fn history_actions(&self, workspace: &str, actor: &str) -> Result<Vec<HistoryAction>> {
        check_scope(workspace, actor)?;
        let mut query = self.connection.prepare(
            "SELECT id FROM run_history_actions
             WHERE workspace_id=?1 AND actor=?2 ORDER BY id DESC LIMIT 20",
        )?;
        let ids = query
            .query_map(params![workspace, actor], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ids.into_iter()
            .map(|id| action(&self.connection, id, workspace, actor))
            .collect()
    }

    pub fn history_action(&self, workspace: &str, actor: &str, id: i64) -> Result<HistoryAction> {
        check_scope(workspace, actor)?;
        action(&self.connection, id, workspace, actor)
    }

    pub fn advance_history_action(
        &mut self,
        workspace: &str,
        actor: &str,
        id: i64,
        supervised: bool,
        now: i64,
    ) -> Result<HistoryAction> {
        check_scope(workspace, actor)?;
        let tx = self.write()?;
        let prior = action(&tx, id, workspace, actor)?;
        let removing = prior.kind == "remove";
        if !removing && supervised {
            return Err(Error::Forbidden);
        }
        if prior.pending != 0 {
            let allowed = tx.execute(
                "UPDATE run_history_actions SET started_ms=COALESCE(started_ms,?2)
                 WHERE id=?1 AND (started_ms IS NOT NULL OR created_ms>?3)",
                params![id, now, now.saturating_sub(PREVIEW_LIFETIME_MS)],
            )?;
            if allowed != 1 {
                return Err(Error::Conflict("history action preview expired".into()));
            }
        }
        let ids = {
            let mut pending = tx.prepare(
                "SELECT run_id FROM run_history_targets
                 WHERE action_id=?1 AND state='pending' ORDER BY run_id LIMIT ?2",
            )?;
            pending
                .query_map(params![id, STEP_SIZE], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for run in ids {
            let outcome = match source_info(&tx, run, workspace)? {
                None => Operation::Refused("run left this workspace"),
                Some((_, false)) => Operation::Refused("run is still active"),
                Some(_) if removing => remove_run(&tx, run, workspace, actor, now)?,
                Some((state, true)) if state == "dead_letter" => replay_run(&tx, run, now)?,
                Some(_) => Operation::Refused("bulk replay only applies to failed runs"),
            };
            let (state, new_run, reason) = match outcome {
                Operation::Done(id) => ("done", id, None),
                Operation::Refused(message) => ("refused", None, Some(message)),
                Operation::Busy => break,
            };
            tx.execute(
                "UPDATE run_history_targets SET state=?3,new_run_id=?4,reason=?5
                 WHERE action_id=?1 AND run_id=?2 AND state='pending'",
                params![id, run, state, new_run, reason],
            )?;
        }
        let updated = action(&tx, id, workspace, actor)?;
        tx.commit()?;
        Ok(updated)
    }
}
