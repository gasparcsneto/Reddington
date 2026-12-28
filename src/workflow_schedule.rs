//! Durable UTC admission for pure workflows on the local queue.
use crate::model::{Error, MAX_JSON_REVISION, MAX_OPEN_RUNS, Result, Revision, StartRun, valid_id};
use crate::profile_routines::{
    MAX_BATCH, MAX_MS, MissedOccurrencePolicy, RoutineDisposition, RoutineSchedule, due_window,
    validate_ms,
};
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, encode, enqueue_run, open_run_count, revision};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(crate) const SCHEMA_VERSION: i64 = 20;
pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_schedule_revocations (
    workflow_id TEXT NOT NULL,
    publication INTEGER NOT NULL,
    actor_ref TEXT NOT NULL,
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN 0 AND 253402300799999),
    PRIMARY KEY(workflow_id,publication),
    FOREIGN KEY(workflow_id,publication) REFERENCES revisions(workflow_id,revision)
);
CREATE TABLE workflow_schedules (
    id INTEGER PRIMARY KEY,
    schedule_key TEXT NOT NULL UNIQUE,
    workflow_id TEXT NOT NULL,
    publication INTEGER NOT NULL,
    anchor_ms INTEGER NOT NULL CHECK(anchor_ms BETWEEN 0 AND 253402300799999),
    interval_ms INTEGER CHECK(interval_ms BETWEEN 60000 AND 31536000000),
    grace_ms INTEGER NOT NULL CHECK(grace_ms BETWEEN 0 AND 60000),
    misfire TEXT NOT NULL CHECK(misfire IN ('skip','coalesce_latest')),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    next_ms INTEGER CHECK(next_ms IS NULL OR (enabled=1 AND next_ms BETWEEN 0 AND 253402300799999)),
    processed_through_ms INTEGER CHECK(processed_through_ms BETWEEN 0 AND 253402300799999),
    configured_ms INTEGER NOT NULL CHECK(configured_ms BETWEEN 0 AND 253402300799999),
    CHECK(next_ms>processed_through_ms),
    FOREIGN KEY(workflow_id,publication) REFERENCES revisions(workflow_id,revision)
);
CREATE INDEX due_workflow_schedules ON workflow_schedules(next_ms,schedule_key)
    WHERE enabled=1 AND next_ms IS NOT NULL;
CREATE TABLE workflow_schedule_config_events (
    schedule INTEGER NOT NULL REFERENCES workflow_schedules(id),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    command TEXT NOT NULL CHECK(command IN ('create','replace','enable','pause')),
    actor_ref TEXT NOT NULL,
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN 0 AND 253402300799999),
    PRIMARY KEY(schedule,revision)
);
CREATE TABLE workflow_schedule_admissions (
    schedule INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL CHECK(scheduled_ms BETWEEN 0 AND 253402300799999),
    run INTEGER NOT NULL UNIQUE REFERENCES runs(id),
    PRIMARY KEY(schedule,scheduled_ms),
    FOREIGN KEY(schedule,revision) REFERENCES workflow_schedule_config_events(schedule,revision)
);
CREATE TABLE workflow_schedule_decisions (
    schedule INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    first_ms INTEGER NOT NULL CHECK(first_ms BETWEEN 0 AND 253402300799999),
    through_ms INTEGER NOT NULL CHECK(through_ms BETWEEN first_ms AND 253402300799999),
    considered INTEGER NOT NULL CHECK(considered >= 1),
    skipped INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('scheduled','catch_up','skipped','revoked')),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN through_ms AND 253402300799999),
    CHECK(skipped=considered-(disposition IN ('scheduled','catch_up'))),
    PRIMARY KEY(schedule,first_ms),
    FOREIGN KEY(schedule,revision) REFERENCES workflow_schedule_config_events(schedule,revision)
);
PRAGMA user_version=20;
";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowScheduleDefinition {
    pub workflow_id: String,
    pub publication: i64,
    pub schedule: RoutineSchedule,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowSchedule {
    pub key: String,
    pub definition: WorkflowScheduleDefinition,
    pub revision: i64,
    pub enabled: bool,
    pub next_ms: Option<i64>,
    pub processed_through_ms: Option<i64>,
    pub configured_ms: i64,
    pub publication_revoked: bool,
}

