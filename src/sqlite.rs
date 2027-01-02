use crate::agent::{
    AgentProvider, MAX_MEMORIES_PER_PROFILE, MAX_MEMORY_BYTES, MemoryNote, MemoryRetention,
    MemorySearchPage, RecalledMemory, ToolRegistry, TurnContext, TurnRecord, TurnRequest,
};
use crate::agent_profiles;
use crate::model::{
    Admission, BatchProgress, Claim, EngineStats, Error, Event, LEASE_MS, MAX_ATTEMPTS,
    MAX_OPEN_RUNS, NodeKind, Payload, Publication, Result, Revision, RunSummary, RunView, StartRun,
    StepView, WorkflowSummary, valid_id, validate_payload,
};
use crate::model_providers;
use crate::permission;
use crate::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use crate::skills::{SkillAccess, SkillSelection};
use crate::workflow_conditions::{self, Decision, Port};
use crate::{workflow_batch, workflow_join, workflow_mcp, workflow_wait};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub(crate) const SCHEMA_VERSION: i64 = crate::harness_time::SCHEMA_VERSION;
const MEMORY_RETENTION_LIMIT_MS: i64 = 365 * 24 * 60 * 60 * 1_000;
const MEMORY_PRUNE_BATCH: u32 = 128;
const MEMORY_SEARCH_MAX_QUERY_BYTES: usize = 256;
const MEMORY_SEARCH_MAX_PAGE: usize = 16;

const SCHEMA: &str = "
CREATE TABLE workflows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL
);
CREATE TABLE revisions (
    workflow_id TEXT NOT NULL REFERENCES workflows(id),
    revision INTEGER NOT NULL,
    document TEXT NOT NULL,
    PRIMARY KEY (workflow_id, revision)
);
CREATE TABLE runs (
    id INTEGER PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    idempotency_key TEXT,
    input TEXT NOT NULL,
    state TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    finished_ms INTEGER,
    replay_of INTEGER REFERENCES runs(id),
    UNIQUE (workflow_id, idempotency_key),
    FOREIGN KEY (workflow_id, revision) REFERENCES revisions(workflow_id, revision)
);
CREATE INDEX runs_state ON runs(state);
CREATE TABLE steps (
    run_id INTEGER NOT NULL REFERENCES runs(id),
    node_id TEXT NOT NULL,
    parent_id TEXT,
    state TEXT NOT NULL,
    ready_ms INTEGER NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    epoch INTEGER NOT NULL DEFAULT 0,
    worker TEXT,
    deadline_ms INTEGER,
    output TEXT,
    failure TEXT,
    PRIMARY KEY (run_id, node_id)
);
CREATE INDEX steps_ready ON steps(state, ready_ms, run_id, node_id);
CREATE INDEX steps_leases ON steps(state, deadline_ms, run_id);
CREATE TABLE events (
    sequence INTEGER PRIMARY KEY,
    run_id INTEGER NOT NULL REFERENCES runs(id),
    node_id TEXT,
    kind TEXT NOT NULL,
    time_ms INTEGER NOT NULL
);
CREATE INDEX events_run ON events(run_id, sequence);
PRAGMA user_version=2;
";

const AGENT_SCHEMA: &str = "
CREATE TABLE agent_turns (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    session TEXT NOT NULL,
    request_key TEXT NOT NULL,
    request TEXT NOT NULL,
    input TEXT NOT NULL,
    reply TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    UNIQUE (profile, session,request_key)
);
CREATE INDEX agent_turns_page ON agent_turns(profile,session,id);
CREATE TABLE profile_memory (
    profile TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_ms INTEGER NOT NULL,
    PRIMARY KEY(profile,key)
);
PRAGMA user_version=3;
";

const MEMORY_RETENTION_SCHEMA: &str = "
ALTER TABLE profile_memory ADD COLUMN expires_ms INTEGER
    CHECK(expires_ms IS NULL OR (typeof(expires_ms)='integer' AND expires_ms>updated_ms));
CREATE INDEX profile_memory_expiry ON profile_memory(expires_ms,profile,key)
    WHERE expires_ms IS NOT NULL;
PRAGMA user_version=10;
";

/// How far ahead a running step's lease is kept while its worker reports in.
pub const LEASE_RENEW_MS: i64 = 20_000;

pub struct SqliteStore {
    pub(crate) connection: Connection,
    pub(crate) files_root: PathBuf,
    pub(crate) audit_actor: Option<(String, String)>,
    /// Set in a `reddington worker` process: each claim of a node that
    /// streams model text also stores that attempt's relay `begin`.
    pub(crate) announces_streams: bool,
    /// What the step being settled spent on model calls, handed over by the worker.
    pub(crate) step_spend: Option<crate::run_limits::StepSpend>,
    /// Where this process's passes over runs past their keep time stand.
    pub(crate) run_expiry: crate::run_expiry::Progress,
    /// Which workflows set a keep time of their own, and where its passes stand.
    pub(crate) workflow_run_keep: crate::workflow_run_keep::Progress,
    /// The ceilings of the revisions that had an open run, as the passes over
    /// overdue runs last read them. A revision never changes.
    pub(crate) run_time_limits:
        std::collections::HashMap<(String, i64), crate::run_limits::RunLimits>,
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

pub(crate) fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|error| Error::Storage(error.to_string()))
}

pub(crate) fn decode<T: DeserializeOwned>(value: &str) -> Result<T> {
    serde_json::from_str(value).map_err(|error| Error::Storage(error.to_string()))
}

pub(crate) fn event(
    connection: &Connection,
    run: i64,
    node: Option<&str>,
    kind: &str,
    now: i64,
) -> Result<()> {
    connection.execute(
        "INSERT INTO events (run_id,node_id,kind,time_ms) VALUES (?1,?2,?3,?4)",
        params![run, node, kind, now],
    )?;
    Ok(())
}

