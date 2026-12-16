//! A bounded transactional outbox for terminal failures of manual pure workflows.

use crate::model::{
    Error, LATEST_WORKFLOW_IR, MAX_JSON_REVISION, MAX_OPEN_RUNS, NodeKind, Payload, Result,
    Revision, StartRun, valid_id,
};
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, decode, encode, enqueue_run, event, open_run_count, revision};
use crate::workflow_portability::PublicationRef;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(crate) const SCHEMA_VERSION: i64 = 32;
const MAX_RESERVATIONS: u32 = 128;
const DISPATCH_BATCH: u32 = 32;
const DELIVERY_TTL_MS: i64 = 86_400_000;
const MAX_BACKOFF_MS: i64 = 60_000;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_failure_bindings (
    source_workflow TEXT NOT NULL,
    source_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 9007199254740991),
    target_workflow TEXT NOT NULL,
    target_revision INTEGER NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    PRIMARY KEY(source_workflow,source_revision),
    CHECK(source_workflow<>target_workflow),
    FOREIGN KEY(source_workflow,source_revision) REFERENCES revisions(workflow_id,revision),
    FOREIGN KEY(target_workflow,target_revision) REFERENCES revisions(workflow_id,revision)
);
CREATE TABLE workflow_failure_binding_events (
    sequence INTEGER PRIMARY KEY,
    source_workflow TEXT NOT NULL,
    source_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    target_workflow TEXT NOT NULL,
    target_revision INTEGER NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    actor TEXT NOT NULL,
    time_ms INTEGER NOT NULL,
    UNIQUE(source_workflow,source_revision,generation)
);
CREATE TABLE workflow_failure_deliveries (
    source_run INTEGER PRIMARY KEY REFERENCES runs(id),
    generation INTEGER NOT NULL,
    target_workflow TEXT NOT NULL,
    target_revision INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('armed','pending','admitted','released','disarmed','expired')),
    due_ms INTEGER,
    expires_ms INTEGER,
    deferrals INTEGER NOT NULL DEFAULT 0,
    envelope TEXT CHECK(envelope IS NULL OR (json_valid(envelope) AND json_type(envelope)='object')),
    handler_run INTEGER UNIQUE REFERENCES runs(id),
    CHECK((state='admitted')=(handler_run IS NOT NULL)),
    CHECK(state<>'pending' OR (due_ms IS NOT NULL AND expires_ms IS NOT NULL AND envelope IS NOT NULL)),
    FOREIGN KEY(target_workflow,target_revision) REFERENCES revisions(workflow_id,revision)
);
CREATE INDEX workflow_failure_due ON workflow_failure_deliveries(due_ms,source_run) WHERE state='pending';
CREATE INDEX workflow_failure_reserved ON workflow_failure_deliveries(source_run) WHERE state IN ('armed','pending');
PRAGMA user_version=32;
";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub source: PublicationRef,
    pub target: PublicationRef,
    pub generation: i64,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingEvent {
    pub sequence: i64,
    pub generation: i64,
    pub target: PublicationRef,
    pub enabled: bool,
    pub actor: String,
    pub time_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingEvents {
    pub items: Vec<BindingEvent>,
    pub next_after: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub target: PublicationRef,
    pub generation: i64,
    pub state: String,
    pub handler_run: Option<i64>,
    pub due_ms: Option<i64>,
}

fn pin(connection: &Connection, reference: &PublicationRef) -> Result<Revision> {
    if !valid_id(&reference.id) || !(1..=MAX_JSON_REVISION).contains(&reference.revision) {
        return Err(Error::Invalid(
            "a valid explicit workflow revision is required".into(),
        ));
    }
    let selected = revision(connection, &reference.id, Some(reference.revision))?;
    if !matches!(selected.workflow.schema_version, 1 | 3..=LATEST_WORKFLOW_IR)
        || selected
            .workflow
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::Call | NodeKind::McpPure))
    {
        return Err(Error::Invalid(
            "failure handling requires a pure publication without subworkflows".into(),
        ));
    }
    Ok(selected)
}

