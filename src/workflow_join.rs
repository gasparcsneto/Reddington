use crate::model::{Error, Payload, Result, Workflow};
use crate::sqlite::{decode, event};
use crate::workflow_conditions::Port;
use rusqlite::{Transaction, params};
use serde_json::json;

pub(crate) const SCHEMA_VERSION: i64 = 24;
pub(crate) const IR_VERSION: u32 = 5;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_inputs (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    port TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal>=0 AND ordinal<8),
    source_id TEXT NOT NULL,
    source_port TEXT NOT NULL CHECK(source_port IN ('main','true','false')),
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','produced','skipped')),
    decision TEXT,
    CHECK((state='skipped')=(decision IS NOT NULL)),
    PRIMARY KEY(run_id,node_id,port),
    UNIQUE(run_id,node_id,ordinal),
    FOREIGN KEY(run_id,node_id) REFERENCES steps(run_id,node_id),
    FOREIGN KEY(run_id,source_id) REFERENCES steps(run_id,node_id),
    FOREIGN KEY(run_id,decision) REFERENCES steps(run_id,node_id)
);
CREATE INDEX workflow_inputs_source ON workflow_inputs(run_id,source_id,node_id,ordinal);
PRAGMA user_version=24;
";

pub(crate) fn register(tx: &Transaction<'_>, run: i64, workflow: &Workflow) -> Result<()> {
    let mut statement = tx.prepare(
        "INSERT INTO workflow_inputs(run_id,node_id,port,ordinal,source_id,source_port)
         VALUES (?1,?2,?3,?4,?5,?6)",
    )?;
    for edge in &workflow.edges {
        let target = workflow
            .node(&edge.to)
            .ok_or_else(|| Error::Storage("destination missing from the pinned workflow".into()))?;
        let port = edge.to_port.as_deref().ok_or_else(|| {
            Error::Storage("destination port missing from the pinned workflow".into())
        })?;
        let source_port = edge
            .from_port
            .clone()
            .ok_or_else(|| Error::Storage("source port missing from the pinned workflow".into()))?;
        let ordinal = match &target.inputs {
            Some(inputs) => inputs
                .iter()
                .position(|input| input == port)
                .ok_or_else(|| {
                    Error::Storage("destination port missing from the pinned join".into())
                })?,
            None => 0,
        };
        statement.execute(params![
            run,
            edge.to,
            port,
            ordinal,
            edge.from,
            source_port.as_str()
        ])?;
    }
    Ok(())
}

pub(crate) fn enabled(tx: &Transaction<'_>, run: i64) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs r JOIN revisions v
          ON v.workflow_id=r.workflow_id AND v.revision=r.revision
          WHERE r.id=?1 AND v.ir_version>=?2)",
        params![run, IR_VERSION],
        |row| row.get(0),
    )?)
}

pub(crate) fn output(tx: &Transaction<'_>, run: i64, node: &str) -> Result<Option<Payload>> {
    let mut statement = tx.prepare(
        "SELECT i.port,i.state,s.output FROM workflow_inputs i
         JOIN steps s ON s.run_id=i.run_id AND s.node_id=i.source_id
         WHERE i.run_id=?1 AND i.node_id=?2 AND EXISTS (
             SELECT 1 FROM workflow_inputs WHERE run_id=?1 AND node_id=?2 AND ordinal>0
         ) ORDER BY i.ordinal",
    )?;
    let mut rows = statement.query(params![run, node])?;
    let mut inputs = Vec::new();
    while let Some(row) = rows.next()? {
        let port: String = row.get(0)?;
        let state: String = row.get(1)?;
        let input = match state.as_str() {
            "produced" => {
                let checkpoint: String = row.get(2)?;
                let value: Payload = decode(&checkpoint)?;
                json!({"port": port, "state": "produced", "value": value})
            }
            "skipped" => json!({"port": port, "state": "skipped"}),
            _ => {
                return Err(Error::Storage(
                    "join finalized before its inputs resolved".into(),
                ));
            }
        };
        inputs.push(input);
    }
    Ok((!inputs.is_empty()).then(|| Payload::from_iter([("inputs".to_owned(), json!(inputs))])))
}