pub(crate) fn revision(connection: &Connection, id: &str, number: Option<i64>) -> Result<Revision> {
    let row = connection
        .query_row(
            "SELECT revision, document FROM revisions
             WHERE workflow_id=?1 AND revision=COALESCE(?2,(SELECT revision FROM workflows WHERE id=?1))",
            params![id, number],
            |row| Ok((row.get(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    Ok(Revision {
        revision: row.0,
        workflow: decode(&row.1)?,
    })
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let files_root = crate::workspace_files::files_root_for_db(path);
        if path != Path::new(":memory:") {
            // A sandboxed agent runs as another user: the database and the
            // file vault are the owner's alone.
            crate::sandbox::owner_only(path);
            if files_root.is_dir() {
                crate::sandbox::private_dir(&files_root);
            }
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(3))?;
        connection.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;",
        )?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err(Error::Storage("unsupported database schema version".into()));
        }
        if version == 0 {
            tx.execute_batch(SCHEMA)?;
        } else if version == 1 {
            tx.execute_batch("ALTER TABLE runs ADD COLUMN replay_of INTEGER REFERENCES runs(id);")?;
        }
        if version < 3 {
            tx.execute_batch(AGENT_SCHEMA)?;
        }
        if version < 4 {
            tx.execute_batch("ALTER TABLE events ADD COLUMN worker TEXT; PRAGMA user_version=4;")?;
        }
        if version < 5 {
            tx.execute_batch(crate::effects::SCHEMA)?;
        }
        if version < 6 {
            tx.execute_batch(crate::mcp_approval::SCHEMA)?;
        }
        if version < 7 {
            tx.execute_batch(workflow_mcp::SCHEMA)?;
        }
        if version < 8 {
            tx.execute_batch(crate::skills::SCHEMA)?;
        }
        if version < 9 {
            tx.execute_batch(crate::model_turns::SCHEMA)?;
        }
        if version < 10 {
            tx.execute_batch(MEMORY_RETENTION_SCHEMA)?;
        }
        if version < crate::memory_sharing::SHARE_SCHEMA_VERSION {
            tx.execute_batch(crate::memory_sharing::SCHEMA)?;
        }
        if version < crate::memory_sharing::SCHEMA_VERSION {
            tx.execute_batch(crate::memory_sharing::AUDIT_SCHEMA)?;
        }
        if version < crate::shared_model_turns::SCHEMA_VERSION {
            tx.execute_batch(crate::shared_model_turns::SCHEMA)?;
        }
        if version < crate::memory_embeddings::SCHEMA_VERSION {
            tx.execute_batch(crate::memory_embeddings::SCHEMA)?;
        }
        if version < crate::delegation::SCHEMA_VERSION {
            tx.execute_batch(crate::delegation::SCHEMA)?;
        }
        if version < crate::profile_goals::SCHEMA_VERSION {
            tx.execute_batch(crate::profile_goals::SCHEMA)?;
        }
        if version < crate::profile_kanban::SCHEMA_VERSION {
            tx.execute_batch(crate::profile_kanban::SCHEMA)?;
        }
        if version < crate::profile_routines::SCHEMA_VERSION {
            tx.execute_batch(crate::profile_routines::SCHEMA)?;
        }
        if version < crate::profile_routine_delivery::SCHEMA_VERSION {
            tx.execute_batch(crate::profile_routine_delivery::SCHEMA)?;
        }
        if version < crate::workflow_schedule::SCHEMA_VERSION {
            tx.execute_batch(crate::workflow_schedule::SCHEMA)?;
        }
        if version < crate::workflow_webhook::SCHEMA_VERSION {
            tx.execute_batch(crate::workflow_webhook::SCHEMA)?;
        }
        if version < workflow_conditions::SCHEMA_VERSION {
            tx.execute_batch(workflow_conditions::SCHEMA)?;
        }
        if version < workflow_wait::SCHEMA_VERSION {
            tx.execute_batch(workflow_wait::SCHEMA)?;
        }
        if version < workflow_join::SCHEMA_VERSION {
            tx.execute_batch(workflow_join::SCHEMA)?;
        }
        if version < workflow_batch::SCHEMA_VERSION {
            tx.execute_batch(workflow_batch::SCHEMA)?;
        }
        if version < model_providers::SCHEMA_VERSION {
            tx.execute_batch(model_providers::SCHEMA)?;
        }
        if version < permission::SCHEMA_VERSION {
            tx.execute_batch(permission::SCHEMA)?;
        }
        if version < agent_profiles::SCHEMA_VERSION {
            tx.execute_batch(agent_profiles::SCHEMA)?;
        }
        if version < crate::workspace_routines::SCHEMA_VERSION {
            tx.execute_batch(crate::workspace_routines::SCHEMA)?;
        }
        if version < crate::session_checkpoints::SCHEMA_VERSION {
            tx.execute_batch(crate::session_checkpoints::SCHEMA)?;
        }
        if version < crate::skill_registry::SCHEMA_VERSION {
            tx.execute_batch(crate::skill_registry::SCHEMA)?;
        }
        if version < crate::workflow_resilience::SCHEMA_VERSION {
            tx.execute_batch(crate::workflow_resilience::SCHEMA)?;
        }
        if version < crate::studio_workspaces::SCHEMA_VERSION {
            crate::studio_workspaces::migrate(&tx, 0)?;
        }
        crate::studio_workspaces::migrate(&tx, 0)?;
        tx.execute_batch(crate::workflow_compare::SCHEMA)?;
        if version < crate::workflow_versions::SCHEMA_VERSION {
            crate::workflow_versions::migrate(&tx)?;
        }
        crate::workflow_versions::migrate(&tx)?;
        if version < crate::prompt_library::SCHEMA_VERSION {
            crate::prompt_library::migrate(&tx)?;
        }
        crate::prompt_library::migrate(&tx)?;
        if version < crate::workspace_vars::SCHEMA_VERSION {
            crate::workspace_vars::migrate(&tx)?;
        }
        crate::workspace_vars::migrate(&tx)?;
        if version < crate::workspace_knowledge::SCHEMA_VERSION {
            crate::workspace_knowledge::migrate(&tx)?;
        }
        crate::workspace_knowledge::migrate(&tx)?;
        if version < crate::published_apps::SCHEMA_VERSION {
            crate::published_apps::migrate(&tx)?;
        }
        crate::published_apps::migrate(&tx)?;
        if version < crate::workflow_human_input::SCHEMA_VERSION {
            crate::workflow_human_input::migrate(&tx)?;
        }
        crate::workflow_human_input::migrate(&tx)?;
        if version < crate::studio_budget::SCHEMA_VERSION {
            crate::studio_budget::migrate(&tx)?;
        }
        crate::studio_budget::migrate(&tx)?;
        if version < crate::studio_triggers::SCHEMA_VERSION {
            crate::studio_triggers::migrate(&tx)?;
        }
        crate::studio_triggers::migrate(&tx)?;
        if version < crate::workspace_files::SCHEMA_VERSION {
            crate::workspace_files::migrate(&tx)?;
        }
        crate::workspace_files::migrate(&tx)?;
        if version < crate::workflow_notify::SCHEMA_VERSION {
            crate::workflow_notify::migrate(&tx)?;
        }
        crate::workflow_notify::migrate(&tx)?;
        if version < crate::workflow_cache::SCHEMA_VERSION {
            crate::workflow_cache::migrate(&tx)?;
        }
        crate::workflow_cache::migrate(&tx)?;
        if version < crate::workspace_tables::SCHEMA_VERSION {
            crate::workspace_tables::migrate(&tx)?;
        }
        crate::workspace_tables::migrate(&tx)?;
        if version < crate::studio_dlq::SCHEMA_VERSION {
            crate::studio_dlq::migrate(&tx)?;
        }
        crate::studio_dlq::migrate(&tx)?;
        if version < crate::credential_profiles::SCHEMA_VERSION {
            crate::credential_profiles::migrate(&tx)?;
        }
        crate::credential_profiles::migrate(&tx)?;
        if version < crate::studio_arena::SCHEMA_VERSION {
            crate::studio_arena::migrate(&tx)?;
        }
        crate::studio_arena::migrate(&tx)?;
        if version < crate::run_agent_steps::SCHEMA_VERSION {
            crate::run_agent_steps::migrate(&tx)?;
        }
        crate::run_agent_steps::migrate(&tx)?;
        if version < crate::studio_audit::SCHEMA_VERSION {
            crate::studio_audit::migrate(&tx)?;
        }
        crate::studio_audit::migrate(&tx)?;
        crate::studio_chat::migrate_persona(&tx)?;
        crate::studio_chat::migrate_default_persona(&tx)?;
        crate::studio_chat::migrate_thread_metadata(&tx)?;
        crate::run_annotations::migrate(&tx)?;
        crate::workflow_subworkflow::migrate(&tx)?;
        crate::agent_memory::migrate(&tx)?;
        crate::integrations_hub::migrate(&tx)?;
        crate::queue_workers::migrate(&tx)?;
        crate::channel_gateways::migrate(&tx)?;
        crate::access_roles::migrate(&tx)?;
        crate::studio_packages::migrate(&tx)?;
        crate::run_token_relay::migrate(&tx)?;
        crate::run_limits::migrate(&tx)?;
        crate::run_month::migrate(&tx)?;
        crate::release_gate::migrate(&tx)?;
        crate::published_apps::migrate_idempotency(&tx)?;
        crate::sandbox::migrate(&tx)?;
        crate::compute::migrate(&tx)?;
        crate::compute_rental::migrate(&tx)?;
        crate::harness::migrate(&tx)?;
        crate::compute_rental::migrate_reconciliation(&tx)?;
        crate::harness_git::migrate(&tx)?;
        crate::harness_turns::migrate(&tx)?;
        crate::harness_event_archive::migrate(&tx)?;
        crate::harness_compaction::migrate(&tx)?;
        crate::harness_queue_drafts::migrate(&tx)?;
        crate::harness_time::migrate(&tx)?;
        crate::file_receipts::migrate(&tx)?;
        crate::workflow_notify::migrate_email_channel(&tx)?;
        crate::notify_receipts::migrate(&tx)?;
        crate::dispatch_receipts::migrate(&tx)?;
        crate::agent_toolsets::migrate(&tx)?;
        crate::workflow_static_data::migrate(&tx)?;
        workflow_wait::migrate_signal_waits(&tx)?;
        crate::workflow_wait_webhook::migrate(&tx)?;
        crate::workflow_drafts::migrate(&tx)?;
        crate::studio_triggers::migrate_publication_pins(&tx)?;
        crate::workflow_partial_run::migrate(&tx)?;
        crate::run_history_ops::migrate(&tx)?;
        crate::chat_run_origin::migrate(&tx)?;
        model_providers::seed(&tx)?;
        agent_profiles::seed(&tx)?;
        tx.commit()?;
        crate::oauth_connections::sync_registry(&connection)?;
        std::fs::create_dir_all(&files_root).ok();
        Ok(Self {
            connection,
            files_root,
            audit_actor: None,
            announces_streams: false,
            step_spend: None,
            run_expiry: crate::run_expiry::Progress::default(),
            workflow_run_keep: crate::workflow_run_keep::Progress::default(),
            run_time_limits: std::collections::HashMap::new(),
        })
    }

    /// Keeps the lease of a step that is still running. The lease handed out
    /// at the claim covers a step's usual time; a model that streams for
    /// longer is still the same attempt by the same worker, and must not be
    /// handed out again while that worker reports in. Does nothing, and says
    /// so, once the lease is lost.
    pub fn renew_step_lease(
        &mut self,
        run_id: i64,
        node_id: &str,
        epoch: i64,
        worker: &str,
        now: i64,
    ) -> Result<bool> {
        let renewed = self.connection.execute(
            "UPDATE steps SET deadline_ms=MAX(deadline_ms, ?5 + ?6)
             WHERE run_id=?1 AND node_id=?2 AND epoch=?3 AND worker=?4
               AND state='leased' AND deadline_ms>?5",
            params![run_id, node_id, epoch, worker, now, LEASE_RENEW_MS],
        )?;
        Ok(renewed > 0)
    }

    /// Called for the store a panicking call left behind: rolls back whatever
    /// that call had open and forgets what it had set for itself.
    pub fn settle_after_panic(&mut self) {
        if !self.connection.is_autocommit() {
            let _ = self.connection.execute_batch("ROLLBACK");
        }
        self.audit_actor = None;
        self.step_spend = None;
    }

    pub(crate) fn write(&mut self) -> Result<Transaction<'_>> {
        Ok(self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }
}

impl SqliteStore {
    pub fn has_mcp_revisions(&self) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM revisions WHERE ir_version=2)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn publish_mcp(&mut self, publication: Publication, fixture: &str) -> Result<Revision> {
        publication.workflow.validate_with_fixture(Some(fixture))?;
        self.persist_revision(publication)
    }

    fn persist_revision(&mut self, publication: Publication) -> Result<Revision> {
        let workflow = publication.workflow;
        crate::workspace_vars::validate_workflow_expression_literals(&workflow)?;
        let note = crate::workflow_versions::validate_note(publication.version_note.as_deref())?;
        let document = encode(&workflow)?;
        let tx = self.write()?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT revision FROM workflows WHERE id=?1",
                [&workflow.id],
                |r| r.get(0),
            )
            .optional()?;
        if current != publication.expected_revision {
            return Err(Error::Conflict("workflow revision has changed".into()));
        }
        let revision = current.unwrap_or(0) + 1;
        tx.execute(
            "INSERT INTO workflows(id,name,revision) VALUES(?1,?2,?3)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,revision=excluded.revision",
            params![workflow.id, workflow.name, revision],
        )?;
        if current.is_none() {
            tx.execute(
                "UPDATE workflows SET workspace_id=COALESCE(workspace_id, 'default') WHERE id=?1",
                [&workflow.id],
            )?;
        }
        tx.execute(
            "INSERT INTO revisions(workflow_id,revision,document,ir_version) VALUES(?1,?2,?3,?4)",
            params![workflow.id, revision, document, workflow.schema_version],
        )?;
        tx.commit()?;
        let saved = Revision {
            revision,
            workflow: workflow.clone(),
        };
        let default_note = format!("Saved revision {revision}");
        self.record_workflow_version(
            &saved.workflow,
            revision,
            note.as_deref().or(Some(default_note.as_str())),
        )?;
        let workspace_id = self.workspace_for_workflow(&saved.workflow.id)?;
        let action = if revision == 1 { "create" } else { "update" };
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &workspace_id,
                entity_type: "workflow",
                entity_id: &saved.workflow.id,
                entity_name: &saved.workflow.name,
                action,
                summary: &format!("Saved workflow revision {revision}"),
                metadata: serde_json::json!({
                    "revision": revision,
                    "schema_version": saved.workflow.schema_version,
                }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(saved)
    }
}