fn binding(connection: &Connection, source: &PublicationRef) -> Result<Option<Binding>> {
    Ok(connection.query_row(
        "SELECT generation,target_workflow,target_revision,enabled FROM workflow_failure_bindings
         WHERE source_workflow=?1 AND source_revision=?2",
        params![source.id,source.revision],
        |row| Ok(Binding {
            source: source.clone(), generation: row.get(0)?,
            target: PublicationRef { id: row.get(1)?, revision: row.get(2)? }, enabled: row.get(3)?,
        }),
    ).optional()?)
}

impl SqliteStore {
    pub fn failure_handler_binding(
        &self,
        access: SkillAccess<'_>,
        source: &PublicationRef,
    ) -> Result<Option<Binding>> {
        access.operator()?;
        pin(&self.connection, source)?;
        binding(&self.connection, source)
    }

    pub fn failure_handler_binding_events(
        &self,
        access: SkillAccess<'_>,
        source: &PublicationRef,
        after: i64,
        limit: u32,
    ) -> Result<BindingEvents> {
        access.operator()?;
        pin(&self.connection, source)?;
        if after < 0 || !(1..=50).contains(&limit) {
            return Err(Error::Invalid(
                "invalid failure handler event pagination".into(),
            ));
        }
        let mut statement = self.connection.prepare(
            "SELECT sequence,generation,target_workflow,target_revision,enabled,actor,time_ms
             FROM workflow_failure_binding_events WHERE source_workflow=?1 AND source_revision=?2
             AND sequence>?3 ORDER BY sequence LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![source.id, source.revision, after, limit + 1],
            |row| {
                Ok(BindingEvent {
                    sequence: row.get(0)?,
                    generation: row.get(1)?,
                    target: PublicationRef {
                        id: row.get(2)?,
                        revision: row.get(3)?,
                    },
                    enabled: row.get(4)?,
                    actor: row.get(5)?,
                    time_ms: row.get(6)?,
                })
            },
        )?;
        let mut items = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        let next_after = if more {
            items.last().map(|item| item.sequence)
        } else {
            None
        };
        Ok(BindingEvents { items, next_after })
    }

    pub fn configure_failure_handler(
        &mut self,
        access: SkillAccess<'_>,
        source: PublicationRef,
        target: PublicationRef,
        expected_generation: i64,
        enabled: bool,
        now: i64,
    ) -> Result<Binding> {
        self.configure_failure_handler_with_clock(
            access,
            source,
            target,
            expected_generation,
            enabled,
            || Ok(now),
        )
    }