pub(crate) fn first_produced(tx: &Transaction<'_>, run: i64, node: &str) -> Result<Payload> {
    let output: String = tx.query_row(
        "SELECT s.output FROM workflow_inputs i JOIN steps s
           ON s.run_id=i.run_id AND s.node_id=i.source_id
         WHERE i.run_id=?1 AND i.node_id=?2 AND i.state='produced'
         ORDER BY i.ordinal LIMIT 1",
        params![run, node],
        |row| row.get(0),
    )?;
    decode(&output)
}

pub(crate) fn resolve(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    selected: Option<Port>,
    now: i64,
) -> Result<()> {
    resolve_ports(
        tx,
        run,
        node,
        selected.as_ref().map(std::slice::from_ref),
        now,
    )
}

pub(crate) fn resolve_ports(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    selected: Option<&[Port]>,
    now: i64,
) -> Result<()> {
    let mut pending = vec![(node.to_owned(), selected, None::<String>)];
    while let Some((source, selected, cause)) = pending.pop() {
        let targets = {
            let mut statement = tx.prepare(
                "SELECT node_id,port,source_port FROM workflow_inputs
                 WHERE run_id=?1 AND source_id=?2 ORDER BY node_id,ordinal",
            )?;
            let rows = statement.query_map(params![run, source], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (target, port, source_port) in targets {
            let decision = cause.as_deref().or_else(|| {
                selected
                    .filter(|active| !active.iter().any(|port| port.as_str() == source_port))
                    .map(|_| source.as_str())
            });
            let state = if decision.is_some() {
                "skipped"
            } else {
                "produced"
            };
            if tx.execute(
                "UPDATE workflow_inputs SET state=?4,decision=?5
                 WHERE run_id=?1 AND node_id=?2 AND port=?3 AND state='pending'",
                params![run, target, port, state, decision],
            )? != 1
            {
                return Err(Error::Storage("workflow input already resolved".into()));
            }
            if let Some(decision) = ready_or_skipped(tx, run, &target, now)? {
                pending.push((target, None, Some(decision)));
            }
        }
    }
    Ok(())
}

fn ready_or_skipped(
    tx: &Transaction<'_>,
    run: i64,
    target: &str,
    now: i64,
) -> Result<Option<String>> {
    let (total, pending, produced): (u32, u32, u32) = tx.query_row(
        "SELECT count(*),count(*) FILTER(WHERE state='pending'),count(*) FILTER(WHERE state='produced')
         FROM workflow_inputs WHERE run_id=?1 AND node_id=?2",
        params![run, target],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if pending != 0 {
        return Ok(None);
    }
    if produced != 0 {
        if tx.execute(
            "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting'",
            params![run, target, now],
        )? != 1
        {
            return Err(Error::Storage("unexpected ready step during input resolution".into()));
        }
        if total > 1 {
            event(tx, run, Some(target), "step.join_ready", now)?;
        }
        return Ok(None);
    }
    let decision: String = tx.query_row(
        "SELECT decision FROM workflow_inputs WHERE run_id=?1 AND node_id=?2 ORDER BY ordinal LIMIT 1",
        params![run, target],
        |row| row.get(0),
    )?;
    if tx.execute(
        "UPDATE steps SET state='skipped',skipped_by=?3
         WHERE run_id=?1 AND node_id=?2 AND state='waiting' AND attempt=0",
        params![run, target, decision],
    )? != 1
    {
        return Err(Error::Storage(
            "unexpected skipped step during input resolution".into(),
        ));
    }
    tx.execute(
        "INSERT INTO events(run_id,node_id,kind,time_ms,decision) VALUES (?1,?2,'step.skipped',?3,?4)",
        params![run,target,now,decision],
    )?;
    Ok(Some(decision))
}
