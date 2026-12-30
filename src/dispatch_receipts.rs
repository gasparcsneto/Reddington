//! Durable admission and settlement for leased outbound operations.

use crate::model::{Claim, Error, Node, NodeKind, Result, Workflow, valid_id};
use crate::sqlite::{SqliteStore, valid_lease};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq)]
pub enum EffectAdmission {
    Dispatch(String),
    Reconcile(String),
}

pub enum EffectOrigin<'a> {
    Agent {
        workspace: &'a str,
        agent: &'a str,
        position: u32,
        connector: &'a str,
        tool: &'a str,
    },
    Workflow,
    Http {
        workspace: &'a str,
        position: u32,
    },
}

#[derive(Clone, Copy)]
pub enum EffectOutcome {
    Acknowledged,
    Indeterminate,
    NotSent,
}

const PAGE_SIZE: usize = 25;

#[derive(Serialize)]
pub struct DispatchReceipt {
    operation_id: String,
    node_id: String,
    kind: String,
    attempt: u32,
    position: u32,
    connector: Option<String>,
    target: Option<String>,
    state: String,
}

#[derive(Serialize)]
pub struct DispatchReceiptPage {
    receipts: Vec<DispatchReceipt>,
    next_before: Option<i64>,
}

pub fn protected(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Agent | NodeKind::McpTool)
        || (node.kind == NodeKind::Http
            && node
                .http
                .as_ref()
                .is_some_and(|binding| binding.method.mutating()))
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_dispatch_receipts (
            operation_id TEXT PRIMARY KEY,
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            workflow_id TEXT NOT NULL,
            workspace_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            agent_id TEXT,
            epoch INTEGER NOT NULL,
            attempt INTEGER NOT NULL,
            position INTEGER NOT NULL,
            tool TEXT NOT NULL CHECK(tool IN ('mcp_call','http_request')),
            connector_ref TEXT,
            tool_ref TEXT,
            state TEXT NOT NULL CHECK(state IN ('started','acknowledged','indeterminate','not_sent')),
            started_ms INTEGER NOT NULL,
            settled_ms INTEGER,
            UNIQUE(run_id, node_id, epoch, position)
        ) STRICT;",
    )?;
    let legacy: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='mcp_effect_receipts')",
        [],
        |row| row.get(0),
    )?;
    if legacy {
        copy_mcp_receipts(tx)?;
    }
    tx.execute_batch(
        "CREATE VIEW IF NOT EXISTS mcp_effect_receipts AS
         SELECT * FROM workflow_dispatch_receipts WHERE tool='mcp_call';",
    )?;
    Ok(())
}

fn copy_mcp_receipts(tx: &Transaction<'_>) -> Result<()> {
    // The first MCP pilot recorded no target detail.
    for (column, sql) in [
        (
            "connector_ref",
            "ALTER TABLE mcp_effect_receipts ADD COLUMN connector_ref TEXT",
        ),
        (
            "tool_ref",
            "ALTER TABLE mcp_effect_receipts ADD COLUMN tool_ref TEXT",
        ),
    ] {
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('mcp_effect_receipts') WHERE name=?1)",
            [column],
            |row| row.get(0),
        )?;
        if !exists {
            tx.execute_batch(sql)?;
        }
    }
    tx.execute_batch(
        "INSERT INTO workflow_dispatch_receipts
           (operation_id,run_id,node_id,workflow_id,workspace_id,revision,agent_id,
            epoch,attempt,position,tool,connector_ref,tool_ref,state,started_ms,settled_ms)
         SELECT operation_id,run_id,node_id,workflow_id,workspace_id,revision,agent_id,
                epoch,attempt,position,tool,connector_ref,tool_ref,state,started_ms,settled_ms
         FROM mcp_effect_receipts;
         DROP TABLE mcp_effect_receipts;",
    )?;
    Ok(())
}

/// Keep ordinary catalog identifiers readable. Other names get a bounded
/// fingerprint, so a peer- or model-supplied value never becomes log text.
pub fn target_ref(identifier: &str) -> String {
    if !identifier.is_empty()
        && identifier.len() <= 64
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && !crate::model_providers::contains_secret_material(identifier)
    {
        identifier.to_owned()
    } else {
        format!("sha256:{:x}", Sha256::digest(identifier.as_bytes()))
    }
}

pub fn reconciliation_reason(operation: &str) -> String {
    let transport = if operation.starts_with("http-") {
        "HTTP"
    } else {
        "MCP"
    };
    format!("operator reconciliation required for {transport} effect {operation}")
}

