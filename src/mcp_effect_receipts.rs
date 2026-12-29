//! Durable admission and settlement for leased MCP tool calls.

use crate::model::{Claim, Error, NodeKind, Result, valid_id};
use crate::sqlite::{SqliteStore, valid_lease};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};

#[derive(Debug, PartialEq, Eq)]
pub enum McpEffectAdmission {
    Dispatch(String),
    Reconcile(String),
}

pub enum McpEffectOrigin<'a> {
    Agent {
        workspace: &'a str,
        agent: &'a str,
        position: u32,
        connector: &'a str,
        tool: &'a str,
    },
    Workflow,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_effect_receipts (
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
            tool TEXT NOT NULL CHECK(tool = 'mcp_call'),
            connector_ref TEXT,
            tool_ref TEXT,
            state TEXT NOT NULL CHECK(state IN ('started','acknowledged','indeterminate')),
            started_ms INTEGER NOT NULL,
            settled_ms INTEGER,
            UNIQUE(run_id, node_id, epoch, position)
        ) STRICT;",
    )?;
    // Earlier Phase 201 candidates already created the table. Keep those
    // receipts fencing recovery even though their target detail is unavailable.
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
    format!("operator reconciliation required for MCP effect {operation}")
}

pub(crate) fn pending(
    conn: &Connection,
    run: i64,
    node: &str,
    current_epoch: Option<i64>,
) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT operation_id FROM mcp_effect_receipts
             WHERE run_id=?1 AND node_id=?2 AND
               (?3 IS NULL OR epoch!=?3 OR state IN ('started','indeterminate'))
             ORDER BY (state!='acknowledged') DESC, epoch DESC, position DESC LIMIT 1",
            params![run, node, current_epoch],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn interrupt(
    tx: &Transaction<'_>,
    run: i64,
    node: Option<&str>,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE mcp_effect_receipts SET state='indeterminate', settled_ms=?3
         WHERE run_id=?1 AND (?2 IS NULL OR node_id=?2) AND state='started'",
        params![run, node, now],
    )?;
    Ok(())
}

impl SqliteStore {
    pub fn mcp_effect_to_reconcile(&self, claim: &Claim, now: i64) -> Result<Option<String>> {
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
    pub fn begin_mcp_effect(
        &mut self,
        claim: &Claim,
        origin: McpEffectOrigin<'_>,
        now: i64,
    ) -> Result<McpEffectAdmission> {
        let (workspace, agent, position, connector, tool) = match origin {
            McpEffectOrigin::Agent {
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
                (Some(workspace), Some(agent), position, connector, tool)
            }
            McpEffectOrigin::Workflow if claim.node.kind == NodeKind::McpTool => {
                let binding = claim
                    .node
                    .mcp_tool
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("missing MCP effect binding".into()))?;
                let tool = binding
                    .tool_name
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("missing MCP effect tool".into()))?;
                (None, None, 1, binding.connector_id.as_str(), tool)
            }
            _ => return Err(Error::Invalid("invalid MCP effect identity".into())),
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
                "SELECT operation_id, epoch FROM mcp_effect_receipts
             WHERE run_id=?1 AND node_id=?2 AND
               (epoch!=?3 OR position=?4 OR state IN ('started','indeterminate'))
             ORDER BY (state!='acknowledged') DESC, epoch DESC, position DESC LIMIT 1",
                params![claim.run_id, claim.node.id, claim.epoch, position],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, previous_epoch)) = prior {
            if previous_epoch != claim.epoch {
                tx.execute(
                    "UPDATE mcp_effect_receipts SET state='indeterminate', settled_ms=?4
                     WHERE run_id=?1 AND node_id=?2 AND epoch!=?3 AND state='started'",
                    params![claim.run_id, claim.node.id, claim.epoch, now],
                )?;
            }
            tx.commit()?;
            return Ok(McpEffectAdmission::Reconcile(id));
        }

        let id = format!(
            "mcp-{}.{}.{}.{}",
            claim.run_id, claim.node.id, claim.epoch, position
        );
        tx.execute(
            "INSERT INTO mcp_effect_receipts
             (operation_id,run_id,node_id,workflow_id,workspace_id,revision,agent_id,
              epoch,attempt,position,tool,connector_ref,tool_ref,state,started_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'mcp_call',?11,?12,'started',?13)",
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
                target_ref(connector),
                target_ref(tool),
                now
            ],
        )?;
        tx.commit()?;
        Ok(McpEffectAdmission::Dispatch(id))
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
        let state = if acknowledged {
            "acknowledged"
        } else {
            "indeterminate"
        };
        let changed = self.connection.execute(
            "UPDATE mcp_effect_receipts SET state=?5, settled_ms=?6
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
                "MCP effect receipt cannot be settled".into(),
            ));
        }
        Ok(())
    }
}
