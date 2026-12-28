//! Autonomous Studio routines that bind saved workflows and record run history.
use crate::model::{Error, Payload, Result, StartRun, Workflow, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::permission::{PermissionMode, plan_workflow};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_nodes::{
    TriggerBinding, TriggerType, upcoming_fire_ms, valid_http_method, valid_webhook_path,
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 29;
pub const MAX_ROUTINES: i64 = 128;
const MAX_NAME: usize = 120;
const MAX_HISTORY: u32 = 100;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workspace_memory (
    id TEXT PRIMARY KEY,
    namespace TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    tags TEXT NOT NULL,
    scope TEXT NOT NULL,
    updated_ms INTEGER NOT NULL,
    UNIQUE(namespace, key, scope)
);
CREATE INDEX workspace_memory_lookup ON workspace_memory(namespace, scope, key);
CREATE TABLE workspace_routines (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    revision INTEGER,
    trigger_type TEXT NOT NULL CHECK(trigger_type IN ('manual','schedule','webhook')),
    schedule TEXT,
    webhook_path TEXT,
    webhook_method TEXT,
    secret_env TEXT,
    permission_mode TEXT NOT NULL CHECK(permission_mode IN ('manual','auto','plan','full_access')),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    input TEXT NOT NULL,
    next_ms INTEGER,
    last_run_ms INTEGER,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms >= created_ms)
);
CREATE INDEX workspace_routines_due ON workspace_routines(next_ms, id)
    WHERE enabled=1 AND trigger_type='schedule' AND next_ms IS NOT NULL;
CREATE TABLE workspace_routine_runs (
    id INTEGER PRIMARY KEY,
    routine_id TEXT NOT NULL REFERENCES workspace_routines(id) ON DELETE CASCADE,
    run_id INTEGER REFERENCES runs(id),
    trigger_source TEXT NOT NULL,
    status TEXT NOT NULL,
    permission_mode TEXT NOT NULL,
    dry_run INTEGER NOT NULL CHECK(dry_run IN (0,1)),
    duration_ms INTEGER,
    summary TEXT,
    created_ms INTEGER NOT NULL,
    finished_ms INTEGER
);
CREATE INDEX workspace_routine_runs_routine ON workspace_routine_runs(routine_id, id DESC);
PRAGMA user_version=29;
";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineDraft {
    pub id: String,
    pub name: String,
    pub workflow_id: String,
    #[serde(default)]
    pub revision: Option<i64>,
    #[serde(default)]
    pub trigger: TriggerBinding,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub input: Payload,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineUpdate {
    pub name: String,
    pub workflow_id: String,
    #[serde(default)]
    pub revision: Option<i64>,
    #[serde(default)]
    pub trigger: TriggerBinding,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default)]
    pub input: Payload,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoutineView {
    pub id: String,
    pub name: String,
    pub workflow_id: String,
    pub revision: Option<i64>,
    pub trigger: TriggerBinding,
    pub permission_mode: PermissionMode,
    pub enabled: bool,
    pub input: Payload,
    pub next_ms: Option<i64>,
    pub last_run_ms: Option<i64>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoutineRunView {
    pub id: i64,
    pub routine_id: String,
    pub run_id: Option<i64>,
    pub trigger_source: String,
    pub status: String,
    pub permission_mode: PermissionMode,
    pub dry_run: bool,
    pub duration_ms: Option<i64>,
    pub summary: Option<String>,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RoutineRunResult {
    pub routine: RoutineView,
    pub history: RoutineRunView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<crate::permission::ExecutionPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
}

impl RoutineDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) || !valid_id(&self.workflow_id) {
            return Err(Error::Invalid("invalid routine or workflow id".into()));
        }
        if !valid_text(&self.name, MAX_NAME, false) {
            return Err(Error::Invalid(
                "routine name must contain 1 to 120 bytes".into(),
            ));
        }
        self.trigger.validate()?;
        crate::model::validate_payload(&self.input)?;
        if serde_json::to_string(&self.input)
            .ok()
            .is_some_and(|encoded| contains_secret_material(&encoded))
        {
            return Err(Error::Invalid(
                "routine input cannot include raw secret material".into(),
            ));
        }
        if let Some(secret) = &self.trigger.secret_env
            && !valid_env_name(secret)
        {
            return Err(Error::Invalid(
                "secret_env must be an uppercase environment variable name".into(),
            ));
        }
        Ok(())
    }
}

