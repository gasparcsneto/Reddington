use crate::model::{Claim, Error, Payload, Result, Workflow};
use crate::sqlite::{decode, finish_step};
use rusqlite::{OptionalExtension, Transaction, params};

pub(crate) const SCHEMA_VERSION: i64 = 23;
pub(crate) const MAX_DURATION_MS: i64 = 86_400_000;
const MAX_UTC_MS: i64 = 253_402_300_799_999;
const RESUME_BATCH: u32 = 32;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_wait_timers (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    armed_ms INTEGER NOT NULL CHECK(armed_ms>=0),
    wake_ms INTEGER NOT NULL CHECK(wake_ms>armed_ms AND wake_ms<=253402300799999),
    state TEXT NOT NULL CHECK(state IN ('pending','resumed','cancelled')),
    PRIMARY KEY (run_id,node_id),
    FOREIGN KEY (run_id,node_id) REFERENCES steps(run_id,node_id)
);
CREATE INDEX workflow_wait_due ON workflow_wait_timers(wake_ms,run_id,node_id) WHERE state='pending';
ALTER TABLE events ADD COLUMN wake_ms INTEGER;
PRAGMA user_version=23;
";

pub(crate) fn arm_if_wait(tx: &Transaction<'_>, claim: &Claim, now: i64) -> Result<bool> {
    let document: Option<String> = tx
        .query_row(
            "SELECT v.document FROM runs r JOIN revisions v
             ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1 AND v.ir_version BETWEEN 4 AND ?2",
            params![claim.run_id, crate::model::LATEST_WORKFLOW_IR],
            |row| row.get(0),
        )
        .optional()?;
    let Some(document) = document else {
        return Ok(false);
    };
    let workflow: Workflow = decode(&document)?;
    let step = workflow
        .node(&claim.node.id)
        .ok_or_else(|| Error::Storage("node absent from pinned workflow".into()))?;
    let Some(duration) = step.wait_ms else {
        return Ok(false);
    };
    let until = now
        .checked_add(duration)
        .filter(|until| now >= 0 && *until <= MAX_UTC_MS)
        .ok_or_else(|| Error::Invalid("wait deadline is outside supported UTC range".into()))?;
    tx.execute(
        "INSERT INTO workflow_wait_timers(run_id,node_id,epoch,armed_ms,wake_ms,state)
         VALUES (?1,?2,?3,?4,?5,'pending')",
        params![claim.run_id, claim.node.id, claim.epoch, now, until],
    )?;
    tx.execute(
        "UPDATE steps SET state='sleeping',worker=NULL,deadline_ms=NULL,failure=NULL
         WHERE run_id=?1 AND node_id=?2",
        params![claim.run_id, claim.node.id],
    )?;
    tx.execute(
        "INSERT INTO events(run_id,node_id,kind,time_ms,worker,wake_ms)
         VALUES (?1,?2,'step.wait_armed',?3,?4,?5)",
        params![claim.run_id, claim.node.id, now, claim.worker, until],
    )?;
    Ok(true)
}

pub(crate) fn resume_due(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let due = {
        let mut statement = tx.prepare(
            "SELECT t.run_id,t.node_id,t.wake_ms,parent.output FROM workflow_wait_timers t
             JOIN runs r ON r.id=t.run_id AND r.state='running'
             JOIN steps s ON s.run_id=t.run_id AND s.node_id=t.node_id
                         AND s.state='sleeping' AND s.epoch=t.epoch
             JOIN steps parent ON parent.run_id=s.run_id AND parent.node_id=s.parent_id
                              AND parent.state='succeeded'
             WHERE t.state='pending' AND t.wake_ms<=?1
             ORDER BY t.wake_ms,t.run_id,t.node_id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![now, RESUME_BATCH], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    // The caller owns SQLite's write reservation throughout this bounded batch.
    for (run, node, wake_ms, input) in due {
        let input: Payload = decode(&input)?;
        tx.execute(
            "UPDATE workflow_wait_timers SET state='resumed' WHERE run_id=?1 AND node_id=?2",
            params![run, node],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,wake_ms)
             VALUES (?1,?2,'step.wait_elapsed',?3,?4)",
            params![run, node, now, wake_ms],
        )?;
        finish_step(tx, run, &node, &input, now)?;
    }
    Ok(())
}

pub(crate) fn cancel_pending(tx: &Transaction<'_>, run: i64) -> Result<()> {
    tx.execute(
        "UPDATE workflow_wait_timers SET state='cancelled' WHERE run_id=?1 AND state='pending'",
        [run],
    )?;
    Ok(())
}