pub(crate) fn pending(
    conn: &Connection,
    run: i64,
    node: &str,
    current_epoch: Option<i64>,
) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT operation_id FROM workflow_dispatch_receipts
             WHERE run_id=?1 AND node_id=?2 AND state!='not_sent' AND
               (?3 IS NULL OR epoch!=?3 OR state IN ('started','indeterminate'))
             ORDER BY (state!='acknowledged') DESC, epoch DESC, position DESC LIMIT 1",
            params![run, node, current_epoch],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn check_item_batch_replay(
    conn: &Connection,
    source: i64,
    workflow: &Workflow,
) -> Result<()> {
    let mut batches = workflow
        .nodes
        .iter()
        .filter(|node| {
            node.http
                .as_ref()
                .is_some_and(|binding| binding.max_mutating_items.is_some())
        })
        .peekable();
    if batches.peek().is_none() {
        return Ok(());
    }
    let completed: bool = conn.query_row(
        "SELECT state='succeeded' FROM runs WHERE id=?1",
        [source],
        |row| row.get(0),
    )?;
    if !completed {
        for node in batches {
            if let Some(operation) = pending(conn, source, &node.id, None)? {
                return Err(Error::Conflict(reconciliation_reason(&operation)));
            }
        }
    }
    Ok(())
}

pub(crate) fn interrupt(
    tx: &Transaction<'_>,
    run: i64,
    node: Option<&str>,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE workflow_dispatch_receipts SET state='indeterminate', settled_ms=?3
         WHERE run_id=?1 AND (?2 IS NULL OR node_id=?2) AND state='started'",
        params![run, node, now],
    )?;
    Ok(())
}

impl SqliteStore {
    /// Project receipt metadata only for the workflow's current workspace.
    /// The scope and receipt rows are read from the same SQLite snapshot.
    pub fn dispatch_receipt_page(
        &self,
        run_id: i64,
        workspace_id: &str,
        node_id: Option<&str>,
        before: Option<i64>,
    ) -> Result<DispatchReceiptPage> {
        if !valid_id(workspace_id)
            || node_id.is_some_and(|node| !valid_id(node))
            || before.is_some_and(|cursor| cursor < 1)
        {
            return Err(Error::Invalid("invalid dispatch receipt filter".into()));
        }
        let tx = self.connection.unchecked_transaction()?;
        let (workspace, revision): (String, i64) = tx
            .query_row(
                "SELECT COALESCE(w.workspace_id, 'default'), r.revision FROM runs r
                 JOIN workflows w ON w.id=r.workflow_id WHERE r.id=?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if workspace != workspace_id {
            return Err(Error::NotFound);
        }
        let mut rows = {
            let mut query = tx.prepare(
                "SELECT rowid,operation_id,node_id,tool,attempt,position,connector_ref,tool_ref,state
                 FROM workflow_dispatch_receipts
                 WHERE run_id=?1 AND workspace_id=?2 AND revision=?3
                   AND (?4 IS NULL OR node_id=?4) AND (?5 IS NULL OR rowid<?5)
                 ORDER BY rowid DESC LIMIT ?6",
            )?;
            let rows = query.query_map(
                params![run_id, workspace, revision, node_id, before, PAGE_SIZE + 1],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        DispatchReceipt {
                            operation_id: row.get(1)?,
                            node_id: row.get(2)?,
                            kind: row.get(3)?,
                            attempt: row.get(4)?,
                            position: row.get(5)?,
                            connector: row.get(6)?,
                            target: row.get(7)?,
                            state: row.get(8)?,
                        },
                    ))
                },
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let next_before = if rows.len() > PAGE_SIZE {
            rows.truncate(PAGE_SIZE);
            rows.last().map(|(cursor, _)| *cursor)
        } else {
            None
        };
        tx.commit()?;
        Ok(DispatchReceiptPage {
            receipts: rows.into_iter().map(|(_, receipt)| receipt).collect(),
            next_before,
        })
    }

    pub fn dispatch_to_reconcile(&self, claim: &Claim, now: i64) -> Result<Option<String>> {
        valid_lease(&self.connection, claim, now)?;
        pending(
            &self.connection,
            claim.run_id,
            &claim.node.id,
            Some(claim.epoch),
        )
    }