fn read_routine(row: &Row<'_>) -> rusqlite::Result<RoutineView> {
    let trigger_type = match row.get::<_, String>(4)?.as_str() {
        "schedule" => TriggerType::Schedule,
        "webhook" => TriggerType::Webhook,
        _ => TriggerType::Manual,
    };
    let input: Payload = serde_json::from_str(&row.get::<_, String>(11)?).unwrap_or_default();
    Ok(RoutineView {
        id: row.get(0)?,
        name: row.get(1)?,
        workflow_id: row.get(2)?,
        revision: row.get(3)?,
        trigger: TriggerBinding {
            trigger_type,
            schedule: row.get(5)?,
            path: row.get(6)?,
            method: row.get(7)?,
            secret_env: row.get(8)?,
            response_mode: None,
            options: None,
        },
        permission_mode: PermissionMode::parse(&row.get::<_, String>(9)?)
            .ok()
            .unwrap_or(PermissionMode::Auto),
        enabled: row.get::<_, i64>(10)? == 1,
        input,
        next_ms: row.get(12)?,
        last_run_ms: row.get(13)?,
        created_ms: row.get(14)?,
        updated_ms: row.get(15)?,
    })
}

const ROUTINE_COLUMNS: &str = "id,name,workflow_id,revision,trigger_type,schedule,webhook_path,webhook_method,secret_env,permission_mode,enabled,input,next_ms,last_run_ms,created_ms,updated_ms";

fn read_history(row: &Row<'_>) -> rusqlite::Result<RoutineRunView> {
    Ok(RoutineRunView {
        id: row.get(0)?,
        routine_id: row.get(1)?,
        run_id: row.get(2)?,
        trigger_source: row.get(3)?,
        status: row.get(4)?,
        permission_mode: PermissionMode::parse(&row.get::<_, String>(5)?)
            .ok()
            .unwrap_or(PermissionMode::Auto),
        dry_run: row.get::<_, i64>(6)? == 1,
        duration_ms: row.get(7)?,
        summary: row.get(8)?,
        created_ms: row.get(9)?,
        finished_ms: row.get(10)?,
    })
}

