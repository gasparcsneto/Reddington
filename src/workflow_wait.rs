use crate::model::{Claim, Error, Payload, Result, RunView, Workflow, valid_id, validate_payload};
use crate::sqlite::{SqliteStore, decode, finish_step, finish_step_with_ports};
use crate::workflow_conditions::Port;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 23;
pub(crate) const MAX_DURATION_MS: i64 = 86_400_000;
pub(crate) const MAX_UTC_MS: i64 = 253_402_300_799_999;
const RESUME_BATCH: u32 = 32;
/// What a call is told when it comes at or after the wait's own time.
const WAIT_TIME_HAS_COME: &str =
    "this wait's time has come: it carries on by itself, and a call no longer ends it";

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

const SIGNAL_SCHEMA: &str = "
ALTER TABLE workflow_wait_timers RENAME TO workflow_wait_timed;
CREATE TABLE workflow_wait_timers (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    armed_ms INTEGER NOT NULL CHECK(armed_ms>=0),
    wake_ms INTEGER CHECK(wake_ms>armed_ms AND wake_ms<=253402300799999),
    state TEXT NOT NULL CHECK(state IN ('pending','resumed','cancelled')),
    PRIMARY KEY (run_id,node_id),
    FOREIGN KEY (run_id,node_id) REFERENCES steps(run_id,node_id)
);
INSERT INTO workflow_wait_timers(run_id,node_id,epoch,armed_ms,wake_ms,state)
 SELECT run_id,node_id,epoch,armed_ms,wake_ms,state FROM workflow_wait_timed;
DROP TABLE workflow_wait_timed;
CREATE INDEX workflow_wait_due ON workflow_wait_timers(wake_ms,run_id,node_id)
 WHERE state='pending' AND wake_ms IS NOT NULL;
";

pub(crate) fn migrate_signal_waits(tx: &Transaction<'_>) -> Result<()> {
    let wake_is_required: bool = tx.query_row(
        "SELECT \"notnull\" FROM pragma_table_info('workflow_wait_timers') WHERE name='wake_ms'",
        [],
        |row| row.get(0),
    )?;
    if wake_is_required {
        tx.execute_batch(SIGNAL_SCHEMA)?;
    }
    let mode_recorded: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workflow_wait_timers') WHERE name='signal')",
        [],
        |row| row.get(0),
    )?;
    if !mode_recorded {
        tx.execute_batch(
            "ALTER TABLE workflow_wait_timers ADD COLUMN signal INTEGER NOT NULL
                DEFAULT 0 CHECK(signal IN (0,1));
             UPDATE workflow_wait_timers SET signal=1 WHERE wake_ms IS NULL;",
        )?;
    }
    Ok(())
}