    pub fn configure_failure_handler_with_clock(
        &mut self,
        access: SkillAccess<'_>,
        source: PublicationRef,
        target: PublicationRef,
        expected_generation: i64,
        enabled: bool,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<Binding> {
        let actor = access.operator()?;
        if !(0..=MAX_JSON_REVISION).contains(&expected_generation) {
            return Err(Error::Invalid(
                "invalid expected failure handler generation".into(),
            ));
        }
        if source.id == target.id {
            return Err(Error::Invalid(
                "failure handler and source workflows must be distinct".into(),
            ));
        }
        let tx = self.write()?;
        let now = crate::profile_routines::validate_ms(clock()?)?;
        pin(&tx, &source)?;
        pin(&tx, &target)?;
        let prior = binding(&tx, &source)?.map_or(0, |item| item.generation);
        if prior != expected_generation || prior >= MAX_JSON_REVISION {
            return Err(Error::Conflict(
                "failure-handler binding generation changed".into(),
            ));
        }
        let generation = prior + 1;
        tx.execute(
            "INSERT INTO workflow_failure_bindings VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(source_workflow,source_revision) DO UPDATE SET generation=excluded.generation,
                target_workflow=excluded.target_workflow,target_revision=excluded.target_revision,enabled=excluded.enabled",
            params![source.id,source.revision,generation,target.id,target.revision,enabled],
        )?;
        tx.execute(
            "INSERT INTO workflow_failure_binding_events(source_workflow,source_revision,generation,
                target_workflow,target_revision,enabled,actor,time_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![source.id,source.revision,generation,target.id,target.revision,enabled,actor,now],
        )?;
        let mut invalidated = {
            let mut statement = tx.prepare(
                "UPDATE workflow_failure_deliveries SET state='disarmed',due_ms=NULL
                 WHERE state IN ('armed','pending') AND generation=?3 AND source_run IN (
                    SELECT id FROM runs WHERE workflow_id=?1 AND revision=?2
                 ) RETURNING source_run",
            )?;
            let rows = statement.query_map(params![source.id, source.revision, prior], |row| {
                row.get::<_, i64>(0)
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        invalidated.sort_unstable();
        for source_run in invalidated {
            event(&tx, source_run, None, "handler.disarmed", now)?;
        }
        clock()?;
        tx.commit()?;
        Ok(Binding {
            source,
            target,
            generation,
            enabled,
        })
    }
}

pub(crate) fn reserve(tx: &Transaction<'_>, run: i64, selected: &Revision, now: i64) -> Result<()> {
    let source = PublicationRef {
        id: selected.workflow.id.clone(),
        revision: selected.revision,
    };
    let Some(grant) = binding(tx, &source)?.filter(|item| item.enabled) else {
        return Ok(());
    };
    let reserved: u32 = tx.query_row(
        "SELECT count(*) FROM workflow_failure_deliveries WHERE state IN ('armed','pending')",
        [],
        |row| row.get(0),
    )?;
    if reserved >= MAX_RESERVATIONS {
        return Err(Error::Capacity);
    }
    tx.execute(
        "INSERT INTO workflow_failure_deliveries(source_run,generation,target_workflow,target_revision,state)
         VALUES(?1,?2,?3,?4,'armed')",
        params![run,grant.generation,grant.target.id,grant.target.revision],
    )?;
    event(tx, run, None, "handler.armed", now)
}

pub(crate) fn release(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    if tx.execute("UPDATE workflow_failure_deliveries SET state='released' WHERE source_run=?1 AND state='armed'",
                  [run])? == 1 {
        event(tx, run, None, "handler.released", now)?;
    }
    Ok(())
}

fn safe_reason(reason: &str) -> &str {
    match reason {
        "invalid_output"
        | "expression_missing"
        | "expression_type"
        | "expression_range"
        | "expression_budget"
        | "payload_too_large"
        | "transient"
        | "lease_attempt_limit" => reason,
        _ => "execution_failed",
    }
}

pub(crate) fn failed(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    reason: &str,
    now: i64,
) -> Result<()> {
    let source = tx.query_row(
        "SELECT r.workflow_id,r.revision FROM runs r JOIN workflow_failure_deliveries d ON r.id=d.source_run
         WHERE r.id=?1 AND r.state='dead_letter' AND d.state='armed'",
        [run], |row| Ok((row.get::<_, String>(0)?,row.get::<_, i64>(1)?)),
    ).optional()?;
    let Some((workflow, revision)) = source else {
        return Ok(());
    };
    let envelope = json!({"version":1,"source_run":run,"workflow":workflow,"revision":revision,
                          "node":node,"reason":safe_reason(reason),"failed_ms":now});
    tx.execute(
        "UPDATE workflow_failure_deliveries SET state='pending',due_ms=?2,expires_ms=?3,envelope=?4
         WHERE source_run=?1 AND state='armed'",
        params![
            run,
            now,
            now.saturating_add(DELIVERY_TTL_MS),
            encode(&envelope)?
        ],
    )?;
    event(tx, run, None, "handler.pending", now)
}

struct Pending {
    source: i64,
    target: PublicationRef,
    expires_ms: i64,
    deferrals: u32,
    envelope: String,
    authorized: bool,
}

fn pending(row: &Row<'_>) -> rusqlite::Result<Pending> {
    Ok(Pending {
        source: row.get(0)?,
        target: PublicationRef {
            id: row.get(1)?,
            revision: row.get(2)?,
        },
        expires_ms: row.get(3)?,
        deferrals: row.get(4)?,
        envelope: row.get(5)?,
        authorized: row.get(6)?,
    })
}

pub(crate) fn dispatch_due(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let jobs = {
        let mut statement = tx.prepare(
            "SELECT d.source_run,d.target_workflow,d.target_revision,d.expires_ms,d.deferrals,d.envelope,
                 EXISTS(SELECT 1 FROM workflow_failure_bindings b WHERE b.source_workflow=r.workflow_id
                   AND b.source_revision=r.revision AND b.generation=d.generation AND b.enabled=1
                   AND b.target_workflow=d.target_workflow AND b.target_revision=d.target_revision)
             FROM workflow_failure_deliveries d JOIN runs r ON r.id=d.source_run
             WHERE d.state='pending' AND d.due_ms<=?1 ORDER BY d.due_ms,d.source_run LIMIT ?2",
        )?;
        let rows = statement.query_map(params![now, DISPATCH_BATCH], pending)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    if jobs.is_empty() {
        return Ok(());
    }
    let mut open = open_run_count(tx)?;
    for job in jobs {
        if !job.authorized || now >= job.expires_ms {
            let (state, kind) = if job.authorized {
                ("expired", "handler.expired")
            } else {
                ("disarmed", "handler.disarmed")
            };
            tx.execute(
                "UPDATE workflow_failure_deliveries SET state=?2,due_ms=NULL WHERE source_run=?1",
                params![job.source, state],
            )?;
            event(tx, job.source, None, kind, now)?;
        } else if open >= MAX_OPEN_RUNS {
            let delay = (1_000_i64 << job.deferrals.min(6)).min(MAX_BACKOFF_MS);
            let due = now.saturating_add(delay).min(job.expires_ms);
            tx.execute("UPDATE workflow_failure_deliveries SET due_ms=?2,deferrals=deferrals+1 WHERE source_run=?1",
                       params![job.source,due])?;
        } else {
            let selected = pin(tx, &job.target)?;
            let input: Payload = decode(&job.envelope)?;
            let request = StartRun {
                workflow_id: job.target.id,
                revision: Some(job.target.revision),
                idempotency_key: None,
                input,
            };
            let handler = enqueue_run(tx, &request, &selected, &job.envelope, now, None)?;
            tx.execute("UPDATE workflow_failure_deliveries SET state='admitted',handler_run=?2,due_ms=NULL WHERE source_run=?1",
                       params![job.source,handler])?;
            tx.execute("INSERT INTO events(run_id,kind,time_ms,related_run) VALUES(?1,'handler.admitted',?2,?3)",
                       params![job.source,now,handler])?;
            event(tx, handler, None, "handler.started_from_failure", now)?;
            open += 1;
        }
    }
    Ok(())
}

pub(crate) fn source_run(connection: &Connection, handler: i64) -> Result<Option<i64>> {
    Ok(connection
        .query_row(
            "SELECT source_run FROM workflow_failure_deliveries WHERE handler_run=?1",
            [handler],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn delivery(connection: &Connection, source: i64) -> Result<Option<Delivery>> {
    Ok(connection
        .query_row(
            "SELECT target_workflow,target_revision,generation,state,handler_run,due_ms
         FROM workflow_failure_deliveries WHERE source_run=?1",
            [source],
            |row| {
                Ok(Delivery {
                    target: PublicationRef {
                        id: row.get(0)?,
                        revision: row.get(1)?,
                    },
                    generation: row.get(2)?,
                    state: row.get(3)?,
                    handler_run: row.get(4)?,
                    due_ms: row.get(5)?,
                })
            },
        )
        .optional()?)
}