impl SqliteStore {
    fn routine_workspace_id(&self, id: &str) -> Result<String> {
        self.connection
            .query_row(
                "SELECT COALESCE(workspace_id, 'default') FROM workspace_routines WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn require_routine_workflow_workspace(
        &self,
        workflow_id: &str,
        workspace_id: &str,
    ) -> Result<()> {
        if self.workflow_workspace_id(workflow_id)? != workspace_id {
            return Err(Error::Invalid(
                "routine workflow belongs to another workspace".into(),
            ));
        }
        Ok(())
    }

    pub fn list_workspace_routines(&self) -> Result<Vec<RoutineView>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ROUTINE_COLUMNS} FROM workspace_routines ORDER BY id"
        ))?;
        let rows = statement.query_map([], read_routine)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn list_workspace_routines_in(&self, workspace_id: &str) -> Result<Vec<RoutineView>> {
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ROUTINE_COLUMNS} FROM workspace_routines
             WHERE COALESCE(workspace_id, 'default')=?1 ORDER BY id"
        ))?;
        let rows = statement.query_map([&workspace_id], read_routine)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn workspace_routine(&self, id: &str) -> Result<RoutineView> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid routine id".into()));
        }
        self.connection
            .query_row(
                &format!("SELECT {ROUTINE_COLUMNS} FROM workspace_routines WHERE id=?1"),
                [id],
                read_routine,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_workspace_routine(
        &mut self,
        draft: RoutineDraft,
        now: i64,
    ) -> Result<RoutineView> {
        self.create_workspace_routine_in(draft, crate::studio_workspaces::DEFAULT_WORKSPACE, now)
    }

    pub fn create_workspace_routine_in(
        &mut self,
        draft: RoutineDraft,
        workspace_id: &str,
        now: i64,
    ) -> Result<RoutineView> {
        draft.validate()?;
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        self.require_routine_workflow_workspace(&draft.workflow_id, &workspace_id)?;
        WorkflowStore::revision(self, &draft.workflow_id, draft.revision)?;
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM workspace_routines", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_ROUTINES {
            return Err(Error::Capacity);
        }
        if self.workspace_routine(&draft.id).is_ok() {
            return Err(Error::Conflict("routine already exists".into()));
        }
        let next_ms = next_due(&draft.trigger, draft.enabled, now)?;
        let input = serde_json::to_string(&draft.input)
            .map_err(|_| Error::Invalid("invalid routine input".into()))?;
        self.connection.execute(
            "INSERT INTO workspace_routines(
                id,name,workflow_id,revision,trigger_type,schedule,webhook_path,webhook_method,
                secret_env,permission_mode,enabled,input,next_ms,last_run_ms,created_ms,updated_ms,
                workspace_id
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL,?14,?14,?15)",
            params![
                draft.id,
                draft.name,
                draft.workflow_id,
                draft.revision,
                draft.trigger.trigger_type.as_str(),
                draft.trigger.schedule,
                draft.trigger.path,
                draft.trigger.method.or_else(|| {
                    (draft.trigger.trigger_type == TriggerType::Webhook).then(|| "POST".into())
                }),
                draft.trigger.secret_env,
                draft.permission_mode.as_str(),
                i64::from(draft.enabled),
                input,
                next_ms,
                now,
                workspace_id
            ],
        )?;
        self.workspace_routine(&draft.id)
    }

    pub fn update_workspace_routine(
        &mut self,
        id: &str,
        update: RoutineUpdate,
        now: i64,
    ) -> Result<RoutineView> {
        let current = self.workspace_routine(id)?;
        let draft = RoutineDraft {
            id: id.into(),
            name: update.name,
            workflow_id: update.workflow_id,
            revision: update.revision,
            trigger: update.trigger,
            permission_mode: update.permission_mode,
            enabled: current.enabled,
            input: update.input,
        };
        draft.validate()?;
        let workspace_id = self.routine_workspace_id(id)?;
        self.require_routine_workflow_workspace(&draft.workflow_id, &workspace_id)?;
        WorkflowStore::revision(self, &draft.workflow_id, draft.revision)?;
        let next_ms = next_due(&draft.trigger, current.enabled, now)?;
        let input = serde_json::to_string(&draft.input)
            .map_err(|_| Error::Invalid("invalid routine input".into()))?;
        self.connection.execute(
            "UPDATE workspace_routines SET
                name=?2, workflow_id=?3, revision=?4, trigger_type=?5, schedule=?6,
                webhook_path=?7, webhook_method=?8, secret_env=?9, permission_mode=?10,
                input=?11, next_ms=?12, updated_ms=?13
             WHERE id=?1",
            params![
                id,
                draft.name,
                draft.workflow_id,
                draft.revision,
                draft.trigger.trigger_type.as_str(),
                draft.trigger.schedule,
                draft.trigger.path,
                draft.trigger.method.or_else(|| {
                    (draft.trigger.trigger_type == TriggerType::Webhook).then(|| "POST".into())
                }),
                draft.trigger.secret_env,
                draft.permission_mode.as_str(),
                input,
                next_ms,
                now
            ],
        )?;
        self.workspace_routine(id)
    }

    pub fn delete_workspace_routine(&mut self, id: &str) -> Result<()> {
        self.workspace_routine(id)?;
        self.connection.execute(
            "DELETE FROM workspace_routine_runs WHERE routine_id=?1",
            [id],
        )?;
        self.connection
            .execute("DELETE FROM workspace_routines WHERE id=?1", [id])?;
        Ok(())
    }

    pub fn set_workspace_routine_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        now: i64,
    ) -> Result<RoutineView> {
        let current = self.workspace_routine(id)?;
        let next_ms = next_due(&current.trigger, enabled, now)?;
        self.connection.execute(
            "UPDATE workspace_routines SET enabled=?2, next_ms=?3, updated_ms=?4 WHERE id=?1",
            params![id, i64::from(enabled), next_ms, now],
        )?;
        self.workspace_routine(id)
    }

    pub fn plan_workspace_routine(&mut self, id: &str, now: i64) -> Result<RoutineRunResult> {
        let routine = self.workspace_routine(id)?;
        let workspace_id = self.routine_workspace_id(id)?;
        self.require_routine_workflow_workspace(&routine.workflow_id, &workspace_id)?;
        let revision = WorkflowStore::revision(self, &routine.workflow_id, routine.revision)?;
        let plan = plan_workflow(&revision.workflow, revision.revision)?;
        let summary = format!(
            "Plan preview for {} revision {} with {} nodes",
            routine.workflow_id,
            revision.revision,
            plan.nodes.len()
        );
        let history = self.record_routine_run(RoutineRunWrite {
            routine_id: id,
            run_id: None,
            source: "plan",
            status: "planned",
            mode: routine.permission_mode,
            dry_run: true,
            duration_ms: Some(0),
            summary: Some(&summary),
            created_ms: now,
            finished_ms: Some(now),
        })?;
        Ok(RoutineRunResult {
            routine,
            history,
            plan: Some(plan),
            run_id: None,
        })
    }

    pub fn run_workspace_routine(
        &mut self,
        id: &str,
        source: &str,
        extra: Payload,
        now: i64,
    ) -> Result<RoutineRunResult> {
        let routine = self.workspace_routine(id)?;
        if !routine.enabled && source != "manual" && source != "plan" {
            return Err(Error::Conflict("routine is disabled".into()));
        }
        if source == "schedule" {
            // The slot is used up before anything can go wrong with it. A
            // routine in plan mode, or one whose run cannot be queued, would
            // otherwise stay due and be fired again twice a second for ever.
            let next = next_due(&routine.trigger, routine.enabled, now).unwrap_or(None);
            self.connection.execute(
                "UPDATE workspace_routines SET next_ms=?2 WHERE id=?1",
                params![id, next],
            )?;
        }
        let workspace_id = self.routine_workspace_id(id)?;
        if self.workflow_workspace_id(&routine.workflow_id)? != workspace_id {
            let reason = "Routine workflow belongs to another workspace.";
            self.record_routine_run(RoutineRunWrite {
                routine_id: id,
                run_id: None,
                source,
                status: "blocked",
                mode: routine.permission_mode,
                dry_run: false,
                duration_ms: Some(0),
                summary: Some(reason),
                created_ms: now,
                finished_ms: Some(now),
            })?;
            return Err(Error::Conflict(reason.into()));
        }
        if routine.permission_mode == PermissionMode::Plan {
            return self.plan_workspace_routine(id, now);
        }
        let workflow = WorkflowStore::revision(self, &routine.workflow_id, routine.revision)?;
        // A routine must never republish a shared workflow to change its
        // permission mode. Match the selected revision before admitting work.
        if crate::permission::workflow_mode(&workflow.workflow) != routine.permission_mode {
            let selection = if routine.revision.is_some() {
                "Pinned"
            } else {
                "Latest"
            };
            let reason = format!(
                "{selection} workflow revision {} has permission mode {}, but routine requests {}; choose a matching revision or change the routine mode.",
                workflow.revision,
                crate::permission::workflow_mode(&workflow.workflow).as_str(),
                routine.permission_mode.as_str()
            );
            self.record_routine_run(RoutineRunWrite {
                routine_id: id,
                run_id: None,
                source,
                status: "blocked",
                mode: routine.permission_mode,
                dry_run: false,
                duration_ms: Some(0),
                summary: Some(&reason),
                created_ms: now,
                finished_ms: Some(now),
            })?;
            return Err(Error::Conflict(reason));
        }
        let mut input = routine.input.clone();
        input.extend(extra);
        input.insert(
            "trigger".into(),
            json!({
                "type": routine.trigger.trigger_type.as_str(),
                "source": source,
                "routine_id": routine.id,
                "fired_ms": now,
                "schedule": routine.trigger.schedule,
                "path": routine.trigger.path,
                "method": routine.trigger.method,
            }),
        );
        if contains_secret_material(&Value::Object(input.clone()).to_string()) {
            return Err(Error::Invalid(
                "routine input cannot include raw secret material".into(),
            ));
        }
        let admission = self.submit(
            StartRun {
                stop_after: None,
                workflow_id: routine.workflow_id.clone(),
                input,
                idempotency_key: None,
                revision: Some(workflow.revision),
            },
            now,
        )?;
        self.connection.execute(
            "UPDATE workspace_routines SET last_run_ms=?2, next_ms=?3, updated_ms=?2 WHERE id=?1",
            params![id, now, next_due(&routine.trigger, routine.enabled, now)?],
        )?;
        let history = self.record_routine_run(RoutineRunWrite {
            routine_id: id,
            run_id: Some(admission.run_id),
            source,
            status: "queued",
            mode: routine.permission_mode,
            dry_run: false,
            duration_ms: None,
            summary: Some("Workflow run submitted"),
            created_ms: now,
            finished_ms: None,
        })?;
        self.refresh_routine_history(now)?;
        Ok(RoutineRunResult {
            routine: self.workspace_routine(id)?,
            history: self.routine_run(history.id)?,
            plan: None,
            run_id: Some(admission.run_id),
        })
    }

    pub fn list_workspace_routine_runs(
        &mut self,
        id: &str,
        limit: u32,
        now: i64,
    ) -> Result<Vec<RoutineRunView>> {
        self.workspace_routine(id)?;
        self.refresh_routine_history(now)?;
        let limit = limit.clamp(1, MAX_HISTORY);
        let mut statement = self.connection.prepare(
            "SELECT id,routine_id,run_id,trigger_source,status,permission_mode,dry_run,
                    duration_ms,summary,created_ms,finished_ms
             FROM workspace_routine_runs WHERE routine_id=?1 ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![id, limit], read_history)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn due_schedule_routines(&self, now: i64) -> Result<Vec<RoutineView>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ROUTINE_COLUMNS} FROM workspace_routines
             WHERE enabled=1 AND trigger_type='schedule' AND next_ms IS NOT NULL AND next_ms<=?1
             ORDER BY next_ms, id LIMIT 16"
        ))?;
        let rows = statement.query_map([now], read_routine)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn webhook_routine(&self, path: &str, method: &str) -> Result<RoutineView> {
        if !valid_webhook_path(path) || !valid_http_method(method) {
            return Err(Error::Invalid("invalid webhook trigger".into()));
        }
        self.connection
            .query_row(
                &format!(
                    "SELECT {ROUTINE_COLUMNS} FROM workspace_routines
                     WHERE enabled=1 AND trigger_type='webhook' AND webhook_path=?1
                       AND webhook_method=?2 LIMIT 1"
                ),
                params![path, method],
                read_routine,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn refresh_routine_history(&mut self, now: i64) -> Result<()> {
        let pending = {
            let mut statement = self.connection.prepare(
                "SELECT id, run_id, created_ms FROM workspace_routine_runs
                 WHERE dry_run=0 AND finished_ms IS NULL AND run_id IS NOT NULL",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (history_id, run_id, created_ms) in pending {
            let view = match self.run(run_id) {
                Ok(view) => view,
                Err(_) => continue,
            };
            if matches!(
                view.state.as_str(),
                "succeeded" | "failed" | "cancelled" | "dead_letter"
            ) {
                let duration = view.finished_ms.unwrap_or(now).saturating_sub(created_ms);
                let pinned = WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?;
                let summary = summarize_run(&view, &pinned.workflow);
                self.connection.execute(
                    "UPDATE workspace_routine_runs
                     SET status=?2, duration_ms=?3, summary=?4, finished_ms=?5
                     WHERE id=?1",
                    params![
                        history_id,
                        view.state,
                        duration,
                        summary,
                        view.finished_ms.unwrap_or(now)
                    ],
                )?;
            } else {
                self.connection.execute(
                    "UPDATE workspace_routine_runs SET status=?2 WHERE id=?1",
                    params![history_id, view.state],
                )?;
            }
        }
        Ok(())
    }

    fn routine_run(&self, id: i64) -> Result<RoutineRunView> {
        self.connection
            .query_row(
                "SELECT id,routine_id,run_id,trigger_source,status,permission_mode,dry_run,
                        duration_ms,summary,created_ms,finished_ms
                 FROM workspace_routine_runs WHERE id=?1",
                [id],
                read_history,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn record_routine_run(&mut self, write: RoutineRunWrite<'_>) -> Result<RoutineRunView> {
        let summary = write.summary.map(redact_summary);
        self.connection.execute(
            "INSERT INTO workspace_routine_runs(
                routine_id,run_id,trigger_source,status,permission_mode,dry_run,
                duration_ms,summary,created_ms,finished_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                write.routine_id,
                write.run_id,
                write.source,
                write.status,
                write.mode.as_str(),
                i64::from(write.dry_run),
                write.duration_ms,
                summary,
                write.created_ms,
                write.finished_ms
            ],
        )?;
        self.routine_run(self.connection.last_insert_rowid())
    }
}

struct RoutineRunWrite<'a> {
    routine_id: &'a str,
    run_id: Option<i64>,
    source: &'a str,
    status: &'a str,
    mode: PermissionMode,
    dry_run: bool,
    duration_ms: Option<i64>,
    summary: Option<&'a str>,
    created_ms: i64,
    finished_ms: Option<i64>,
}

fn next_due(trigger: &TriggerBinding, enabled: bool, now: i64) -> Result<Option<i64>> {
    if !enabled || trigger.trigger_type != TriggerType::Schedule {
        return Ok(None);
    }
    let expression = trigger
        .schedule
        .as_deref()
        .ok_or_else(|| Error::Invalid("schedule triggers require an expression".into()))?;
    // A one-shot time that is behind leaves the routine with nothing due.
    upcoming_fire_ms(expression, now)
}

fn memory_effects(workflow: &Workflow, steps: &[crate::model::StepView]) -> (bool, bool) {
    use crate::workflow_nodes::MemoryOp;
    let mut read = false;
    let mut updated = false;
    for step in steps {
        if step.state != "succeeded" || step.attempt == 0 || step.not_run || step.restored {
            continue;
        }
        let Some(node) = workflow.node(&step.node_id) else {
            continue;
        };
        if node.disabled
            || crate::workflow_pin::is_pinned(node)
            || crate::permission::is_plan(crate::permission::effective_mode(workflow, node))
        {
            continue;
        }
        let (Some(binding), Some(output)) = (&node.memory, &step.output) else {
            continue;
        };
        if node.kind != crate::model::NodeKind::Memory {
            continue;
        }
        match binding.operation {
            MemoryOp::Read | MemoryOp::Search => read = true,
            MemoryOp::Write => {
                updated |= output.get("memory_written").and_then(Value::as_bool) == Some(true);
            }
            MemoryOp::Delete => {
                updated |= output.get("memory_deleted").and_then(Value::as_bool) == Some(true);
            }
        }
    }
    (read, updated)
}

fn summarize_run(view: &crate::model::RunView, workflow: &Workflow) -> String {
    let mut parts = vec![format!("run {} {}", view.id, view.state)];
    if let Some(reply) = view
        .output
        .values()
        .find_map(|payload| payload.get("reply").and_then(Value::as_str))
    {
        parts.push(format!("delegation: {reply}"));
    }
    let (read, updated) = memory_effects(workflow, &view.steps);
    if read {
        parts.push("memory read".into());
    }
    if updated {
        parts.push("memory updated".into());
    }
    redact_summary(&parts.join(" · "))
}

pub fn verify_webhook_secret(routine: &RoutineView, provided: Option<&str>) -> Result<()> {
    let Some(name) = routine.trigger.secret_env.as_deref() else {
        return Ok(());
    };
    let expected = std::env::var(name).unwrap_or_default();
    let provided = provided.unwrap_or("");
    if expected.is_empty() || provided.is_empty() {
        return Err(Error::Forbidden);
    }
    if expected.len() != provided.len()
        || !bool::from(subtle::ConstantTimeEq::ct_eq(
            expected.as_bytes(),
            provided.as_bytes(),
        ))
    {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn redact_summary(value: &str) -> String {
    if contains_secret_material(value) {
        "[redacted]".into()
    } else {
        value.chars().take(2_048).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_workspace_mismatch_refuses_schedule_and_advances_slot() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let graph: Workflow = serde_json::from_value(json!({
            "id":"routine-scope", "name":"Routine scope", "schema_version":32,
            "permission_mode":"full_access",
            "nodes":[{"id":"start", "kind":"trigger", "trigger":{"trigger_type":"manual"}},
                {"id":"last", "kind":"set", "fields":{"done":true}}],
            "edges":[{"from":"start", "from_port":"main", "to":"last", "to_port":"main"}]
        }))
        .unwrap();
        store
            .publish(crate::model::Publication {
                workflow: graph,
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        store
            .create_studio_workspace(
                serde_json::from_value(json!({"id":"other-space","name":"Other space"})).unwrap(),
                1,
            )
            .unwrap();
        let draft: RoutineDraft = serde_json::from_value(json!({
            "id":"scope-check","name":"Scope check","workflow_id":"routine-scope",
            "trigger":{"trigger_type":"schedule","schedule":"@every 1m"},
            "permission_mode":"full_access","enabled":true
        }))
        .unwrap();
        assert!(
            store
                .create_workspace_routine_in(draft.clone(), "other-space", 1)
                .is_err()
        );
        let routine = store.create_workspace_routine(draft, 1).unwrap();
        let due = routine.next_ms.unwrap();
        store
            .connection
            .execute(
                "UPDATE workspace_routines SET workspace_id='other-space' WHERE id='scope-check'",
                [],
            )
            .unwrap();
        assert!(matches!(
            store.run_workspace_routine("scope-check", "schedule", Payload::new(), due),
            Err(Error::Conflict(_))
        ));
        assert!(
            store
                .workspace_routine("scope-check")
                .unwrap()
                .next_ms
                .unwrap()
                > due
        );
        let history = store
            .list_workspace_routine_runs("scope-check", 10, due)
            .unwrap();
        assert_eq!(history[0].status, "blocked");
        assert!(history[0].run_id.is_none());
        assert!(store.claim("test-worker", due).unwrap().is_none());
        assert!(store.plan_workspace_routine("scope-check", due).is_err());
    }

    #[test]
    fn pinned_routine_refuses_different_workflow_mode_without_submitting() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let graph: Workflow = serde_json::from_value(json!({
            "id":"pinned-mode", "name":"Pinned mode", "schema_version":32,
            "permission_mode":"full_access",
            "nodes":[{"id":"start", "kind":"trigger", "trigger":{"trigger_type":"manual"}},
                {"id":"last", "kind":"set", "fields":{"done":true}}],
            "edges":[{"from":"start", "from_port":"main", "to":"last", "to_port":"main"}]
        }))
        .unwrap();
        let revision = store
            .publish(crate::model::Publication {
                workflow: graph,
                expected_revision: None,
                version_note: None,
            })
            .unwrap()
            .revision;
        for (id, mode) in [
            ("mismatch", PermissionMode::Manual),
            ("matching", PermissionMode::FullAccess),
            ("preview", PermissionMode::Plan),
        ] {
            store
                .create_workspace_routine(
                    RoutineDraft {
                        id: id.into(),
                        name: id.into(),
                        workflow_id: "pinned-mode".into(),
                        revision: Some(revision),
                        trigger: TriggerBinding::default(),
                        permission_mode: mode,
                        enabled: true,
                        input: Payload::new(),
                    },
                    10,
                )
                .unwrap();
        }
        assert!(matches!(
            store.run_workspace_routine("mismatch", "manual", Payload::new(), 11),
            Err(Error::Conflict(_))
        ));
        let history = store
            .list_workspace_routine_runs("mismatch", 10, 12)
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, "blocked");
        assert!(history[0].run_id.is_none());
        assert!(store.claim("test-worker", 12).unwrap().is_none());
        let plan = store
            .run_workspace_routine("preview", "manual", Payload::new(), 13)
            .unwrap();
        assert!(plan.history.dry_run && plan.run_id.is_none());
        let admitted = store
            .run_workspace_routine("matching", "manual", Payload::new(), 14)
            .unwrap();
        assert!(admitted.run_id.is_some());
        assert_eq!(
            store.revision("pinned-mode", None).unwrap().revision,
            revision
        );
    }

    #[test]
    fn latest_routine_does_not_republish_or_run_on_a_mode_conflict() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let graph: Workflow = serde_json::from_value(json!({
            "id":"latest-mode", "name":"Latest mode", "schema_version":32,
            "permission_mode":"manual",
            "nodes":[{"id":"start", "kind":"trigger", "trigger":{"trigger_type":"manual"}},
                {"id":"last", "kind":"set", "fields":{"done":true}}],
            "edges":[{"from":"start", "from_port":"main", "to":"last", "to_port":"main"}]
        }))
        .unwrap();
        let revision = store
            .publish(crate::model::Publication {
                workflow: graph.clone(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap()
            .revision;
        let draft: RoutineDraft = serde_json::from_value(json!({
            "id":"latest-conflict","name":"Latest conflict","workflow_id":"latest-mode",
            "trigger":{"trigger_type":"schedule","schedule":"@every 1m"},
            "permission_mode":"full_access","enabled":true
        }))
        .unwrap();
        let routine = store.create_workspace_routine(draft, 1).unwrap();
        let due = routine.next_ms.unwrap();
        assert!(matches!(
            store.run_workspace_routine("latest-conflict", "schedule", Payload::new(), due),
            Err(Error::Conflict(_))
        ));
        let history = store
            .list_workspace_routine_runs("latest-conflict", 10, due)
            .unwrap();
        assert_eq!(history[0].status, "blocked");
        assert!(history[0].run_id.is_none());
        assert!(
            store
                .workspace_routine("latest-conflict")
                .unwrap()
                .next_ms
                .unwrap()
                > due
        );
        let latest = store.revision("latest-mode", None).unwrap();
        assert_eq!(latest.revision, revision);
        assert_eq!(
            latest.workflow.permission_mode,
            Some(PermissionMode::Manual)
        );
        assert!(store.claim("test-worker", due).unwrap().is_none());
        let mut revised = graph;
        revised.permission_mode = Some(PermissionMode::FullAccess);
        let published = store
            .publish(crate::model::Publication {
                workflow: revised,
                expected_revision: Some(revision),
                version_note: None,
            })
            .unwrap();
        let outcome = store
            .run_workspace_routine("latest-conflict", "manual", Payload::new(), due + 1)
            .unwrap();
        assert!(outcome.run_id.is_some());
        assert_eq!(
            store.run(outcome.run_id.unwrap()).unwrap().revision,
            published.revision
        );
        assert_eq!(
            store.revision("latest-mode", None).unwrap().revision,
            published.revision
        );
    }

    #[test]
    fn summaries_classify_only_executed_memory_operations() {
        let graph: Workflow = serde_json::from_value(json!({
            "id":"routine", "name":"Routine", "schema_version":32,
            "nodes":[{"id":"read", "kind":"memory", "memory":{"operation":"read", "namespace":"notes", "key":"a"}},
                {"id":"write", "kind":"memory", "memory":{"operation":"write", "namespace":"notes", "key":"a", "value":"hello"}}],
            "edges":[]
        })).unwrap();
        let mut step: crate::model::StepView = serde_json::from_value(json!({
            "node_id":"read", "state":"succeeded", "attempt":1,
            "output":{"memory_written":true, "memory_value":"hello"}, "failure":null
        }))
        .unwrap();
        assert_eq!(memory_effects(&graph, &[step.clone()]), (true, false));
        step.node_id = "write".into();
        assert_eq!(memory_effects(&graph, &[step.clone()]), (false, true));
        step.restored = true;
        assert_eq!(memory_effects(&graph, &[step]), (false, false));
    }
}