    /// Called only after the tool policy admits the request. A new lease must
    /// reconcile any prior dispatch in this step before it may send another.
    pub fn begin_dispatch(
        &mut self,
        claim: &Claim,
        origin: EffectOrigin<'_>,
        now: i64,
    ) -> Result<EffectAdmission> {
        let (workspace, agent, position, kind, prefix, connector, target) = match origin {
            EffectOrigin::Agent {
                workspace,
                agent,
                position,
                connector,
                tool,
            } if claim.node.kind == NodeKind::Agent
                && valid_id(agent)
                && valid_id(connector)
                && !tool.is_empty()
                && (1..=crate::agent_tools::MAX_ITERATIONS).contains(&position) =>
            {
                (
                    Some(workspace),
                    Some(agent),
                    position,
                    "mcp_call",
                    "mcp",
                    Some(target_ref(connector)),
                    target_ref(tool),
                )
            }
            EffectOrigin::Workflow if claim.node.kind == NodeKind::McpTool => {
                let binding = claim
                    .node
                    .mcp_tool
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("missing MCP effect binding".into()))?;
                let tool = binding
                    .tool_name
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("missing MCP effect tool".into()))?;
                (
                    None,
                    None,
                    1,
                    "mcp_call",
                    "mcp",
                    Some(target_ref(&binding.connector_id)),
                    target_ref(tool),
                )
            }
            EffectOrigin::Http {
                workspace,
                position,
            } if claim.node.kind == NodeKind::Http => {
                let binding = claim
                    .node
                    .http
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("missing HTTP effect binding".into()))?;
                let maximum = if claim.item_mode {
                    let batch = claim
                        .input
                        .get("items")
                        .and_then(serde_json::Value::as_array);
                    let items = batch.map_or(0, Vec::len) as u32;
                    items.min(binding.max_mutating_items.unwrap_or(1))
                } else {
                    binding.pagination.as_ref().map_or(1, |page| page.max_pages)
                };
                if !binding.method.mutating() || !(1..=maximum).contains(&position) {
                    return Err(Error::Invalid("invalid HTTP effect position".into()));
                }
                (
                    Some(workspace),
                    None,
                    position,
                    "http_request",
                    "http",
                    None,
                    binding.method.as_str().to_owned(),
                )
            }
            _ => return Err(Error::Invalid("invalid outbound effect identity".into())),
        };
        let tx = self.write()?;
        valid_lease(&tx, claim, now)?;
        let (workflow, revision, actual_workspace): (String, i64, String) = tx.query_row(
            "SELECT r.workflow_id, r.revision, COALESCE(w.workspace_id, 'default')
             FROM runs r JOIN workflows w ON w.id=r.workflow_id WHERE r.id=?1",
            [claim.run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if workspace.is_some_and(|workspace| workspace != actual_workspace) {
            return Err(Error::Forbidden);
        }
        let prior: Option<(String, i64)> = tx
            .query_row(
                "SELECT operation_id, epoch FROM workflow_dispatch_receipts
             WHERE run_id=?1 AND node_id=?2 AND state!='not_sent' AND
               (epoch!=?3 OR position=?4 OR state IN ('started','indeterminate'))
             ORDER BY (state!='acknowledged') DESC, epoch DESC, position DESC LIMIT 1",
                params![claim.run_id, claim.node.id, claim.epoch, position],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, previous_epoch)) = prior {
            if previous_epoch != claim.epoch {
                tx.execute(
                    "UPDATE workflow_dispatch_receipts SET state='indeterminate', settled_ms=?4
                     WHERE run_id=?1 AND node_id=?2 AND epoch!=?3 AND state='started'",
                    params![claim.run_id, claim.node.id, claim.epoch, now],
                )?;
            }
            tx.commit()?;
            return Ok(EffectAdmission::Reconcile(id));
        }

        let id = format!(
            "{prefix}-{}.{}.{}.{}",
            claim.run_id, claim.node.id, claim.epoch, position
        );
        tx.execute(
            "INSERT INTO workflow_dispatch_receipts
             (operation_id,run_id,node_id,workflow_id,workspace_id,revision,agent_id,
              epoch,attempt,position,tool,connector_ref,tool_ref,state,started_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,'started',?14)",
            params![
                id,
                claim.run_id,
                claim.node.id,
                workflow,
                actual_workspace,
                revision,
                agent,
                claim.epoch,
                claim.attempt,
                position,
                kind,
                connector,
                target,
                now
            ],
        )?;
        tx.commit()?;
        Ok(EffectAdmission::Dispatch(id))
    }

    /// Only the worker attempt that wrote this receipt may describe its
    /// outcome. A known acknowledgment may arrive after lease turnover.
    pub fn settle_mcp_effect(
        &mut self,
        claim: &Claim,
        operation: &str,
        acknowledged: bool,
        now: i64,
    ) -> Result<()> {
        let outcome = if acknowledged {
            EffectOutcome::Acknowledged
        } else {
            EffectOutcome::Indeterminate
        };
        self.settle_dispatch(claim, operation, outcome, now)
    }

    pub fn settle_dispatch(
        &mut self,
        claim: &Claim,
        operation: &str,
        outcome: EffectOutcome,
        now: i64,
    ) -> Result<()> {
        let state = match outcome {
            EffectOutcome::Acknowledged => "acknowledged",
            EffectOutcome::Indeterminate => "indeterminate",
            EffectOutcome::NotSent => "not_sent",
        };
        let changed = self.connection.execute(
            "UPDATE workflow_dispatch_receipts SET state=?5, settled_ms=?6
             WHERE operation_id=?1 AND run_id=?2 AND node_id=?3 AND epoch=?4
               AND (state='started' OR (state='indeterminate' AND ?5='acknowledged'))",
            params![
                operation,
                claim.run_id,
                claim.node.id,
                claim.epoch,
                state,
                now
            ],
        )?;
        if changed != 1 {
            return Err(Error::Conflict(
                "outbound effect receipt cannot be settled".into(),
            ));
        }
        Ok(())
    }
}
