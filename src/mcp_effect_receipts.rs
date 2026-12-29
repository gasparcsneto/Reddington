//! Durable admission and settlement for leased MCP tool calls.

use crate::model::{Claim, Error, NodeKind, Result, valid_id};
use crate::sqlite::{SqliteStore, valid_lease};
use rusqlite::{OptionalExtension, Transaction, params};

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
            state TEXT NOT NULL CHECK(state IN ('started','acknowledged','indeterminate')),
            started_ms INTEGER NOT NULL,
            settled_ms INTEGER,
            UNIQUE(run_id, node_id, epoch, position)
        ) STRICT;",
    )?;
    Ok(())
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
    /// Called only after the tool policy admits the request. A new lease must
    /// reconcile any prior dispatch in this step before it may send another.
    pub fn begin_mcp_effect(
        &mut self,
        claim: &Claim,
        origin: McpEffectOrigin<'_>,
        now: i64,
    ) -> Result<McpEffectAdmission> {
        let (workspace, agent, position) = match origin {
            McpEffectOrigin::Agent {
                workspace,
                agent,
                position,
            } if claim.node.kind == NodeKind::Agent
                && valid_id(agent)
                && (1..=crate::agent_tools::MAX_ITERATIONS).contains(&position) =>
            {
                (Some(workspace), Some(agent), position)
            }
            McpEffectOrigin::Workflow
                if claim.node.kind == NodeKind::McpTool
                    && claim
                        .node
                        .mcp_tool
                        .as_ref()
                        .is_some_and(|binding| binding.tool_name.is_some()) =>
            {
                (None, None, 1)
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
             ORDER BY epoch DESC, position DESC LIMIT 1",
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
              epoch,attempt,position,tool,state,started_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'mcp_call','started',?11)",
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