#[derive(Debug)]
pub enum WorkflowScheduleCommand {
    Replace(WorkflowScheduleDefinition),
    Enable,
    Pause,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkflowScheduleOutcome {
    Scheduled,
    CatchUp,
    Skipped,
    Revoked,
    Capacity,
}

impl WorkflowScheduleOutcome {
    fn name(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::CatchUp => "catch_up",
            Self::Skipped => "skipped",
            Self::Revoked => "revoked",
            Self::Capacity => "capacity",
        }
    }

    fn admitted(self) -> bool {
        matches!(self, Self::Scheduled | Self::CatchUp)
    }

    fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get::<_, String>(index)?.as_str() {
            "scheduled" => Ok(Self::Scheduled),
            "catch_up" => Ok(Self::CatchUp),
            "skipped" => Ok(Self::Skipped),
            "revoked" => Ok(Self::Revoked),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowScheduleResult {
    pub key: String,
    pub outcome: WorkflowScheduleOutcome,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowScheduleDecision {
    pub revision: i64,
    pub first_ms: i64,
    pub through_ms: i64,
    pub considered: i64,
    pub skipped: i64,
    pub outcome: WorkflowScheduleOutcome,
    pub recorded_ms: i64,
    pub run_id: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowScheduleHistory {
    pub schedule: WorkflowSchedule,
    pub decisions: Vec<WorkflowScheduleDecision>,
    pub next_after: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct WorkflowSchedulePage {
    pub items: Vec<WorkflowSchedule>,
    pub next_after: Option<String>,
}

fn validated_publication(db: &Connection, workflow_id: &str, publication: i64) -> Result<Revision> {
    if !valid_id(workflow_id) || !(1..=MAX_JSON_REVISION).contains(&publication) {
        return Err(Error::Invalid(
            "invalid scheduled workflow publication".into(),
        ));
    }
    let pinned = revision(db, workflow_id, Some(publication))?;
    // The native IR v1 validator accepts only Manual and Set nodes.
    pinned.workflow.validate()?;
    Ok(pinned)
}

fn check_pin(db: &Connection, workflow_id: &str, publication: i64) -> Result<Revision> {
    let pinned = validated_publication(db, workflow_id, publication)?;
    let revoked: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_schedule_revocations WHERE workflow_id=?1 AND publication=?2)",
        params![workflow_id, publication],
        |row| row.get(0),
    )?;
    if revoked {
        return Err(Error::Conflict(
            "scheduled workflow publication revoked".into(),
        ));
    }
    Ok(pinned)
}

fn validate_key(key: &str) -> Result<()> {
    if !valid_id(key) {
        return Err(Error::Invalid("invalid workflow schedule key".into()));
    }
    Ok(())
}

const FIELDS: &str = "s.id,s.schedule_key,s.workflow_id,s.publication,s.anchor_ms,s.interval_ms,s.grace_ms,
     s.misfire,s.revision,s.enabled,s.next_ms,s.processed_through_ms,s.configured_ms,v.recorded_ms IS NOT NULL";
const JOIN: &str = "FROM workflow_schedules s LEFT JOIN workflow_schedule_revocations v
     ON s.workflow_id=v.workflow_id AND s.publication=v.publication";

fn read_schedule(row: &Row<'_>) -> rusqlite::Result<(i64, WorkflowSchedule)> {
    Ok((
        row.get(0)?,
        WorkflowSchedule {
            key: row.get(1)?,
            definition: WorkflowScheduleDefinition {
                workflow_id: row.get(2)?,
                publication: row.get(3)?,
                schedule: RoutineSchedule {
                    anchor_ms: row.get(4)?,
                    interval_ms: row.get(5)?,
                    grace_ms: row.get(6)?,
                    misfire: MissedOccurrencePolicy::read(row, 7)?,
                },
            },
            revision: row.get(8)?,
            enabled: row.get(9)?,
            next_ms: row.get(10)?,
            processed_through_ms: row.get(11)?,
            configured_ms: row.get(12)?,
            publication_revoked: row.get(13)?,
        },
    ))
}

fn find(db: &Connection, key: &str) -> Result<(i64, WorkflowSchedule)> {
    db.query_row(
        &format!("SELECT {FIELDS} {JOIN} WHERE s.schedule_key=?1"),
        [key],
        read_schedule,
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn config_event(
    db: &Connection,
    id: i64,
    revision: i64,
    command: &str,
    actor: &str,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_schedule_config_events(schedule,revision,command,actor_ref,recorded_ms)
         VALUES (?1,?2,?3,?4,?5)",
        params![id,revision,command,actor,now],
    )?;
    Ok(())
}

pub(crate) fn pause_backup(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "UPDATE workflow_schedules
         SET enabled=0,next_ms=NULL,configured_ms=MAX(configured_ms,?1)
         WHERE enabled=1",
        [now.clamp(0, MAX_MS)],
    )?;
    Ok(())
}

fn process_due(
    tx: &Transaction<'_>,
    id: i64,
    schedule: &WorkflowSchedule,
    now: i64,
    open: u32,
) -> Result<WorkflowScheduleOutcome> {
    let first = schedule
        .next_ms
        .ok_or_else(|| Error::Storage("due schedule has no cursor".into()))?;
    let cadence = schedule.definition.schedule;
    let window = due_window(
        first,
        cadence.interval_ms,
        cadence.grace_ms,
        cadence.misfire,
        now,
    );
    let outcome = if schedule.publication_revoked {
        WorkflowScheduleOutcome::Revoked
    } else if crate::workspace_vars::has_long_provider_key(&schedule.key) {
        // Historical registrations may embed a credential-shaped key in the
        // trigger payload. Do not admit that payload or starve the batch.
        WorkflowScheduleOutcome::Skipped
    } else {
        match window.disposition {
            RoutineDisposition::Scheduled => WorkflowScheduleOutcome::Scheduled,
            RoutineDisposition::CatchUp => WorkflowScheduleOutcome::CatchUp,
            RoutineDisposition::Skipped => WorkflowScheduleOutcome::Skipped,
        }
    };
    if outcome.admitted() {
        if open >= MAX_OPEN_RUNS {
            return Ok(WorkflowScheduleOutcome::Capacity);
        }
        let workflow = &schedule.definition.workflow_id;
        let publication = schedule.definition.publication;
        let pinned = validated_publication(tx, workflow, publication)?;
        let input = [(
            "trigger".to_owned(),
            json!({
                "kind": "schedule", "schedule_key": schedule.key, "scheduled_ms": window.last
            }),
        )]
        .into_iter()
        .collect();
        let request = StartRun {
            stop_after: None,
            workflow_id: workflow.clone(),
            input,
            idempotency_key: None,
            revision: Some(publication),
        };
        let encoded = encode(&request.input)?;
        let run = enqueue_run(tx, &request, &pinned, &encoded, now, None)?;
        tx.execute(
            "INSERT INTO workflow_schedule_admissions(schedule,revision,scheduled_ms,run) VALUES(?1,?2,?3,?4)",
            params![id,schedule.revision,window.last,run],
        )?;
    }
    let following = if schedule.publication_revoked {
        None
    } else {
        window.following
    };
    tx.execute(
        "UPDATE workflow_schedules SET next_ms=?2,processed_through_ms=?3 WHERE id=?1",
        params![id, following, window.last],
    )?;
    tx.execute(
        "INSERT INTO workflow_schedule_decisions
          (schedule,revision,first_ms,through_ms,considered,skipped,disposition,recorded_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            id,
            schedule.revision,
            first,
            window.last,
            window.considered,
            window.considered - i64::from(outcome.admitted()),
            outcome.name(),
            now
        ],
    )?;
    Ok(outcome)
}

impl SqliteStore {
    pub fn create_workflow_schedule(
        &mut self,
        access: SkillAccess<'_>,
        key: &str,
        definition: WorkflowScheduleDefinition,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<WorkflowSchedule> {
        let actor = access.operator()?;
        validate_key(key)?;
        if crate::workspace_vars::has_long_provider_key(key) {
            return Err(Error::Invalid(
                "workflow schedule key cannot contain credential-shaped provider keys".into(),
            ));
        }
        let cadence = definition.schedule;
        cadence.validate()?;
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        check_pin(&tx, &definition.workflow_id, definition.publication)?;
        let id = tx
            .query_row(
                "INSERT INTO workflow_schedules(schedule_key,workflow_id,publication,anchor_ms,
              interval_ms,grace_ms,misfire,revision,enabled,configured_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,1,0,?8)
             ON CONFLICT(schedule_key) DO NOTHING RETURNING id",
                params![
                    key,
                    definition.workflow_id,
                    definition.publication,
                    cadence.anchor_ms,
                    cadence.interval_ms,
                    cadence.grace_ms,
                    cadence.misfire.name(),
                    now
                ],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .ok_or_else(|| Error::Conflict("workflow schedule key already exists".into()))?;
        config_event(&tx, id, 1, "create", actor, now)?;
        clock()?;
        tx.commit()?;
        Ok(WorkflowSchedule {
            key: key.into(),
            definition,
            revision: 1,
            enabled: false,
            next_ms: None,
            processed_through_ms: None,
            configured_ms: now,
            publication_revoked: false,
        })
    }

    pub fn change_workflow_schedule(
        &mut self,
        access: SkillAccess<'_>,
        key: &str,
        expected_revision: i64,
        command: WorkflowScheduleCommand,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<WorkflowSchedule> {
        let actor = access.operator()?;
        validate_key(key)?;
        if !(1..=MAX_JSON_REVISION).contains(&expected_revision) {
            return Err(Error::Invalid("invalid workflow schedule revision".into()));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let (id, mut schedule) = find(&tx, key)?;
        if schedule.revision != expected_revision || expected_revision == MAX_JSON_REVISION {
            return Err(Error::Conflict(
                "workflow schedule revision unavailable".into(),
            ));
        }
        if schedule.enabled != matches!(command, WorkflowScheduleCommand::Pause) {
            return Err(Error::Conflict(
                "invalid workflow schedule transition".into(),
            ));
        }
        schedule.revision += 1;
        schedule.configured_ms = schedule.configured_ms.max(now);
        schedule.enabled = matches!(command, WorkflowScheduleCommand::Enable);
        let action = match command {
            WorkflowScheduleCommand::Replace(definition) => {
                definition.schedule.validate()?;
                schedule.definition = definition;
                "replace"
            }
            WorkflowScheduleCommand::Enable => "enable",
            WorkflowScheduleCommand::Pause => "pause",
        };
        if action != "pause" {
            check_pin(
                &tx,
                &schedule.definition.workflow_id,
                schedule.definition.publication,
            )?;
            schedule.publication_revoked = false;
        }
        let cadence = schedule.definition.schedule;
        let lower = schedule
            .processed_through_ms
            .map_or(schedule.configured_ms, |last| {
                schedule.configured_ms.max(last + 1)
            });
        schedule.next_ms = if schedule.enabled {
            cadence.first_at_or_after(lower)
        } else {
            None
        };
        let changed = tx.execute(
            "UPDATE workflow_schedules
               SET workflow_id=?1,publication=?2,anchor_ms=?3,interval_ms=?4,grace_ms=?5,
                   misfire=?6,revision=?7,enabled=?8,next_ms=?9,configured_ms=?10
             WHERE id=?11 AND revision=?12",
            params![
                schedule.definition.workflow_id,
                schedule.definition.publication,
                cadence.anchor_ms,
                cadence.interval_ms,
                cadence.grace_ms,
                cadence.misfire.name(),
                schedule.revision,
                schedule.enabled,
                schedule.next_ms,
                schedule.configured_ms,
                id,
                expected_revision
            ],
        )?;
        if changed != 1 {
            return Err(Error::Conflict("workflow schedule revision changed".into()));
        }
        config_event(
            &tx,
            id,
            schedule.revision,
            action,
            actor,
            schedule.configured_ms,
        )?;
        clock()?;
        tx.commit()?;
        Ok(schedule)
    }

    /// Revocation is specific to scheduled admissions; the manual path stays eligible.
    pub fn revoke_workflow_schedule_publication(
        &mut self,
        access: SkillAccess<'_>,
        workflow_id: &str,
        publication: i64,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<()> {
        let actor = access.operator()?;
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        check_pin(&tx, workflow_id, publication)?;
        tx.execute(
            "INSERT INTO workflow_schedule_revocations(workflow_id,publication,actor_ref,recorded_ms)
             VALUES (?1,?2,?3,?4)",
            params![workflow_id,publication,actor,now],
        )?;
        clock()?;
        tx.commit()?;
        Ok(())
    }

    /// Read-only check before acquiring the writer lock on an idle pass.
    pub fn has_due_workflow_schedules(&self, now: i64) -> Result<bool> {
        let now = validate_ms(now)?;
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow_schedules
             WHERE enabled=1 AND next_ms IS NOT NULL AND next_ms<=?1)",
            [now],
            |row| row.get(0),
        )?)
    }

    pub fn plan_workflow_schedules(
        &mut self,
        scheduler_enabled: bool,
        limit: u32,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<Vec<WorkflowScheduleResult>> {
        if !scheduler_enabled {
            return Err(Error::Forbidden);
        }
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(Error::Invalid(
                "invalid workflow schedule batch limit".into(),
            ));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let due = tx
            .prepare(&format!(
            "SELECT {FIELDS} {JOIN} WHERE s.enabled=1 AND s.next_ms IS NOT NULL AND s.next_ms<=?1
             ORDER BY s.next_ms,s.schedule_key LIMIT ?2",
        ))?
            .query_map(params![now, limit], read_schedule)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut open = open_run_count(&tx)?;
        let mut outcomes = Vec::with_capacity(due.len());
        for (id, schedule) in due {
            let outcome = process_due(&tx, id, &schedule, now, open)?;
            open += u32::from(outcome.admitted());
            outcomes.push(WorkflowScheduleResult {
                key: if crate::workspace_vars::has_long_provider_key(&schedule.key) {
                    "[redacted]".into()
                } else {
                    schedule.key
                },
                outcome,
            });
        }
        tx.commit()?;
        Ok(outcomes)
    }

    pub fn workflow_schedules(
        &self,
        access: SkillAccess<'_>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<WorkflowSchedulePage> {
        access.operator()?;
        if let Some(cursor) = after {
            validate_key(cursor)?;
        }
        let size = page_size(limit)?;
        let mut items = self
            .connection
            .prepare(&format!(
                "SELECT {FIELDS} {JOIN} WHERE s.schedule_key>?1 ORDER BY s.schedule_key LIMIT ?2"
            ))?
            .query_map(params![after.unwrap_or_default(), size], |row| {
                read_schedule(row).map(|(_, schedule)| schedule)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut next_after = None;
        if items.len() > limit as usize {
            items.pop();
            next_after = items.last().map(|item| item.key.clone());
        }
        Ok(WorkflowSchedulePage { items, next_after })
    }

    pub fn workflow_schedule_history(
        &self,
        access: SkillAccess<'_>,
        key: &str,
        after: Option<i64>,
        limit: u32,
    ) -> Result<WorkflowScheduleHistory> {
        access.operator()?;
        validate_key(key)?;
        let after = after.map(validate_ms).transpose()?.unwrap_or(-1);
        let size = page_size(limit)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let (id, schedule) = find(&snapshot, key)?;
        let mut decisions = snapshot.prepare(
            "SELECT d.revision,d.first_ms,d.through_ms,d.considered,d.skipped,d.disposition,d.recorded_ms,a.run
             FROM workflow_schedule_decisions d LEFT JOIN workflow_schedule_admissions a
               ON d.schedule=a.schedule AND d.through_ms=a.scheduled_ms
             WHERE d.schedule=?1 AND d.first_ms>?2 ORDER BY d.first_ms LIMIT ?3",
        )?
        .query_map(params![id,after,size], |row| {
            Ok(WorkflowScheduleDecision {
                revision: row.get(0)?, first_ms: row.get(1)?, through_ms: row.get(2)?,
                considered: row.get(3)?, skipped: row.get(4)?, outcome: WorkflowScheduleOutcome::read(row,5)?,
                recorded_ms: row.get(6)?, run_id: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
        snapshot.commit()?;
        let mut next_after = None;
        if decisions.len() > limit as usize {
            decisions.pop();
            next_after = decisions.last().map(|item| item.first_ms);
        }
        Ok(WorkflowScheduleHistory {
            schedule,
            decisions,
            next_after,
        })
    }
}

fn page_size(limit: u32) -> Result<i64> {
    if !(1..=MAX_BATCH).contains(&limit) {
        return Err(Error::Invalid(
            "invalid workflow schedule page limit".into(),
        ));
    }
    Ok(i64::from(limit) + 1)
}
