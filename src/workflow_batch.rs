use crate::model::{
    Claim, Error, Node, NodeKind, Payload, Result, Workflow, payload_at_path, validate_payload,
};
use crate::ports::Failure;
use crate::sqlite::{decode, encode, finish_step_with_ports, terminal_failure};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 25;
pub(crate) const MAX_BATCH_SIZE: usize = 64;
const MAX_ITEMS: usize = 256;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_batches (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    total INTEGER NOT NULL CHECK(total BETWEEN 0 AND 256),
    cursor INTEGER NOT NULL CHECK(cursor BETWEEN 0 AND total),
    state TEXT NOT NULL CHECK(state IN ('working','succeeded','cancelled','dead_letter')),
    CHECK(state<>'succeeded' OR cursor=total),
    PRIMARY KEY(run_id,node_id),
    FOREIGN KEY(run_id,node_id) REFERENCES steps(run_id,node_id)
);
CREATE TABLE workflow_batch_slices (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    first INTEGER NOT NULL CHECK(first>=0),
    next INTEGER NOT NULL CHECK(next>first AND next-first<=64 AND next<=256),
    items TEXT NOT NULL,
    PRIMARY KEY(run_id,node_id,first),
    FOREIGN KEY(run_id,node_id) REFERENCES workflow_batches(run_id,node_id)
);
ALTER TABLE events ADD COLUMN batch_first INTEGER;
ALTER TABLE events ADD COLUMN batch_next INTEGER;
CREATE TRIGGER workflow_batches_close AFTER UPDATE OF state ON runs
WHEN NEW.state IN ('cancelled','dead_letter') AND OLD.state IN ('queued','running','waiting_human')
BEGIN
    UPDATE workflow_batches SET state=NEW.state WHERE run_id=NEW.id AND state='working';
END;
PRAGMA user_version=25;
";

pub(crate) fn advance_if_batch(tx: &Transaction<'_>, claim: &Claim, now: i64) -> Result<bool> {
    let document: Option<String> = tx
        .query_row(
            "SELECT v.document FROM runs r JOIN revisions v
         ON v.workflow_id=r.workflow_id AND v.revision=r.revision
         WHERE r.id=?1 AND v.ir_version>=6",
            [claim.run_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(document) = document else {
        return Ok(false);
    };
    let workflow: Workflow = decode(&document)?;
    let node = workflow.node(&claim.node.id).ok_or_else(|| {
        Error::Storage("batch candidate absent from the pinned publication".into())
    })?;
    if node.kind != NodeKind::Batch {
        return Ok(false);
    }
    let (Some(path), Some(size)) = (node.item_path.as_deref(), node.batch_size) else {
        return Err(Error::Storage(
            "batch configuration absent from the pinned publication".into(),
        ));
    };
    let (run, node_id) = (claim.run_id, node.id.as_str());
    let source: Payload = if workflow.item_mode {
        crate::workflow_items::claim_input(tx, run, node, "")?
    } else {
        let source: String = tx.query_row(
            "SELECT parent.output FROM steps step JOIN steps parent
             ON parent.run_id=step.run_id AND parent.node_id=step.parent_id
             WHERE step.run_id=?1 AND step.node_id=?2 AND parent.state='succeeded'",
            params![run, node_id],
            |row| row.get(0),
        )?;
        decode(&source)?
    };
    let Some(items) = payload_at_path(&source, path)
        .and_then(Value::as_array)
        .filter(|items| items.len() <= MAX_ITEMS)
    else {
        terminal_failure(tx, run, node_id, Failure::InvalidOutput.code(), now)?;
        return Ok(true);
    };
    advance(tx, run, node, items, size, now, workflow.item_mode)?;
    Ok(true)
}

fn advance(
    tx: &Transaction<'_>,
    run: i64,
    node: &Node,
    items: &[Value],
    size: usize,
    now: i64,
    item_mode: bool,
) -> Result<()> {
    let id = node.id.as_str();
    tx.execute(
        "INSERT INTO workflow_batches(run_id,node_id,total,cursor,state) VALUES(?1,?2,?3,0,'working')
         ON CONFLICT(run_id,node_id) DO NOTHING",
        params![run, id, items.len()],
    )?;
    let (cursor, total): (usize, usize) = tx.query_row(
        "SELECT cursor,total FROM workflow_batches WHERE run_id=?1 AND node_id=?2 AND state='working'",
        params![run,id],
        |row| Ok((row.get(0)?,row.get(1)?)),
    )?;
    if total != items.len() {
        return Err(Error::Storage(
            "batch source differs from its progress checkpoint".into(),
        ));
    }
    let next = (cursor + size).min(total);
    if next > cursor {
        let batch = &items[cursor..next];
        tx.execute(
            "INSERT INTO workflow_batch_slices(run_id,node_id,first,next,items) VALUES(?1,?2,?3,?4,?5)",
            params![run,id,cursor,next,encode(&batch)?],
        )?;
        let changed = tx.execute(
            "UPDATE workflow_batches SET cursor=?4 WHERE run_id=?1 AND node_id=?2 AND cursor=?3 AND state='working'",
            params![run,id,cursor,next],
        )?;
        if changed != 1 {
            return Err(Error::Storage(
                "batch cursor changed during fenced advance".into(),
            ));
        }
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,batch_first,batch_next)
             VALUES(?1,?2,'step.batch_checkpoint',?3,?4,?5)",
            params![run, id, now, cursor, next],
        )?;
    }
    if next < total {
        tx.execute(
            "UPDATE steps SET state='ready',ready_ms=?3,attempt=0,failure=NULL,worker=NULL,deadline_ms=NULL
             WHERE run_id=?1 AND node_id=?2",
            params![run,id,now],
        )?;
        return Ok(());
    }
    let mut statement = tx.prepare(
        "SELECT items FROM workflow_batch_slices WHERE run_id=?1 AND node_id=?2 ORDER BY first",
    )?;
    let mut rows = statement.query(params![run, id])?;
    let mut batches = Vec::<Vec<Value>>::new();
    while let Some(row) = rows.next()? {
        let encoded: String = row.get(0)?;
        batches.push(decode(&encoded)?);
    }
    let output = if item_mode {
        let mut output = Payload::from_iter([(
            "items".into(),
            Value::Array(batches.into_iter().flatten().collect()),
        )]);
        crate::workflow_items::ensure_output(node, None, &mut output)?;
        output
    } else {
        Payload::from_iter([
            ("batches".into(), json!(batches)),
            ("item_count".into(), json!(total)),
        ])
    };
    if validate_payload(&output).is_err() {
        return terminal_failure(tx, run, id, Failure::InvalidOutput.code(), now);
    }
    tx.execute(
        "UPDATE workflow_batches SET state='succeeded' WHERE run_id=?1 AND node_id=?2",
        params![run, id],
    )?;
    let ports = [crate::workflow_conditions::Port::Main];
    finish_step_with_ports(
        tx,
        run,
        id,
        &output,
        item_mode.then_some(ports.as_slice()),
        now,
    )
}
