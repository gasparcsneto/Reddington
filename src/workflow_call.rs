use crate::model::{
    Claim, Error, NodeKind, Payload, Result, Revision, StartRun, Workflow, validate_payload,
};
use crate::ports::Failure;
use crate::sqlite::{
    cancel_open_run, decode, enqueue_run, finish_step, revision, terminal_failure,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) const SCHEMA_VERSION: i64 = 26;
pub(crate) const IR_VERSION: u32 = 7;
const MAX_IR: u32 = crate::workflow_expressions::IR_VERSION;
const MAX_DEPTH: u32 = 4;
const MAX_TREE_RUNS: u32 = 16;
const RESUME_BATCH: u32 = 32;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_call_groups (
    root_id INTEGER PRIMARY KEY REFERENCES runs(id),
    reserved INTEGER NOT NULL CHECK(reserved BETWEEN 1 AND 16)
);
CREATE TABLE workflow_call_members (
    run_id INTEGER PRIMARY KEY REFERENCES runs(id),
    root_id INTEGER NOT NULL REFERENCES workflow_call_groups(root_id),
    depth INTEGER NOT NULL CHECK(depth BETWEEN 0 AND 4)
);
CREATE INDEX workflow_call_tree ON workflow_call_members(root_id,run_id);
CREATE TABLE workflow_calls (
    parent_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    child_id INTEGER NOT NULL UNIQUE REFERENCES workflow_call_members(run_id),
    state TEXT NOT NULL CHECK(state IN ('pending','resumed','failed','cancelled')),
    PRIMARY KEY(parent_id,node_id),
    FOREIGN KEY(parent_id,node_id) REFERENCES steps(run_id,node_id)
);
CREATE INDEX workflow_calls_pending ON workflow_calls(parent_id,node_id) WHERE state='pending';
ALTER TABLE events ADD COLUMN related_run INTEGER REFERENCES runs(id);
PRAGMA user_version=26;
";

pub(crate) fn reservation(connection: &Connection, workflow: &Workflow) -> Result<u32> {
    if workflow.schema_version < IR_VERSION {
        return Ok(1);
    }
    tree_size(connection, workflow, &mut Vec::new())
}

fn target(
    connection: &Connection,
    workflow: &str,
    number: i64,
    parent_ir: u32,
) -> Result<Revision> {
    let target = revision(connection, workflow, Some(number)).map_err(|err| match err {
        Error::NotFound => Error::Invalid("subworkflow revision does not exist".into()),
        other => other,
    })?;
    if !(5..=parent_ir).contains(&target.workflow.schema_version) {
        return Err(Error::Invalid(
            "subworkflow requires a pure publication compatible with the parent IR".into(),
        ));
    }
    Ok(target)
}

fn tree_size(
    connection: &Connection,
    workflow: &Workflow,
    ancestry: &mut Vec<String>,
) -> Result<u32> {
    if ancestry.contains(&workflow.id) {
        return Err(Error::Invalid("recursive subworkflow dependency".into()));
    }
    if ancestry.len() > MAX_DEPTH as usize {
        return Err(Error::Invalid("subworkflow nesting limit reached".into()));
    }
    ancestry.push(workflow.id.clone());
    let mut total = 1;
    for node in workflow
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Call)
    {
        let (Some(id), Some(number)) = (&node.call_workflow, node.call_revision) else {
            return Err(Error::Storage(
                "pinned subworkflow configuration is incomplete".into(),
            ));
        };
        let selected = target(connection, id, number, workflow.schema_version)?;
        total += tree_size(connection, &selected.workflow, ancestry)?;
        if total > MAX_TREE_RUNS {
            return Err(Error::Invalid(
                "subworkflow tree can reserve at most 16 runs".into(),
            ));
        }
    }
    ancestry.pop();
    Ok(total)
}

pub(crate) fn register_root(tx: &Transaction<'_>, run: i64, reserved: u32) -> Result<()> {
    if reserved > 1 {
        tx.execute(
            "INSERT INTO workflow_call_groups VALUES (?1,?2)",
            params![run, reserved],
        )?;
        tx.execute("INSERT INTO workflow_call_members VALUES (?1,?1,0)", [run])?;
    }
    Ok(())
}