pub(crate) fn arm_if_wait(
    tx: &Transaction<'_>,
    claim: &Claim,
    output: &Payload,
    now: i64,
) -> Result<bool> {
    let document: Option<String> = tx
        .query_row(
            "SELECT v.document FROM runs r JOIN revisions v
             ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1 AND v.ir_version>=4",
            [claim.run_id],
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
    let until = match (step.wait_ms, step.wait_until_ms) {
        (Some(duration), _) => Some(
            now.checked_add(duration)
                .filter(|until| now >= 0 && *until <= MAX_UTC_MS)
                .ok_or_else(|| {
                    Error::Invalid("wait deadline is outside supported UTC range".into())
                })?,
        ),
        (_, Some(until)) => Some(until),
        _ if step.wait_for_signal => None,
        _ => return Ok(false),
    };
    if let Some(until) = until.filter(|until| *until <= now) {
        record_elapsed(tx, claim.run_id, &claim.node.id, until, now)?;
        finish_wait(
            tx,
            claim.run_id,
            &claim.node.id,
            output.clone(),
            workflow.item_mode,
            step.wait_for_signal,
            now,
        )?;
        return Ok(true);
    }
    tx.execute(
        "INSERT INTO workflow_wait_timers(run_id,node_id,epoch,armed_ms,wake_ms,state,signal)
         VALUES (?1,?2,?3,?4,?5,'pending',?6)",
        params![
            claim.run_id,
            claim.node.id,
            claim.epoch,
            now,
            until,
            step.wait_for_signal
        ],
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

/// Rebuild the same inputs from the pinned revision and its produced parent
/// ports. A sleeping step has no active lease or additional payload copy.
fn item_wait_input(tx: &Transaction<'_>, run: i64, node: &str) -> Result<Option<Payload>> {
    let source: Option<(String, String)> = tx
        .query_row(
            "SELECT v.document,r.input FROM runs r JOIN revisions v
                ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1 AND json_extract(v.document, '$.item_mode')=1",
            [run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((document, run_input)) = source else {
        return Ok(None);
    };
    let workflow: Workflow = decode(&document)?;
    let node = workflow
        .node(node)
        .ok_or_else(|| Error::Storage("wait node absent from pinned workflow".into()))?;
    let mut items = crate::workflow_items::claim_input(tx, run, node, &run_input)?;
    crate::workflow_items::ensure_output(node, None, &mut items)?;
    validate_payload(&items)?;
    Ok(Some(items))
}

pub(crate) fn resume_due(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let due = {
        let mut statement = tx.prepare(
            "SELECT t.run_id,t.node_id,t.wake_ms,parent.output,t.signal FROM workflow_wait_timers t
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
                row.get::<_, bool>(4)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    // The caller owns SQLite's write reservation throughout this bounded batch.
    for (run, node, wake_ms, input, signal) in due {
        let items = item_wait_input(tx, run, &node)?;
        tx.execute(
            "UPDATE workflow_wait_timers SET state='resumed' WHERE run_id=?1 AND node_id=?2",
            params![run, node],
        )?;
        record_elapsed(tx, run, &node, wake_ms, now)?;
        let item_mode = items.is_some();
        let output = match items {
            Some(output) => output,
            None => decode(&input)?,
        };
        finish_wait(tx, run, &node, output, item_mode, signal, now)?;
    }
    Ok(())
}

fn record_elapsed(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    wake_ms: i64,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO events(run_id,node_id,kind,time_ms,wake_ms)
         VALUES (?1,?2,'step.wait_elapsed',?3,?4)",
        params![run, node, now, wake_ms],
    )?;
    Ok(())
}

fn finish_wait(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    mut output: Payload,
    item_mode: bool,
    expired_signal: bool,
    now: i64,
) -> Result<()> {
    if expired_signal {
        let marker = json!({"by":"deadline","at_ms":now,"body":null});
        if item_mode {
            let marked = crate::workflow_items::transform(&output, |value| {
                let mut item = value.clone();
                item.insert("resumed".into(), marker.clone());
                Ok(item)
            });
            let Ok(marked) = marked else {
                return crate::sqlite::terminal_failure(tx, run, node, "invalid_output", now);
            };
            output = marked;
        } else {
            output.insert("resumed".into(), marker);
        }
    }
    if validate_payload(&output).is_err() {
        return crate::sqlite::terminal_failure(tx, run, node, "invalid_output", now);
    }
    if item_mode {
        finish_step_with_ports(tx, run, node, &output, Some(&[Port::Main]), now)
    } else {
        finish_step(tx, run, node, &output, now)
    }
}

pub(crate) fn cancel_pending(tx: &Transaction<'_>, run: i64) -> Result<()> {
    tx.execute(
        "UPDATE workflow_wait_timers SET state='cancelled' WHERE run_id=?1 AND state='pending'",
        [run],
    )?;
    Ok(())
}

impl SqliteStore {
    /// Ends a wait before its time, at a caller's word. The step hands on
    /// what it was given, as it does when its time comes, and beside it
    /// `resumed`: that a call ended the wait, when, and the call's body.
    ///
    /// Only a wait that is waiting can be ended: the same conditions under
    /// which its time ending would let it go on. Anything else is a
    /// conflict and changes nothing, so a second call for the same wait
    /// does not run what follows twice.
    ///
    /// The wait's own time comes first. A call is taken while `now` is
    /// before the wait's time and refused from that instant on, which is
    /// exactly where `resume_due` begins to take the wait (`wake_ms <= now`):
    /// at no instant can both end it. A wait whose time has come while no
    /// worker was there to end it stays as it is until one comes, and then
    /// ends by its time, without `resumed`.
    pub fn resume_wait(
        &mut self,
        run: i64,
        node: &str,
        body: Option<Value>,
        now: i64,
    ) -> Result<RunView> {
        self.resume_wait_in_workspace(run, node, body, None, now)
    }

    pub fn resume_wait_in_workspace(
        &mut self,
        run: i64,
        node: &str,
        body: Option<Value>,
        workspace: Option<&str>,
        now: i64,
    ) -> Result<RunView> {
        if !valid_id(node) {
            return Err(Error::Invalid("invalid node id".into()));
        }
        let tx = self.write()?;
        if let Some(workspace) = workspace {
            crate::run_history_ops::require_run_diagnostics_scope(&tx, run, workspace)?;
        } else if !tx
            .prepare_cached("SELECT 1 FROM runs WHERE id=?1")?
            .exists([run])?
        {
            return Err(Error::NotFound);
        }
        resume_wait_in_transaction(&tx, run, node, body, now)?;
        tx.commit()?;
        self.run_in_workspace(run, workspace)
    }
}

pub(crate) fn resume_wait_in_transaction(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    body: Option<Value>,
    now: i64,
) -> Result<()> {
    let waiting: Option<(Option<i64>, String)> = tx
        .query_row(
            "SELECT t.wake_ms,parent.output FROM workflow_wait_timers t
             JOIN runs r ON r.id=t.run_id AND r.state='running'
             JOIN steps s ON s.run_id=t.run_id AND s.node_id=t.node_id
                         AND s.state='sleeping' AND s.epoch=t.epoch
             JOIN steps parent ON parent.run_id=s.run_id AND parent.node_id=s.parent_id
                              AND parent.state='succeeded'
             WHERE t.run_id=?1 AND t.node_id=?2 AND t.state='pending'",
            params![run, node],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((wake_ms, input)) = waiting else {
        return Err(Error::Conflict(
            "this step is not waiting, or its run is not running".into(),
        ));
    };
    // The wait's own time wins. From that instant on the wait ends by
    // itself, also when no worker has come round to it yet: a call that
    // arrives late changes nothing and hands nothing on.
    if wake_ms.is_some_and(|wake_ms| now >= wake_ms) {
        return Err(Error::Conflict(WAIT_TIME_HAS_COME.into()));
    }
    let items = item_wait_input(tx, run, node)?;
    let item_mode = items.is_some();
    let resumed = json!({
        "by": "call",
        "at_ms": now,
        "body": crate::workflow_resilience::redact_output(body.unwrap_or(Value::Null)),
    });
    let output = if let Some(items) = items {
        crate::workflow_items::transform(&items, |value| {
            let mut item = value.clone();
            item.insert("resumed".into(), resumed.clone());
            Ok(item)
        })?
    } else {
        let mut output: Payload = decode(&input)?;
        output.insert("resumed".into(), resumed);
        output
    };
    tx.execute(
        "UPDATE workflow_wait_timers SET state='resumed' WHERE run_id=?1 AND node_id=?2",
        params![run, node],
    )?;
    tx.execute(
        "INSERT INTO events(run_id,node_id,kind,time_ms,wake_ms)
         VALUES (?1,?2,'step.wait_resumed',?3,?4)",
        params![run, node, now, wake_ms],
    )?;
    if item_mode {
        finish_step_with_ports(tx, run, node, &output, Some(&[Port::Main]), now)?;
    } else {
        finish_step(tx, run, node, &output, now)?;
    }
    Ok(())
}