impl WorkflowStore for SqliteStore {
    fn publish(&mut self, publication: Publication) -> Result<Revision> {
        publication.workflow.validate_manual()?;
        self.validate_workflow_models(&publication.workflow)?;
        self.validate_workflow_agents(&publication.workflow)?;
        self.validate_workflow_compare(&publication.workflow)?;
        self.validate_workflow_crew(&publication.workflow)?;
        self.validate_workflow_router(&publication.workflow)?;
        self.validate_workflow_human_input(&publication.workflow)?;
        self.validate_workflow_code(&publication.workflow)?;
        self.validate_workflow_loop(&publication.workflow)?;
        self.validate_workflow_guardrail(&publication.workflow)?;
        self.validate_workflow_media(&publication.workflow)?;
        self.validate_workflow_notify(&publication.workflow)?;
        self.validate_workflow_cache(&publication.workflow)?;
        self.validate_workflow_web_extract(&publication.workflow)?;
        self.validate_workflow_data_table(&publication.workflow)?;
        self.persist_revision(publication)
    }

    fn revision(&self, id: &str, number: Option<i64>) -> Result<Revision> {
        revision(&self.connection, id, number)
    }

    fn workflows(&self) -> Result<Vec<WorkflowSummary>> {
        let mut statement = self
            .connection
            .prepare("SELECT w.id,w.name,w.revision,v.ir_version FROM workflows w
                      JOIN revisions v ON v.workflow_id=w.id AND v.revision=w.revision ORDER BY w.id")?;
        let rows = statement.query_map([], |r| {
            Ok(WorkflowSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                revision: r.get(2)?,
                schema_version: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

type RunRow = (String, i64, String, i64, Option<i64>, String, Option<i64>);

fn run_row(connection: &Connection, id: i64) -> Result<RunRow> {
    connection
        .query_row(
            "SELECT workflow_id,revision,state,created_ms,finished_ms,input,replay_of FROM runs WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)
}

/// How long a run has before its time ceiling, when it has one.
fn run_time_left(tx: &Transaction<'_>, run: i64, now: i64) -> Result<Option<i64>> {
    let (workflow_id, revision_number, _, created_ms, _, _, _) = run_row(tx, run)?;
    let workflow = revision(tx, &workflow_id, Some(revision_number))?.workflow;
    Ok(crate::run_limits::effective(&workflow)
        .max_seconds
        .map(|max| (created_ms + i64::from(max) * 1_000).saturating_sub(now)))
}

pub(crate) fn terminal_failure(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    failure: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE steps SET state='dead_letter',failure=?3,worker=NULL,deadline_ms=NULL
         WHERE run_id=?1 AND node_id=?2",
        params![run, node, failure],
    )?;
    tx.execute(
        "UPDATE steps SET state='cancelled',worker=NULL,deadline_ms=NULL
         WHERE run_id=?1 AND state IN ('waiting','ready','awaiting_approval','approved','leased','sleeping','waiting_human')",
        [run],
    )?;
    workflow_wait::cancel_pending(tx, run)?;
    crate::workflow_human_input::cancel_pending(tx, run)?;
    crate::dispatch_receipts::interrupt(tx, run, None, now)?;
    crate::workflow_subworkflow::cancel_children(tx, run, now)?;
    tx.execute(
        "UPDATE runs SET state='dead_letter',finished_ms=?2 WHERE id=?1",
        params![run, now],
    )?;
    crate::run_annotations::capture_run_metadata(tx, run)?;
    event(tx, run, Some(node), "step.dead_letter", now)?;
    event(tx, run, None, "run.dead_letter", now)?;
    crate::workflow_resilience::refresh_run_telemetry(tx, run, now)
}

fn reclaim(tx: &Transaction<'_>, now: i64) -> Result<()> {
    workflow_mcp::sweep(tx, now)?;
    let expired = {
        let mut statement = tx.prepare(&format!(
            "SELECT run_id,node_id,attempt FROM steps
             WHERE state='leased' AND (deadline_ms<=?1 OR {dead})
             AND NOT EXISTS(SELECT 1 FROM workflow_mcp_steps AS gate
                            WHERE gate.run_id=steps.run_id AND gate.node_id=steps.node_id)
             ORDER BY run_id,node_id",
            dead = crate::queue_workers::DEAD_WORKER_LEASE
        ))?;
        let dead_before = now.saturating_sub(crate::queue_workers::DEAD_AFTER_MS);
        let rows = statement.query_map([now, dead_before], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u32>(2)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (run, node, attempt) in expired {
        let changed = tx.execute(
            "UPDATE steps SET state='ready',ready_ms=?3,worker=NULL,deadline_ms=NULL
             WHERE run_id=?1 AND node_id=?2 AND state='leased'",
            params![run, node, now],
        )?;
        if changed == 0 {
            continue;
        }
        event(tx, run, Some(&node), "step.lease_expired", now)?;
        crate::dispatch_receipts::interrupt(tx, run, Some(&node), now)?;
        crate::queue_workers::record_recovery(tx)?;
        let (workflow_id, revision_number, _, _, _, _, _) = run_row(tx, run)?;
        let workflow = revision(tx, &workflow_id, Some(revision_number))?.workflow;
        let limit = workflow
            .node(&node)
            .map(crate::workflow_resilience::max_attempts)
            .unwrap_or(MAX_ATTEMPTS);
        if attempt >= limit {
            if stop_unreconciled_dispatch(tx, run, &node, None, now)? {
                continue;
            }
            terminal_failure(tx, run, &node, "lease_attempt_limit", now)?;
            crate::workflow_resilience::refresh_run_telemetry(tx, run, now)?;
        }
    }
    Ok(())
}

fn stop_unreconciled_dispatch(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    epoch: Option<i64>,
    now: i64,
) -> Result<bool> {
    let Some(operation) = crate::dispatch_receipts::pending(tx, run, node, epoch)? else {
        return Ok(false);
    };
    let reason = crate::dispatch_receipts::reconciliation_reason(&operation);
    terminal_failure(tx, run, node, &format!("stopped: {reason}"), now)?;
    Ok(true)
}

pub(crate) fn valid_lease(tx: &Connection, claim: &Claim, now: i64) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM steps
         WHERE run_id=?1 AND node_id=?2 AND epoch=?3 AND worker=?4 AND state='leased' AND deadline_ms>?5
         AND NOT EXISTS(SELECT 1 FROM workflow_mcp_steps AS gate
                        WHERE gate.run_id=steps.run_id AND gate.node_id=steps.node_id))",
        params![claim.run_id,claim.node.id,claim.epoch,claim.worker,now],
        |r| r.get(0),
    )?;
    if !exists {
        return Err(Error::StaleLease);
    }
    Ok(())
}

pub(crate) fn open_run_count(tx: &Connection) -> Result<u32> {
    Ok(tx.query_row(
        "SELECT COUNT(*) FROM runs WHERE state IN ('queued','running','waiting_human')",
        [],
        |row| row.get(0),
    )?)
}

/// Starts a run of its own, counted in its workspace's month. One past the
/// month's limit is kept as a failed run that did nothing.
pub(crate) fn enqueue_run(
    tx: &Transaction<'_>,
    request: &StartRun,
    selected: &Revision,
    input: &str,
    now: i64,
    replay_of: Option<i64>,
) -> Result<i64> {
    let allowed = crate::run_month::admit(tx, &request.workflow_id, now)?;
    let run_id = seed_run(tx, request, selected, input, now, replay_of)?;
    if replay_of.is_some() {
        event(tx, run_id, None, "run.replayed", now)?;
    }
    if allowed {
        permission::settle_run(tx, run_id, now)?;
    } else {
        crate::run_month::refuse(tx, run_id, now)?;
    }
    Ok(run_id)
}

/// Starts the run of a sub-workflow: part of the run that calls it, and not
/// counted beside it.
pub(crate) fn enqueue_child(
    tx: &Transaction<'_>,
    request: &StartRun,
    selected: &Revision,
    input: &str,
    now: i64,
) -> Result<i64> {
    let run_id = seed_run(tx, request, selected, input, now, None)?;
    permission::settle_run(tx, run_id, now)?;
    Ok(run_id)
}

/// Admission's database rows, before any step is settled or claimed.
pub(crate) fn seed_run(
    tx: &Transaction<'_>,
    request: &StartRun,
    selected: &Revision,
    input: &str,
    now: i64,
    replay_of: Option<i64>,
) -> Result<i64> {
    if selected.workflow.item_mode {
        if permission::is_plan(permission::workflow_mode(&selected.workflow)) {
            return Err(Error::Invalid(
                "preview this item-mode plan or publish an executable revision before starting a run".into(),
            ));
        }
        crate::workflow_items::validate_input(&request.input, request.stop_after.as_deref())?;
    }
    tx.execute(
        "INSERT INTO runs(workflow_id,revision,idempotency_key,input,state,created_ms,replay_of)
         VALUES (?1,?2,?3,?4,'queued',?5,?6)",
        params![
            request.workflow_id,
            selected.revision,
            request.idempotency_key,
            input,
            now,
            replay_of
        ],
    )?;
    let run_id = tx.last_insert_rowid();
    for node in &selected.workflow.nodes {
        let predecessor = selected
            .workflow
            .edges
            .iter()
            .find(|edge| edge.to == node.id);
        let state = if predecessor.is_some() {
            "waiting"
        } else {
            "ready"
        };
        tx.execute(
            "INSERT INTO steps(run_id,node_id,parent_id,state,ready_ms) VALUES(?1,?2,?3,?4,?5)",
            params![
                run_id,
                node.id,
                predecessor
                    .filter(|_| node.kind != NodeKind::Join)
                    .map(|edge| &edge.from),
                state,
                now
            ],
        )?;
    }
    if selected.workflow.schema_version >= workflow_join::IR_VERSION {
        workflow_join::register(tx, run_id, &selected.workflow)?;
    }
    event(tx, run_id, None, "run.queued", now)?;
    // Before the first step is looked at: what the run may run is decided by this.
    if let Some(node) = &request.stop_after {
        crate::workflow_stop_after::record(tx, run_id, node, now)?;
    }
    crate::run_annotations::admit_reporting(tx, run_id, &selected.workflow)?;
    Ok(run_id)
}

struct TriggerAdmission<'a> {
    source: &'a str,
    live: bool,
    registration: Option<&'a crate::studio_triggers::TriggerRegistration>,
}

enum RunAdmission<'a> {
    Trigger(TriggerAdmission<'a>),
    Chat {
        session_id: &'a str,
        user_message_id: &'a str,
        workspace_id: &'a str,
    },
}

impl SqliteStore {
    fn submit_run(
        &mut self,
        request: StartRun,
        now: i64,
        replay_of: Option<i64>,
        fixture: Option<&str>,
        domain: Option<&str>,
        admission: Option<RunAdmission<'_>>,
    ) -> Result<Admission> {
        validate_payload(&request.input)?;
        // A key is an id, except a publication's, which has a shape no id
        // has: the two kinds of key are never the same text.
        let shaped = match (request.idempotency_key.as_deref(), domain) {
            (None, None) => true,
            (None, Some(_)) => false,
            (Some(key), None) => valid_id(key),
            (Some(key), Some(_)) => crate::published_apps::is_published_key(key),
        };
        if !shaped {
            return Err(Error::Invalid("invalid idempotency key".into()));
        }
        let input = encode(&request.input)?;
        let tx = self.write()?;
        let trigger = match &admission {
            Some(RunAdmission::Trigger(trigger)) => Some(trigger),
            _ => None,
        };
        if let Some(admission) = trigger
            && let Some(registration) = admission.registration
        {
            Self::publication_still_admitted(&tx, registration, admission.live)?;
        }
        if let Some(key) = &request.idempotency_key {
            let prior = tx.query_row(
                "SELECT id,revision,input,idempotency_domain FROM runs WHERE workflow_id=?1 AND idempotency_key=?2",
                params![request.workflow_id,key],
                |r| Ok((r.get::<_,i64>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,Option<String>>(3)?)),
            ).optional()?;
            if let Some((run_id, revision, previous_input, held)) = prior {
                // A run is the answer to a key only for the way of starting
                // runs that admitted it under that key.
                if held.as_deref() != domain {
                    return Err(Error::Conflict(
                        "idempotency key is held by a run started another way".into(),
                    ));
                }
                // Whether this is the same request can no longer be told.
                crate::run_expiry::require_content(
                    &tx,
                    run_id,
                    "its idempotency key cannot be used again",
                )?;
                if previous_input != input
                    || request.revision.is_some_and(|value| value != revision)
                    || crate::workflow_stop_after::target(&tx, run_id)? != request.stop_after
                {
                    return Err(Error::Conflict(
                        "idempotency key already has another input, revision or stop_after".into(),
                    ));
                }
                let pinned = self::revision(&tx, &request.workflow_id, Some(revision))?;
                check_admission(&pinned, fixture)?;
                tx.commit()?;
                return Ok(Admission {
                    run_id,
                    revision,
                    reused: true,
                });
            }
        }

        let selected = revision(&tx, &request.workflow_id, request.revision)?;
        check_admission(&selected, fixture)?;
        if let Some(source) = replay_of
            && selected.workflow.item_mode
        {
            crate::dispatch_receipts::check_item_batch_replay(&tx, source, &selected.workflow)?;
        }
        if permission::workflow_blocks_execution(&selected.workflow) {
            return Err(Error::Invalid(
                "plan mode does not execute workflows".into(),
            ));
        }
        if let Some(node) = &request.stop_after {
            crate::workflow_stop_after::validate(&selected.workflow, node)?;
        }
        if open_run_count(&tx)? >= MAX_OPEN_RUNS {
            return Err(Error::Capacity);
        }
        let run_id = enqueue_run(&tx, &request, &selected, &input, now, replay_of)?;
        if let Some(RunAdmission::Chat {
            session_id,
            user_message_id,
            workspace_id,
        }) = &admission
        {
            crate::chat_run_origin::record(&tx, run_id, session_id, user_message_id, workspace_id)?;
        }
        if trigger.is_none() && domain.is_none() && replay_of.is_none() && fixture.is_none() {
            crate::workflow_partial_run::record_workspace(&tx, run_id)?;
        }
        if let Some(&TriggerAdmission { source, live, .. }) = trigger {
            tx.execute(
                "UPDATE runs SET trigger_source=?2 WHERE id=?1",
                params![run_id, source],
            )?;
            if live && matches!(source, "schedule" | "webhook") {
                crate::workflow_static_data::admit(&tx, run_id, &selected.workflow)?;
            }
        }
        if let Some(domain) = domain {
            tx.execute(
                "UPDATE runs SET idempotency_domain=?2 WHERE id=?1",
                params![run_id, domain],
            )?;
        }
        tx.commit()?;
        self.refresh_delegation_traces(run_id, now)?;
        Ok(Admission {
            run_id,
            revision: selected.revision,
            reused: false,
        })
    }

    pub fn run_in_workspace(&self, id: i64, workspace: Option<&str>) -> Result<RunView> {
        let tx = self.connection.unchecked_transaction()?;
        if let Some(workspace) = workspace {
            crate::run_history_ops::require_run_diagnostics_scope(&tx, id, workspace)?;
        }
        let (workflow_id, number, state, created_ms, finished_ms, input, replay_of) =
            run_row(&tx, id)?;
        let workflow = revision(&tx, &workflow_id, Some(number))?.workflow;
        let stop_after = crate::workflow_stop_after::target(&tx, id)?;
        let expired_ms = crate::run_expiry::expired_ms(&tx, id)?;
        let not_run = crate::workflow_stop_after::not_run(&tx, id)?;
        let resume_after = crate::workflow_checkpoint_resume::resume_after(&tx, id)?;
        let restored = crate::workflow_checkpoint_resume::restored(&tx, id)?;
        let mut steps = Vec::new();
        let mut output = std::collections::BTreeMap::new();
        {
            let mut statement = tx.prepare(
                "SELECT s.node_id,s.state,s.attempt,s.output,s.failure,s.chosen_port,s.skipped_by,
                        t.wake_ms,t.state,b.cursor,b.total,b.state,s.chosen_branch FROM steps s LEFT JOIN workflow_wait_timers t
                     ON t.run_id=s.run_id AND t.node_id=s.node_id LEFT JOIN workflow_batches b
                     ON b.run_id=s.run_id AND b.node_id=s.node_id WHERE s.run_id=?1 ORDER BY s.node_id",
            )?;
            let rows = statement.query_map([id], |r| {
                let batch = if let Some(cursor) = r.get::<_, Option<u32>>(9)? {
                    Some(BatchProgress {
                        cursor,
                        total: r.get(10)?,
                        state: r.get(11)?,
                    })
                } else {
                    None
                };
                Ok((
                    r.get::<_, String>(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    batch,
                    r.get::<_, Option<String>>(12)?,
                ))
            })?;
            for row in rows {
                let (
                    node_id,
                    state,
                    attempt,
                    data,
                    failure,
                    chosen,
                    skipped_by,
                    wake_ms,
                    timer_state,
                    batch,
                    chosen_branch,
                ) = row?;
                let chosen_port = if let Some(branch) = chosen_branch {
                    Some(Port::parse(&branch)?)
                } else {
                    Port::from_checkpoint(chosen)?
                };
                let decoded: Option<Payload> = data.map(|value| decode(&value)).transpose()?;
                if !workflow.edges.iter().any(|edge| {
                    edge.from == node_id && (chosen_port.is_none() || edge.from_port == chosen_port)
                }) && let Some(data) = &decoded
                {
                    output.insert(node_id.clone(), data.clone());
                }
                let config = workflow.node(&node_id);
                let wait_for_signal = config.is_some_and(|node| node.wait_for_signal);
                let wait_until_ms = config.and_then(|node| node.wait_until_ms);
                steps.push(StepView {
                    not_run: not_run.contains(&node_id),
                    restored: restored.contains(&node_id),
                    node_id,
                    state,
                    attempt,
                    output: decoded,
                    failure,
                    chosen_port,
                    skipped_by,
                    wake_ms,
                    timer_state,
                    wait_for_signal,
                    wait_until_ms,
                    batch,
                });
            }
        }
        // What a run that stopped after a node produced is that node's
        // output, not what the steps after it handed on.
        if let Some(target) = &stop_after {
            output = steps
                .iter()
                .filter(|step| &step.node_id == target)
                .filter_map(|step| Some((step.node_id.clone(), step.output.clone()?)))
                .collect();
        }
        let used_saved_inputs =
            replay_of.is_some() && crate::workflow_partial_run::used_saved_inputs(&tx, id)?;
        tx.commit()?;
        Ok(RunView {
            stop_after,
            resume_after,
            used_saved_inputs,
            expired_ms,
            id,
            workflow_id,
            revision: number,
            state,
            created_ms,
            finished_ms,
            replay_of,
            input: decode(&input)?,
            output,
            steps,
            switch_traces: self.list_switch_traces(id).unwrap_or_default(),
            subworkflow_traces: self.list_subworkflow_traces(id).unwrap_or_default(),
        })
    }

    /// Admit the workflow run together with the server's persisted user message.
    pub fn submit_chat_run(
        &mut self,
        request: StartRun,
        session_id: &str,
        user_message_id: &str,
        workspace_id: &str,
        now: i64,
    ) -> Result<Admission> {
        if request.idempotency_key.is_some()
            || request.revision.is_some()
            || request.stop_after.is_some()
        {
            return Err(Error::Invalid(
                "workflow chat requires a new full run".into(),
            ));
        }
        self.submit_run(
            request,
            now,
            None,
            None,
            None,
            Some(RunAdmission::Chat {
                session_id,
                user_message_id,
                workspace_id,
            }),
        )
    }

    pub fn submit_mcp(&mut self, request: StartRun, fixture: &str, now: i64) -> Result<Admission> {
        self.submit_run(request, now, None, Some(fixture), None, None)
    }

    pub(crate) fn submit_registered_trigger(
        &mut self,
        request: StartRun,
        source: &str,
        live: bool,
        registration: Option<&crate::studio_triggers::TriggerRegistration>,
        now: i64,
    ) -> Result<Admission> {
        self.submit_run(
            request,
            now,
            None,
            None,
            None,
            Some(RunAdmission::Trigger(TriggerAdmission {
                source,
                live,
                registration,
            })),
        )
    }

    pub fn replay_mcp(&mut self, id: i64, fixture: &str, now: i64) -> Result<Admission> {
        self.replay_run(id, now, Some(fixture))
    }

    pub(crate) fn read_replay_request(connection: &Connection, id: i64) -> Result<StartRun> {
        crate::workflow_checkpoint_resume::require_not_continuation(connection, id)?;
        let (workflow_id, revision, state, _, _, input, _) = run_row(connection, id)?;
        if crate::workflow_human_input::run_is_open(&state) {
            return Err(Error::Conflict(
                "finish or cancel the source run before replay".into(),
            ));
        }
        crate::run_expiry::require_content(
            connection,
            id,
            "it cannot be replayed; start a new run",
        )?;
        // A replay runs what the source run ran, including a partial stop.
        let stop_after = crate::workflow_stop_after::target(connection, id)?;
        Ok(StartRun {
            stop_after,
            workflow_id,
            revision: Some(revision),
            input: decode(&input)?,
            idempotency_key: None,
        })
    }

    fn replay_run(&mut self, id: i64, now: i64, fixture: Option<&str>) -> Result<Admission> {
        let request = Self::read_replay_request(&self.connection, id)?;
        self.submit_run(request, now, Some(id), fixture, None, None)
    }

    /// Admits a run whose idempotency key belongs to `domain` and to no
    /// other way of starting runs: the key is answered only with a run this
    /// domain admitted under it.
    pub(crate) fn submit_in_domain(
        &mut self,
        request: StartRun,
        domain: &str,
        now: i64,
    ) -> Result<Admission> {
        self.submit_run(request, now, None, None, Some(domain), None)
    }
}

pub(crate) fn check_admission(selected: &Revision, fixture: Option<&str>) -> Result<()> {
    match (selected.workflow.schema_version, fixture) {
        (1 | 3..=crate::model::MAX_SCHEMA, _) => Ok(()),
        (2, Some(fixture)) => selected.workflow.validate_with_fixture(Some(fixture)),
        _ => Err(Error::Forbidden),
    }
}

/// Cancel an already verified open run in its caller's transaction.
pub(crate) fn cancel_open_run(tx: &Transaction<'_>, id: i64, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE runs SET state='cancelled', finished_ms=?2 WHERE id=?1",
        params![id, now],
    )?;
    tx.execute(
        "UPDATE steps SET state='cancelled',worker=NULL,deadline_ms=NULL
         WHERE run_id=?1 AND state IN ('waiting','ready','awaiting_approval','approved','leased','sleeping','waiting_human')",
        [id],
    )?;
    workflow_wait::cancel_pending(tx, id)?;
    crate::workflow_human_input::cancel_pending(tx, id)?;
    crate::dispatch_receipts::interrupt(tx, id, None, now)?;
    crate::approvals_inbox::void_gates(tx, id, now)?;
    crate::workflow_subworkflow::cancel_children(tx, id, now)?;
    crate::run_annotations::capture_run_metadata(tx, id)?;
    event(tx, id, None, "run.cancelled", now)
}

impl ExecutionQueue for SqliteStore {
    fn submit(&mut self, request: StartRun, now: i64) -> Result<Admission> {
        self.submit_run(request, now, None, None, None, None)
    }

    fn replay(&mut self, id: i64, now: i64) -> Result<Admission> {
        self.replay_run(id, now, None)
    }

    fn cancel(&mut self, id: i64, now: i64) -> Result<RunView> {
        let tx = self.write()?;
        let (_, _, state, _, _, _, _) = run_row(&tx, id)?;
        if state == "cancelled" {
            tx.commit()?;
            return self.run(id);
        }
        if !crate::workflow_human_input::run_is_open(&state) {
            return Err(Error::Conflict(
                "run has already reached a terminal state".into(),
            ));
        }
        cancel_open_run(&tx, id, now)?;
        tx.commit()?;
        self.run(id)
    }

    fn stats(&self) -> Result<EngineStats> {
        Ok(self.connection.query_row(
            "SELECT count(*) FILTER (WHERE state='queued'),count(*) FILTER (WHERE state IN ('running','waiting_human')),
                    count(*) FILTER (WHERE state='succeeded'),count(*) FILTER (WHERE state='dead_letter'),
                    count(*) FILTER (WHERE state='cancelled') FROM runs",
            [],
            |r| Ok(EngineStats {queued:r.get(0)?,running:r.get(1)?,succeeded:r.get(2)?,
                               dead_letter:r.get(3)?,cancelled:r.get(4)?,capacity:MAX_OPEN_RUNS}),
        )?)
    }

    fn run(&self, id: i64) -> Result<RunView> {
        self.run_in_workspace(id, None)
    }

    fn runs(&self, workflow_id: &str, before: i64) -> Result<Vec<RunSummary>> {
        let mut statement = self.connection.prepare(
            "SELECT id,revision,state,created_ms FROM runs
             WHERE workflow_id=?1 AND id<?2 ORDER BY id DESC LIMIT 50",
        )?;
        let rows = statement.query_map(params![workflow_id, before], |r| {
            Ok(RunSummary {
                id: r.get(0)?,
                revision: r.get(1)?,
                state: r.get(2)?,
                created_ms: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn claim(&mut self, worker: &str, now: i64) -> Result<Option<Claim>> {
        if !valid_id(worker) {
            return Err(Error::Invalid("invalid worker id".into()));
        }
        let tx = self.write()?;
        reclaim(&tx, now)?;
        workflow_wait::resume_due(&tx, now)?;
        crate::workflow_human_input::expire_due(&tx, now)?;
        permission::settle_open_runs(&tx, now)?;
        crate::workflow_pin::settle_pinned_nodes(&tx, now)?;
        tx.commit()?;
        let _ = self.capture_open_failures(now);
        self.resume_subworkflows(now)?;
        let announces_streams = self.announces_streams;
        let tx = self.write()?;
        let row = tx
            .query_row(
                "SELECT step.run_id,step.node_id,step.parent_id,step.epoch,step.attempt
             FROM steps AS step JOIN runs AS run ON run.id=step.run_id
             WHERE step.state='ready' AND step.ready_ms<=?1 AND run.state IN ('queued','running','waiting_human')
             AND NOT EXISTS(SELECT 1 FROM workflow_mcp_steps AS gate
                            WHERE gate.run_id=step.run_id AND gate.node_id=step.node_id)
             ORDER BY step.ready_ms,step.run_id,step.node_id LIMIT 1",
                [now],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, u32>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((run_id, node_id, parent, epoch, attempt)) = row else {
            tx.commit()?;
            return Ok(None);
        };
        let (workflow_id, number, _, created_ms, _, run_input, _) = run_row(&tx, run_id)?;
        let workflow = revision(&tx, &workflow_id, Some(number))?.workflow;
        let node = workflow
            .node(&node_id)
            .cloned()
            .ok_or_else(|| Error::Storage("node not in revision".into()))?;
        // A run at one of its ceilings gets no further step. Tokens and cost
        // stop only steps that call models; the step and time ceilings stop any step.
        let limits = crate::run_limits::effective(&workflow);
        let calls_models = crate::run_token_relay::streams(node.kind);
        // The workspace's monthly limit, where it is set to stop model calls:
        // once the month's spend has reached it, a step that calls models is
        // not handed out. Steps that spend nothing still run.
        let month_left = if calls_models {
            crate::studio_budget::month_left(&tx, &workflow_id, now)?
        } else {
            None
        };
        let spent = if limits.is_empty() {
            None
        } else {
            Some(crate::run_limits::spent(&tx, run_id)?)
        };
        let stop = match &spent {
            Some(_) if crate::run_limits::overdue(&limits, created_ms, now) => {
                Some(crate::run_limits::LimitKind::Time)
            }
            Some(spent) => crate::run_limits::stops_claim(&limits, spent, calls_models),
            None => None,
        }
        .or_else(|| {
            month_left
                .filter(|left| *left <= 0.0)
                .map(|_| crate::run_limits::LimitKind::MonthBudget)
        });
        if let Some(kind) = stop {
            stop_at_limit(&tx, run_id, &node_id, kind, now)?;
            tx.commit()?;
            self.refresh_delegation_traces(run_id, now)?;
            let _ = self.refresh_routine_history(now);
            let _ = self.capture_run_failure(run_id, now);
            return Ok(None);
        }
        let budget = crate::run_limits::Budget {
            limits,
            tokens: spent.map_or(0, |spent| spent.tokens),
            cost_usd: spent.map_or(0.0, |spent| spent.cost_usd),
            month_left_usd: month_left,
        };
        let item_input = if workflow.item_mode {
            Some(crate::workflow_items::claim_input(
                &tx, run_id, &node, &run_input,
            )?)
        } else {
            None
        };
        let input: String = if node.join_first_produced {
            encode(&workflow_join::first_produced(&tx, run_id, &node_id)?)?
        } else if item_input.is_some() || node.kind == NodeKind::Join {
            "{}".into()
        } else if let Some(parent) = parent {
            tx.query_row(
                "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2 AND state='succeeded'",
                params![run_id, parent],
                |r| r.get(0),
            )?
        } else {
            run_input
        };
        let lease_ms = if node.kind == NodeKind::Crew {
            crate::model_providers::MODEL_LEASE_MS
                .saturating_mul(crate::workflow_crew::lease_calls(&node))
        } else if node.kind == NodeKind::Router {
            crate::model_providers::MODEL_LEASE_MS
                .saturating_mul(crate::workflow_router::lease_calls(&node))
        } else if node.kind == NodeKind::Agent
            && node.agent.as_ref().is_some_and(|binding| {
                binding.allowed_tools.is_some() || binding.profile_id.is_some()
            })
        {
            // A tool loop makes one model call per iteration plus the final answer.
            let turns = node
                .agent
                .as_ref()
                .and_then(|binding| binding.max_tool_iterations)
                .unwrap_or(crate::agent_tools::DEFAULT_ITERATIONS)
                .min(crate::agent_tools::MAX_ITERATIONS);
            crate::model_providers::MODEL_LEASE_MS.saturating_mul(i64::from(turns) + 1)
        } else if matches!(
            node.kind,
            NodeKind::Llm | NodeKind::Agent | NodeKind::Compare
        ) {
            crate::model_providers::MODEL_LEASE_MS.saturating_mul(
                node.compare
                    .as_ref()
                    .map(|binding| binding.candidates.len() as i64)
                    .unwrap_or(1)
                    .max(1),
            )
        } else if node.kind == NodeKind::Http {
            node.http
                .as_ref()
                .map(|binding| binding.timeout_ms as i64)
                .unwrap_or(crate::workflow_http::DEFAULT_TIMEOUT_MS as i64)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else if node.kind == NodeKind::McpTool {
            node.mcp_tool
                .as_ref()
                .and_then(|binding| binding.timeout_ms)
                .unwrap_or(crate::workflow_mcp_tool::DEFAULT_TIMEOUT_MS)
                .saturating_add(5_000)
                .max(LEASE_MS as u64) as i64
        } else if node.kind == NodeKind::Notify {
            10_000.max(LEASE_MS)
        } else if node.kind == NodeKind::WebExtract {
            node.web_extract
                .as_ref()
                .map(|binding| i64::from(binding.timeout_s).saturating_mul(1_000))
                .unwrap_or(12_000)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else if node.kind == NodeKind::Code {
            node.code
                .as_ref()
                .map(|binding| binding.timeout_ms() as i64)
                .unwrap_or(crate::workflow_code::DEFAULT_TIMEOUT_MS as i64)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else if node.kind == NodeKind::Loop {
            crate::workflow_loop::lease_ms(&node)
        } else {
            LEASE_MS
        };
        let deadline_ms = now.saturating_add(lease_ms);
        tx.execute(
            "UPDATE steps SET state='leased',worker=?3,epoch=epoch+1,attempt=attempt+1,deadline_ms=?4
             WHERE run_id=?1 AND node_id=?2",
            params![run_id,node_id,worker,deadline_ms],
        )?;
        let started = tx.execute(
            "UPDATE runs SET state='running' WHERE id=?1 AND state='queued'",
            [run_id],
        )?;
        if started != 0 {
            event(&tx, run_id, None, "run.started", now)?;
        }
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,worker) VALUES(?1,?2,'step.claimed',?3,?4)",
            params![run_id,node_id,now,worker],
        )?;
        crate::workflow_resilience::mark_started(&tx, run_id, &node_id, now)?;
        crate::queue_workers::record_claim(&tx, worker, now)?;
        if announces_streams && crate::run_token_relay::streams(node.kind) {
            crate::run_token_relay::announce(&tx, run_id, &node_id, epoch + 1, now)?;
        }
        tx.commit()?;
        self.refresh_delegation_traces(run_id, now)?;
        Ok(Some(Claim {
            run_id,
            node,
            input: match item_input {
                Some(items) => items,
                None => decode(&input)?,
            },
            item_mode: workflow.item_mode,
            worker: worker.to_owned(),
            epoch: epoch + 1,
            attempt: attempt + 1,
            deadline_ms,
            budget,
        }))
    }

    fn heartbeat(&mut self, claim: &Claim, now: i64) -> Result<i64> {
        let tx = self.write()?;
        valid_lease(&tx, claim, now)?;
        let lease_ms = if claim.node.kind == NodeKind::Crew {
            crate::model_providers::MODEL_LEASE_MS
                .saturating_mul(crate::workflow_crew::lease_calls(&claim.node))
        } else if claim.node.kind == NodeKind::Router {
            crate::model_providers::MODEL_LEASE_MS
                .saturating_mul(crate::workflow_router::lease_calls(&claim.node))
        } else if matches!(
            claim.node.kind,
            NodeKind::Llm | NodeKind::Agent | NodeKind::Compare
        ) {
            crate::model_providers::MODEL_LEASE_MS.saturating_mul(
                claim
                    .node
                    .compare
                    .as_ref()
                    .map(|binding| binding.candidates.len() as i64)
                    .unwrap_or(1)
                    .max(1),
            )
        } else if claim.node.kind == NodeKind::Code {
            claim
                .node
                .code
                .as_ref()
                .map(|binding| binding.timeout_ms() as i64)
                .unwrap_or(crate::workflow_code::DEFAULT_TIMEOUT_MS as i64)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else if claim.node.kind == NodeKind::Loop {
            crate::workflow_loop::lease_ms(&claim.node)
        } else if claim.node.kind == NodeKind::Http {
            claim
                .node
                .http
                .as_ref()
                .map(|binding| binding.timeout_ms as i64)
                .unwrap_or(crate::workflow_http::DEFAULT_TIMEOUT_MS as i64)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else if claim.node.kind == NodeKind::Notify {
            10_000.max(LEASE_MS)
        } else if claim.node.kind == NodeKind::WebExtract {
            claim
                .node
                .web_extract
                .as_ref()
                .map(|binding| i64::from(binding.timeout_s).saturating_mul(1_000))
                .unwrap_or(12_000)
                .saturating_add(2_000)
                .max(LEASE_MS)
        } else {
            LEASE_MS
        };
        let deadline_ms = now.saturating_add(lease_ms);
        tx.execute(
            "UPDATE steps SET deadline_ms=?3 WHERE run_id=?1 AND node_id=?2",
            params![claim.run_id, claim.node.id, deadline_ms],
        )?;
        tx.commit()?;
        Ok(deadline_ms)
    }

    fn finish(&mut self, claim: &Claim, output: &Payload, now: i64) -> Result<()> {
        self.finish_with_clock(claim, output, &|| now)
    }

    fn finish_with_clock(
        &mut self,
        claim: &Claim,
        output: &Payload,
        clock: &dyn Fn() -> i64,
    ) -> Result<()> {
        self.finish_claim(claim, output, clock, None)
    }

    fn fail(&mut self, claim: &Claim, cause: Failure, now: i64) -> Result<()> {
        self.fail_as(claim, cause, "", now)
    }
}

impl SqliteStore {
    pub(crate) fn finish_claim(
        &mut self,
        claim: &Claim,
        output: &Payload,
        clock: &dyn Fn() -> i64,
        static_data: Option<&crate::workflow_static_data::Change>,
    ) -> Result<()> {
        let mut validated = output.clone();
        let item_ports = if claim.item_mode {
            let ports = crate::workflow_items::ensure_output(
                &claim.node,
                Some(&claim.input),
                &mut validated,
            )
            .and_then(|()| crate::workflow_items::resolved_ports(&claim.node, &validated));
            match ports {
                Ok(ports) => Some(ports),
                Err(error) => {
                    return self.fail_with_reason(
                        claim,
                        Failure::InvalidOutput,
                        &error.to_string(),
                        clock(),
                    );
                }
            }
        } else if claim.node.join_first_produced {
            Some(vec![Port::Main])
        } else {
            None
        };
        let checked = crate::workflow_output_schema::attach(&claim.node, &mut validated)
            .and_then(|()| validate_payload(&validated));
        if let Err(error) = checked {
            // An output that cannot be stored is this step's failure, settled
            // now and under the same lease. Left unsettled, the lease would
            // run out and the step would run again, its model call and its
            // tools included, only to end the same way.
            return self.fail_with_reason(
                claim,
                Failure::InvalidOutput,
                &error.to_string(),
                clock(),
            );
        }
        let output = &validated;
        let spend = self.step_spend_for(claim);
        let tx = self.write()?;
        let now = clock();
        valid_lease(&tx, claim, now)?;
        if let Some(spend) = &spend {
            crate::run_limits::record(&tx, spend, now)?;
        }
        // A step in which a model call was refused did not do what it was
        // asked, whatever output the node made of the refusal: the run stops.
        if crate::dispatch_receipts::protected(&claim.node)
            && stop_unreconciled_dispatch(
                &tx,
                claim.run_id,
                &claim.node.id,
                Some(claim.epoch),
                now,
            )?
        {
            // An ambiguous outbound effect stops the workflow before publishing output.
        } else if let Some(kind) = spend.as_ref().and_then(|spend| spend.refused) {
            stop_at_limit(&tx, claim.run_id, &claim.node.id, kind, now)?;
        } else if !workflow_batch::advance_if_batch(&tx, claim, now)?
            && !workflow_wait::arm_if_wait(&tx, claim, output, now)?
            && !crate::workflow_human_input::arm_if_human_input(&tx, claim, now)?
        {
            if let Some(change) = static_data
                && !change.stage(&tx, claim)?
            {
                terminal_failure(
                    &tx,
                    claim.run_id,
                    &claim.node.id,
                    "static data changed in this run",
                    now,
                )?;
            } else {
                finish_step_with_ports(
                    &tx,
                    claim.run_id,
                    &claim.node.id,
                    output,
                    item_ports.as_deref(),
                    now,
                )?;
            }
        }
        tx.commit()?;
        self.refresh_delegation_traces(claim.run_id, clock())?;
        let _ = self.refresh_routine_history(clock());
        let _ = self.capture_open_failures(clock());
        Ok(())
    }

    /// Fails a step and keeps why: the step's failure reads `code: reason`.
    /// The reason is clipped, and replaced when it looks like a credential.
    pub fn fail_with_reason(
        &mut self,
        claim: &Claim,
        cause: Failure,
        reason: &str,
        now: i64,
    ) -> Result<()> {
        let reason = crate::workflow_resilience::redact_summary(reason);
        self.fail_as(claim, cause, &reason, now)
    }

    /// The step's failure reads `label`, or `label: reason` when there is a
    /// reason. The label is the cause's code and, for a provider that asked
    /// for time, what it asked and what was done about it.
    fn fail_as(&mut self, claim: &Claim, cause: Failure, reason: &str, now: i64) -> Result<()> {
        let spend = self.step_spend_for(claim);
        let tx = self.write()?;
        valid_lease(&tx, claim, now)?;
        if let Some(spend) = &spend {
            crate::run_limits::record(&tx, spend, now)?;
        }
        // A ceiling stops the run for good: no retry, no on-error branch.
        let refused = match cause {
            Failure::LimitExceeded(kind) => Some(kind),
            _ => spend.as_ref().and_then(|spend| spend.refused),
        };
        let protected = crate::dispatch_receipts::protected(&claim.node);
        let retries = if protected
            && stop_unreconciled_dispatch(
                &tx,
                claim.run_id,
                &claim.node.id,
                Some(claim.epoch),
                now,
            )? {
            None
        } else if let Some(kind) = refused {
            stop_at_limit(&tx, claim.run_id, &claim.node.id, kind, now)?;
            None
        } else {
            let retry = !matches!(cause, Failure::Stopped)
                && crate::workflow_resilience::should_retry(
                    &claim.node,
                    cause.retryable(),
                    claim.attempt,
                );
            // Retrying an HTTP sequence would resend its acknowledged pages.
            // If permission to continue was revoked, stop the sequence too.
            let interrupted_http = protected
                && claim.node.kind == NodeKind::Http
                && (retry || matches!(cause, Failure::Stopped));
            if interrupted_http
                && stop_unreconciled_dispatch(&tx, claim.run_id, &claim.node.id, None, now)?
            {
                None
            } else {
                Some(retry)
            }
        };
        if let Some(retries) = retries {
            // What a step with attempts left does next. Only a provider
            // that asked for time makes the run's own time matter here.
            let plan = if retries {
                let left = match cause {
                    Failure::Throttled(_) => run_time_left(&tx, claim.run_id, now)?,
                    _ => None,
                };
                Some(crate::workflow_resilience::retry_plan(
                    &claim.node,
                    claim.attempt,
                    cause,
                    left,
                ))
            } else {
                None
            };
            let label = crate::workflow_resilience::planned_label(cause, plan);
            let failure = if reason.is_empty() {
                label
            } else {
                format!("{label}: {reason}")
            };
            let failure = failure.as_str();
            if let Some(crate::workflow_resilience::RetryPlan::After(wait)) = plan {
                let ready = now.saturating_add(wait);
                tx.execute(
                    "UPDATE steps SET state='ready',ready_ms=?3,failure=?4,worker=NULL,deadline_ms=NULL
                     WHERE run_id=?1 AND node_id=?2",
                    params![claim.run_id, claim.node.id, ready, failure],
                )?;
                // The event says when the step is tried again.
                tx.execute(
                    "INSERT INTO events(run_id,node_id,kind,time_ms,wake_ms)
                     VALUES (?1,?2,'step.retry_scheduled',?3,?4)",
                    params![claim.run_id, claim.node.id, now, ready],
                )?;
            } else {
                let (workflow_id, revision_number, _, _, _, _, _) = run_row(&tx, claim.run_id)?;
                let workflow = revision(&tx, &workflow_id, Some(revision_number))?.workflow;
                if !crate::workflow_resilience::settle_node_failure(
                    &tx,
                    &workflow,
                    claim.run_id,
                    &claim.node,
                    &claim.input,
                    failure,
                    now,
                )? {
                    terminal_failure(&tx, claim.run_id, &claim.node.id, failure, now)?;
                }
            }
            crate::workflow_resilience::refresh_run_telemetry(&tx, claim.run_id, now)?;
        }
        tx.commit()?;
        self.refresh_delegation_traces(claim.run_id, now)?;
        let _ = self.refresh_routine_history(now);
        let _ = self.capture_run_failure(claim.run_id, now);
        Ok(())
    }
}

impl SqliteStore {
    pub fn execute_memory_claim(&mut self, claim: &Claim, now: i64) -> Result<()> {
        let binding = claim
            .node
            .memory
            .as_ref()
            .ok_or_else(|| Error::Invalid("memory nodes require a memory binding".into()))?;
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let workspace_id = self.workflow_workspace_id(&view.workflow_id)?;
        match self.apply_memory_node_in(binding, claim.input.clone(), now, dry_run, &workspace_id) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }

    /// Resolves an `mcp_tool` step: `Ok(None)` when it settled without a live call
    /// (plan mode, builtin connector), otherwise the request to dispatch.
    pub fn prepare_mcp_tool_claim(
        &mut self,
        claim: &Claim,
        now: i64,
    ) -> Result<Option<(Payload, crate::workflow_mcp_tool::McpCall, bool)>> {
        let binding =
            claim.node.mcp_tool.as_ref().ok_or_else(|| {
                Error::Invalid("MCP tool nodes require a connector binding".into())
            })?;
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let outcome: Result<(Payload, crate::workflow_mcp_tool::McpCall, bool)> = (|| {
            let connector = self.mcp_connector(&binding.connector_id)?;
            let vars = self.vars_for_run(claim.run_id)?;
            let call =
                crate::workflow_mcp_tool::resolve(&connector, Some(binding), &vars, &claim.input)?;
            let mut output = crate::workflow_mcp_tool::describe(
                claim.input.clone(),
                &connector,
                binding.tool_name.as_deref(),
            );
            let builtin = connector.transport == crate::mcp_connectors::ConnectorTransport::Builtin;
            if dry_run {
                output.insert("planned".into(), serde_json::Value::Bool(true));
            } else if builtin {
                output.insert(
                    "mcp_status".into(),
                    serde_json::Value::String(connector.health_status.as_str().into()),
                );
                // A built-in connector is a catalog entry with no server behind it:
                // nothing was called, and the output says so.
                output.insert("simulated".into(), serde_json::Value::Bool(true));
            }
            validate_payload(&output)?;
            Ok((output, call, dry_run || builtin))
        })();
        match outcome {
            Ok((output, _, true)) => {
                self.finish(claim, &output, now)?;
                Ok(None)
            }
            Ok((output, call, false)) => Ok(Some((output, call, binding.fail_on_error))),
            Err(_) => {
                self.fail(claim, Failure::InvalidOutput, now)?;
                Ok(None)
            }
        }
    }
}

/// Ends a run at one of its ceilings: the step carries the ceiling's code
/// and the run is dead-lettered, as for any failure that is not retried.
pub(crate) fn stop_at_limit(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    kind: crate::run_limits::LimitKind,
    now: i64,
) -> Result<()> {
    event(tx, run, Some(node), "run.limit_exceeded", now)?;
    terminal_failure(tx, run, node, kind.code(), now)?;
    crate::ops_guard::count(crate::ops_guard::Counter::RunsStoppedByLimit, 1);
    Ok(())
}

pub(crate) fn finish_step(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    output: &Payload,
    now: i64,
) -> Result<()> {
    finish_step_with_ports(tx, run, node, output, None, now)
}

pub(crate) fn finish_step_with_ports(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    output: &Payload,
    item_ports: Option<&[Port]>,
    now: i64,
) -> Result<()> {
    let joined_graph = workflow_join::enabled(tx, run)?;
    let joined = if joined_graph && item_ports.is_none() {
        workflow_join::output(tx, run, node)?
    } else {
        None
    };
    let decision = if joined.is_none() && item_ports.is_none() {
        Decision::for_step(tx, run, node)?
    } else {
        None
    };
    let switch = if decision.is_none() && item_ports.is_none() {
        crate::workflow_switch::SwitchDecision::for_step(tx, run, node)?
    } else {
        None
    };
    if joined
        .as_ref()
        .is_some_and(|value| validate_payload(value).is_err())
    {
        return terminal_failure(tx, run, node, Failure::InvalidOutput.code(), now);
    }
    let switch_output = switch.as_ref().map(|choice| {
        let mut payload = choice.input.clone();
        payload.insert(
            "switch_branch".into(),
            serde_json::Value::String(choice.branch.clone()),
        );
        payload
    });
    let output = joined
        .as_ref()
        .or(switch_output.as_ref())
        .or_else(|| decision.as_ref().map(|choice| &choice.input))
        .unwrap_or(output);
    tx.execute(
        "UPDATE steps SET state='succeeded',output=?3,worker=NULL,deadline_ms=NULL,failure=NULL
         WHERE run_id=?1 AND node_id=?2",
        params![run, node, encode(output)?],
    )?;
    event(tx, run, Some(node), "step.succeeded", now)?;
    if let Some(item_ports) = item_ports {
        if let [only] = item_ports
            && only != &Port::Main
        {
            tx.execute(
                "UPDATE steps SET chosen_branch=?3 WHERE run_id=?1 AND node_id=?2",
                params![run, node, only.as_str()],
            )?;
        }
        workflow_join::resolve_ports(tx, run, node, Some(item_ports), now)?;
    } else if joined_graph {
        if let Some(choice) = &decision {
            choice.record_selection(tx, run, node, now)?;
        }
        let mut selected = decision
            .as_ref()
            .map(|choice| choice.port.clone())
            .or_else(|| {
                switch
                    .as_ref()
                    .and_then(|choice| Port::parse(&choice.branch).ok())
            });
        if selected.is_none() {
            let (workflow_id, revision_number): (String, i64) = tx.query_row(
                "SELECT workflow_id, revision FROM runs WHERE id=?1",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let workflow = revision(tx, &workflow_id, Some(revision_number))?.workflow;
            if workflow.edges.iter().any(|edge| {
                edge.from == node
                    && edge.from_port.as_ref().map(|port| port.as_str()) == Some("error")
            }) {
                selected = Some(Port::Main);
                tx.execute(
                    "UPDATE steps SET chosen_branch='main' WHERE run_id=?1 AND node_id=?2",
                    params![run, node],
                )?;
            }
        }
        if let Some(choice) = switch {
            choice.record_selection(tx, run, node, now)?;
        }
        workflow_join::resolve(tx, run, node, selected, now)?;
    } else if let Some(decision) = decision {
        decision.record(tx, run, node, now)?;
    } else if let Some(switch) = switch {
        switch.record(tx, run, node, now)?;
    } else {
        workflow_mcp::open_child_gate(tx, run, node, now)?;
        tx.execute(
            "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND parent_id=?2 AND state='waiting'",
            params![run,node,now],
        )?;
    }
    permission::settle_run(tx, run, now)?;
    crate::workflow_resilience::refresh_run_telemetry(tx, run, now)?;
    crate::workflow_static_data::complete_if_idle(tx, run, now)
}

impl ExecutionEvents for SqliteStore {
    fn events(&self, run_id: i64, after: i64, limit: u32) -> Result<Vec<Event>> {
        run_row(&self.connection, run_id)?;
        let mut statement = self.connection.prepare(
            "SELECT sequence,run_id,node_id,kind,time_ms,worker,approval_generation,operator,branch,decision,wake_ms,batch_first,batch_next FROM events
             WHERE run_id=?1 AND sequence>?2 ORDER BY sequence LIMIT ?3",
        )?;
        let rows = statement.query(params![run_id, after, limit.clamp(1, 200)])?;
        let mut rows = rows;
        let mut events = Vec::new();
        while let Some(r) = rows.next()? {
            events.push(Event {
                sequence: r.get(0)?,
                run_id: r.get(1)?,
                node_id: r.get(2)?,
                kind: r.get(3)?,
                time_ms: r.get(4)?,
                worker: r.get(5)?,
                approval_generation: r.get(6)?,
                operator: r.get(7)?,
                branch: Port::from_checkpoint(r.get(8)?)?,
                decision: r.get(9)?,
                wake_ms: r.get(10)?,
                batch_first: r.get(11)?,
                batch_next: r.get(12)?,
            });
        }
        Ok(events)
    }
}

pub(crate) fn check_scope(profile: &str, id: &str) -> Result<()> {
    if !valid_id(profile) || !valid_id(id) {
        return Err(Error::Invalid(
            "invalid profile, session or memory id".into(),
        ));
    }
    Ok(())
}

pub(crate) fn memory_note(
    connection: &Connection,
    profile: &str,
    key: &str,
    now: i64,
) -> Result<Option<MemoryNote>> {
    Ok(connection
        .query_row(
            "SELECT key,value,updated_ms,expires_ms FROM profile_memory WHERE profile=?1 AND key=?2
             AND (expires_ms IS NULL OR expires_ms>?3)",
            params![profile, key, now],
            |r| {
                Ok(MemoryNote {
                    key: r.get(0)?,
                    value: r.get(1)?,
                    updated_ms: r.get(2)?,
                    expires_ms: r.get(3)?,
                })
            },
        )
        .optional()?)
}

fn memory_now_ms() -> i64 {
    i64::try_from(UNIX_EPOCH.elapsed().unwrap_or_default().as_millis()).unwrap_or(i64::MAX)
}

impl SqliteStore {
    pub fn remember(
        &mut self,
        profile: &str,
        key: &str,
        value: String,
        now: i64,
    ) -> Result<MemoryNote> {
        self.remember_with_retention(profile, key, value, None, || Ok(now))
    }

    pub fn remember_with_retention(
        &mut self,
        profile: &str,
        key: &str,
        value: String,
        retention: Option<MemoryRetention>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<MemoryNote> {
        check_scope(profile, key)?;
        if value.is_empty() || value.len() > MAX_MEMORY_BYTES {
            return Err(Error::Invalid(
                "memory value must contain 1 to 4096 bytes".into(),
            ));
        }
        let tx = self.write()?;
        let now = clock()?;
        tx.execute(
            "DELETE FROM profile_memory WHERE profile=?1 AND expires_ms<=?2",
            params![profile, now],
        )?;
        let previous = memory_note(&tx, profile, key, now)?;
        let expires_ms = match retention {
            None => previous.as_ref().and_then(|note| note.expires_ms),
            Some(MemoryRetention::UntilDeleted) => None,
            Some(MemoryRetention::Until { expires_ms }) => {
                if !expires_ms
                    .checked_sub(now)
                    .is_some_and(|remaining| (1..=MEMORY_RETENTION_LIMIT_MS).contains(&remaining))
                {
                    return Err(Error::Invalid(
                        "memory expiry must be in the next 365 days".into(),
                    ));
                }
                Some(expires_ms)
            }
        };
        let total: u32 = tx.query_row(
            "SELECT COUNT(*) FROM profile_memory WHERE profile=?1",
            [profile],
            |r| r.get(0),
        )?;
        if total >= MAX_MEMORIES_PER_PROFILE && previous.is_none() {
            return Err(Error::Conflict("profile memory limit reached".into()));
        }
        tx.execute(
            "INSERT INTO profile_memory(profile,key,value,updated_ms,expires_ms) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(profile,key) DO UPDATE SET value=excluded.value,
                 updated_ms=excluded.updated_ms,expires_ms=excluded.expires_ms",
            params![profile, key, value, now, expires_ms],
        )?;
        tx.commit()?;
        Ok(MemoryNote {
            key: key.to_owned(),
            value,
            updated_ms: now,
            expires_ms,
        })
    }

    pub fn recall(&self, profile: &str, key: &str) -> Result<MemoryNote> {
        self.recall_at(profile, key, memory_now_ms())
    }

    pub fn recall_at(&self, profile: &str, key: &str, now: i64) -> Result<MemoryNote> {
        check_scope(profile, key)?;
        memory_note(&self.connection, profile, key, now)?.ok_or(Error::NotFound)
    }

    /// Search an authorized profile. The caller must validate the session and profile scope.
    pub fn search_memory(
        &self,
        profile: &str,
        query: &str,
        limit: usize,
        after: Option<&str>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<MemorySearchPage> {
        if !valid_id(profile) || after.is_some_and(|key| !valid_id(key)) {
            return Err(Error::Invalid(
                "invalid memory search scope or cursor".into(),
            ));
        }
        if query.len() > MEMORY_SEARCH_MAX_QUERY_BYTES
            || query.contains('\0')
            || query
                .trim_matches([' ', '\t', '\r', '\n', '\x0b', '\x0c'])
                .is_empty()
        {
            return Err(Error::Invalid("invalid memory search query".into()));
        }
        if !(1..=MEMORY_SEARCH_MAX_PAGE).contains(&limit) {
            return Err(Error::Invalid("invalid memory search page size".into()));
        }

        let mut statement = self.connection.prepare_cached(
            "SELECT key,updated_ms,expires_ms FROM profile_memory
             WHERE profile=?1 AND key COLLATE BINARY>?2
                 AND (expires_ms IS NULL OR expires_ms>?3)
                 AND (instr(key,?4)>0 OR instr(value,?4)>0)
             ORDER BY key COLLATE BINARY LIMIT ?5",
        )?;
        let now = clock()?;
        let rows = statement.query_map(
            params![profile, after.unwrap_or(""), now, query, limit + 1],
            |row| {
                Ok(RecalledMemory {
                    key: row.get(0)?,
                    updated_ms: row.get(1)?,
                    expires_ms: row.get(2)?,
                })
            },
        )?;
        let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut next_after = None;
        if items.len() > limit {
            items.truncate(limit);
            next_after = items.last().map(|item| item.key.clone());
        }
        Ok(MemorySearchPage { items, next_after })
    }

    pub fn forget(&mut self, profile: &str, key: &str) -> Result<()> {
        self.forget_with_clock(profile, key, || Ok(memory_now_ms()))
    }

    pub fn forget_with_clock(
        &mut self,
        profile: &str,
        key: &str,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        check_scope(profile, key)?;
        let tx = self.write()?;
        let now = clock()?;
        let changed = tx.execute(
            "DELETE FROM profile_memory WHERE profile=?1 AND key=?2
             AND (expires_ms IS NULL OR expires_ms>?3)",
            params![profile, key, now],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn prune_expired_memory(&mut self, clock: impl FnOnce() -> Result<i64>) -> Result<usize> {
        let tx = self.write()?;
        let now = clock()?;
        let count = tx.execute(
            "DELETE FROM profile_memory WHERE (profile,key) IN (
                 SELECT profile,key FROM profile_memory WHERE expires_ms<=?1
                 ORDER BY expires_ms,profile,key LIMIT ?2
             )",
            params![now, MEMORY_PRUNE_BATCH],
        )?;
        tx.commit()?;
        Ok(count)
    }

    pub fn agent_turn(
        &mut self,
        profile: &str,
        session: &str,
        request: TurnRequest,
        provider: &impl AgentProvider,
        now: i64,
    ) -> Result<TurnRecord> {
        self.agent_turn_scoped(
            SkillAccess::Legacy,
            profile,
            session,
            request,
            provider,
            || Ok(now),
        )
    }

    pub fn agent_turn_scoped(
        &mut self,
        access: SkillAccess<'_>,
        profile: &str,
        session: &str,
        request: TurnRequest,
        provider: &impl AgentProvider,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<TurnRecord> {
        check_scope(profile, session)?;
        request.validate()?;
        if request.skill.is_some() {
            access.require_profile(profile)?;
        }
        let source = encode(&request)?;
        let tx = self.write()?;
        let now = clock()?;
        let existing = tx
            .query_row(
                "SELECT id,request,input,reply,created_ms FROM agent_turns
             WHERE profile=?1 AND session=?2 AND request_key=?3",
                params![profile, session, request.request_key],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        let admission = request
            .skill
            .as_ref()
            .map(|selection| selection.admit(&tx, access, profile))
            .transpose()?;

        let (id, input, reply, created_ms) = if let Some((id, previous, input, reply, created_ms)) =
            existing
        {
            if previous != source {
                return Err(Error::Conflict(
                    "turn key already has a different request".into(),
                ));
            }
            (id, input, decode(&reply)?, created_ms)
        } else {
            let skill = admission
                .as_ref()
                .map(|admission| admission.attach(&tx, access))
                .transpose()?;
            let recalled = match request.recall_key {
                Some(key) => memory_note(&tx, profile, &key, now)?,
                None => None,
            };
            let recalled_source = recalled
                .as_ref()
                .filter(|note| note.expires_ms.is_some())
                .map(RecalledMemory::from);
            let tool_result = request
                .tool
                .as_ref()
                .map(|call| ToolRegistry::local().execute(call))
                .transpose()?;
            let mut reply = provider.answer(TurnContext {
                input: request.input.clone(),
                recalled,
                tool_result,
                skill,
            });
            if recalled_source.is_some() {
                reply.recalled = None;
            }
            reply.recalled_source = recalled_source;
            tx.execute(
                "INSERT INTO agent_turns(profile,session,request_key,request,input,reply,created_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![profile,session,request.request_key,source,request.input,encode(&reply)?,now],
            )?;
            (tx.last_insert_rowid(), request.input, reply, now)
        };
        tx.commit()?;
        Ok(TurnRecord {
            id,
            profile: profile.to_owned(),
            session: session.to_owned(),
            input,
            reply,
            created_ms,
            skill: request.skill,
        })
    }

    pub fn agent_history(
        &self,
        profile: &str,
        session: &str,
        before: i64,
    ) -> Result<Vec<TurnRecord>> {
        check_scope(profile, session)?;
        let mut statement = self.connection.prepare(
            "SELECT id,input,reply,created_ms,json_extract(request,'$.skill') FROM agent_turns
             WHERE profile=?1 AND session=?2 AND id<?3 ORDER BY id DESC LIMIT 50",
        )?;
        let rows = statement.query_map(params![profile, session, before], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, Option<String>>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (id, input, reply, created_ms, skill) = row?;
            Ok(TurnRecord {
                id,
                profile: profile.to_owned(),
                session: session.to_owned(),
                input,
                reply: decode(&reply)?,
                created_ms,
                skill: skill.as_deref().map(decode::<SkillSelection>).transpose()?,
            })
        })
        .collect()
    }
}