pub(crate) fn parent_run(connection: &Connection, run: i64) -> Result<Option<i64>> {
    Ok(connection
        .query_row(
            "SELECT parent_id FROM workflow_calls WHERE child_id=?1",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

fn record(
    tx: &Transaction<'_>,
    parent: i64,
    node: &str,
    child: i64,
    kind: &str,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO events(run_id,node_id,kind,time_ms,related_run) VALUES(?1,?2,?3,?4,?5)",
        params![parent, node, kind, now, child],
    )?;
    Ok(())
}

pub(crate) fn dispatch_if_call(tx: &Transaction<'_>, claim: &Claim, now: i64) -> Result<bool> {
    let document: Option<String> = tx
        .query_row(
            "SELECT v.document FROM runs r JOIN revisions v
         ON v.workflow_id=r.workflow_id AND v.revision=r.revision
         WHERE r.id=?1 AND v.ir_version BETWEEN ?2 AND ?3",
            params![claim.run_id, IR_VERSION, MAX_IR],
            |row| row.get(0),
        )
        .optional()?;
    let Some(document) = document else {
        return Ok(false);
    };
    let workflow: Workflow = decode(&document)?;
    let node = workflow.node(&claim.node.id).ok_or_else(|| {
        Error::Storage("call candidate missing from the pinned publication".into())
    })?;
    if node.kind != NodeKind::Call {
        return Ok(false);
    }
    let (Some(id), Some(revision)) = (&node.call_workflow, node.call_revision) else {
        return Err(Error::Storage(
            "pinned subworkflow configuration is incomplete".into(),
        ));
    };
    let (parent, node_id) = (claim.run_id, node.id.as_str());
    let (root, depth, reserved, used): (i64, u32, u32, u32) = tx.query_row(
        "SELECT m.root_id,m.depth,g.reserved,
            (SELECT count(*) FROM workflow_call_members WHERE root_id=m.root_id)
         FROM workflow_call_members m JOIN workflow_call_groups g ON g.root_id=m.root_id
         JOIN runs r ON r.id=m.root_id AND r.state='running'
         WHERE m.run_id=?1",
        [parent],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    if depth >= MAX_DEPTH || used >= reserved {
        return Err(Error::Storage(
            "subworkflow exceeded its reserved capacity".into(),
        ));
    }
    let selected = target(tx, id, revision, workflow.schema_version)?;
    let input: String = tx.query_row(
        "SELECT predecessor.output FROM steps step JOIN steps predecessor
         ON predecessor.run_id=step.run_id AND predecessor.node_id=step.parent_id
         WHERE step.run_id=?1 AND step.node_id=?2 AND predecessor.state='succeeded'",
        params![parent, node_id],
        |row| row.get(0),
    )?;
    let request = StartRun {
        workflow_id: id.clone(),
        input: Payload::new(),
        idempotency_key: None,
        revision: Some(revision),
    };
    let child = enqueue_run(tx, &request, &selected, &input, now, None)?;
    tx.execute(
        "INSERT INTO workflow_call_members VALUES (?1,?2,?3)",
        params![child, root, depth + 1],
    )?;
    tx.execute(
        "INSERT INTO workflow_calls VALUES (?1,?2,?3,?4,'pending')",
        params![parent, node_id, claim.epoch, child],
    )?;
    tx.execute(
        "UPDATE steps SET state='awaiting_child',worker=NULL,deadline_ms=NULL,failure=NULL WHERE run_id=?1 AND node_id=?2",
        params![parent,node_id],
    )?;
    record(tx, parent, node_id, child, "step.child_admitted", now)?;
    Ok(true)
}

pub(crate) fn cancel_tree(tx: &Transaction<'_>, root: i64, now: i64) -> Result<()> {
    let active = {
        let mut statement = tx.prepare(
            "SELECT m.run_id FROM workflow_call_members m JOIN runs r ON r.id=m.run_id
             WHERE m.root_id=?1 AND m.run_id<>?1 AND r.state IN ('queued','running')
             ORDER BY m.depth DESC,m.run_id",
        )?;
        let rows = statement.query_map([root], |row| row.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for run in active {
        cancel_open_run(tx, run, now)?;
    }
    tx.execute(
        "UPDATE workflow_calls SET state='cancelled' WHERE state='pending'
         AND parent_id IN(SELECT run_id FROM workflow_call_members WHERE root_id=?1)",
        [root],
    )?;
    Ok(())
}

fn fail_ancestors(
    tx: &Transaction<'_>,
    mut parent: i64,
    mut node: String,
    mut child: i64,
    mut failure: &str,
    now: i64,
) -> Result<()> {
    loop {
        tx.execute(
            "UPDATE workflow_calls SET state='failed' WHERE parent_id=?1 AND node_id=?2 AND state='pending'",
            params![parent,node],
        )?;
        record(tx, parent, &node, child, "step.child_failed", now)?;
        terminal_failure(tx, parent, &node, failure, now)?;
        let caller: Option<(i64,String)> = tx.query_row(
            "SELECT parent_id,node_id FROM workflow_calls WHERE child_id=?1 AND state='pending'",
            [parent], |row| Ok((row.get(0)?,row.get(1)?)),
        ).optional()?;
        let Some((ancestor, destination)) = caller else {
            return Ok(());
        };
        child = parent;
        parent = ancestor;
        node = destination;
        failure = "child_failed";
    }
}

fn child_output(tx: &Transaction<'_>, child: i64) -> Result<Payload> {
    let mut statement = tx.prepare(
        "SELECT s.node_id,s.output FROM steps s WHERE s.run_id=?1 AND s.state='succeeded'
         AND NOT EXISTS(SELECT 1 FROM workflow_inputs i WHERE i.run_id=?1 AND i.source_id=s.node_id AND i.state='produced')
         ORDER BY s.node_id",
    )?;
    let mut rows = statement.query([child])?;
    let mut outputs = BTreeMap::<String, Payload>::new();
    while let Some(row) = rows.next()? {
        let data: String = row.get(1)?;
        outputs.insert(row.get(0)?, decode(&data)?);
    }
    Ok(Payload::from_iter([("outputs".into(), json!(outputs))]))
}

pub(crate) fn resume_due(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let ready = {
        let mut statement = tx.prepare(
            "SELECT c.parent_id,c.node_id,c.child_id,r.state FROM workflow_calls c
             JOIN runs r ON r.id=c.child_id
             JOIN runs p ON p.id=c.parent_id AND p.state='running'
             JOIN steps s ON s.run_id=c.parent_id AND s.node_id=c.node_id
                         AND s.state='awaiting_child' AND s.epoch=c.epoch
             WHERE c.state='pending' AND r.state IN ('succeeded','dead_letter','cancelled')
             ORDER BY c.parent_id,c.node_id LIMIT ?1",
        )?;
        let rows = statement.query_map([RESUME_BATCH], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (parent, node, child, child_state) in ready {
        let eligible = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM workflow_calls c JOIN runs p ON p.id=c.parent_id AND p.state='running'
             JOIN steps s ON s.run_id=c.parent_id AND s.node_id=c.node_id
                         AND s.state='awaiting_child' AND s.epoch=c.epoch
             WHERE c.parent_id=?1 AND c.node_id=?2 AND c.state='pending')",
            params![parent,node], |row| row.get::<_,bool>(0),
        )?;
        if !eligible {
            continue;
        }
        if child_state != "succeeded" {
            fail_ancestors(tx, parent, node, child, "child_failed", now)?;
            continue;
        }
        let output = child_output(tx, child)?;
        if validate_payload(&output).is_err() {
            fail_ancestors(tx, parent, node, child, Failure::InvalidOutput.code(), now)?;
            continue;
        }
        tx.execute(
            "UPDATE workflow_calls SET state='resumed' WHERE parent_id=?1 AND node_id=?2 AND state='pending'",
            params![parent,node],
        )?;
        record(tx, parent, &node, child, "step.child_resumed", now)?;
        finish_step(tx, parent, &node, &output, now)?;
    }
    Ok(())
}
