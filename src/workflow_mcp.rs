//! Durable authorization for the single bundled pure MCP node.
use crate::mcp_approval::{Arguments, PROTOCOL, SCHEMA_SHA256, Scope, TOOL};
use crate::model::{Error, NodeKind, Payload, Result, valid_id};
use crate::sqlite::{SqliteStore, event, finish_step, revision, terminal_failure};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const WAIT_MS: i64 = 600_000;
const APPROVAL_MS: i64 = 120_000;
const LEASE_MS: i64 = 10_000;

pub(crate) const SCHEMA: &str = "
ALTER TABLE revisions ADD COLUMN ir_version INTEGER NOT NULL DEFAULT 1;
CREATE TABLE workflow_mcp_steps (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    proposal_sha256 TEXT NOT NULL,
    wait_started_ms INTEGER NOT NULL,
    wait_deadline_ms INTEGER NOT NULL,
    generation INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(run_id,node_id),
    FOREIGN KEY(run_id,node_id) REFERENCES steps(run_id,node_id)
);
CREATE TABLE workflow_mcp_approvals (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    proposal_sha256 TEXT NOT NULL,
    operator TEXT NOT NULL,
    issuer BLOB NOT NULL,
    login_scope BLOB NOT NULL,
    approved_ms INTEGER NOT NULL,
    expires_ms INTEGER NOT NULL,
    consumed_ms INTEGER,
    PRIMARY KEY(run_id,node_id,generation),
    FOREIGN KEY(run_id,node_id) REFERENCES workflow_mcp_steps(run_id,node_id)
);
ALTER TABLE events ADD COLUMN approval_generation INTEGER;
ALTER TABLE events ADD COLUMN operator TEXT;
PRAGMA user_version=7;
";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    tool: String,
    protocol: String,
    schema_sha256: String,
    fixture_sha256: String,
    pub arguments: Arguments,
}

impl Preview {
    pub(crate) fn validate(&self, fixture: &str) -> Result<()> {
        if self.tool != TOOL
            || self.protocol != PROTOCOL
            || self.schema_sha256 != SCHEMA_SHA256
            || self.fixture_sha256 != fixture
            || fixture.len() != 64
            || !fixture
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(Error::Invalid(
                "MCP preview capability does not match".into(),
            ));
        }
        self.arguments.digest()?;
        Ok(())
    }
}

#[derive(Serialize)]
struct Binding<'a> {
    workflow_id: &'a str,
    revision: i64,
    run_id: i64,
    node_id: &'a str,
    tool: &'a str,
    protocol: &'a str,
    schema_sha256: &'a str,
    arguments_sha256: &'a str,
    fixture_sha256: &'a str,
}

fn digest(
    workflow_id: &str,
    revision: i64,
    run_id: i64,
    node_id: &str,
    node: &Preview,
) -> Result<String> {
    let binding = Binding {
        workflow_id,
        revision,
        run_id,
        node_id,
        tool: &node.tool,
        protocol: &node.protocol,
        schema_sha256: &node.schema_sha256,
        arguments_sha256: &node.arguments.digest()?,
        fixture_sha256: &node.fixture_sha256,
    };
    let canonical = serde_json::to_vec(&binding)
        .map_err(|_| Error::Storage("cannot encode MCP proposal".into()))?;
    let mut hash = Sha256::new();
    hash.update(b"reddington:mcp-workflow-approval:v1\n");
    hash.update(canonical);
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn open_child_gate(
    tx: &Transaction<'_>,
    run: i64,
    parent: &str,
    now: i64,
) -> Result<()> {
    let pinned = tx
        .query_row(
            "SELECT run.workflow_id,run.revision FROM runs AS run JOIN revisions AS rev
         ON rev.workflow_id=run.workflow_id AND rev.revision=run.revision
         WHERE run.id=?1 AND rev.ir_version=2",
            [run],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((id, number)) = pinned else {
        return Ok(());
    };
    let pinned = revision(tx, &id, Some(number))?;
    let workflow = pinned.workflow;
    let child = workflow
        .edges
        .iter()
        .filter(|edge| edge.from == parent)
        .filter_map(|edge| workflow.node(&edge.to))
        .find(|node| node.kind == NodeKind::McpPure);
    let Some(child) = child else { return Ok(()) };
    let preview = child
        .mcp
        .as_ref()
        .ok_or_else(|| Error::Storage("missing MCP preview".into()))?;
    let proposal = digest(&id, number, run, &child.id, preview)?;
    tx.execute(
        "INSERT INTO workflow_mcp_steps(run_id,node_id,proposal_sha256,wait_started_ms,wait_deadline_ms)
         VALUES(?1,?2,?3,?4,?5)",
        params![run, child.id, proposal, now, now.saturating_add(WAIT_MS)],
    )?;
    tx.execute(
        "UPDATE steps SET state='awaiting_approval' WHERE run_id=?1 AND node_id=?2 AND state='waiting'",
        params![run, child.id],
    )?;
    event(tx, run, Some(&child.id), "step.approval_required", now)
}

/// Authority supplied by the authenticated supervisor while holding its live-login barrier.
/// The store compares durability bindings. The caller must verify the session is still live.
pub struct Authority<'a> {
    pub scope: &'a Scope,
    pub issuer: &'a [u8; 32],
    pub fixture: &'a str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Proposal {
    pub proposal_sha256: String,
    pub generation: i64,
    pub wait_deadline_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ApprovalReceipt {
    pub generation: i64,
    pub operator: String,
    pub expires_ms: i64,
}

struct Gate {
    proposal: Proposal,
    wait_started_ms: i64,
    state: String,
    epoch: i64,
}

fn gate(db: &Connection, run: i64, node: &str) -> Result<Gate> {
    db.query_row(
        "SELECT gate.proposal_sha256,gate.generation,gate.wait_deadline_ms,gate.wait_started_ms,
                step.state,step.epoch
         FROM workflow_mcp_steps AS gate JOIN steps AS step USING(run_id,node_id)
         WHERE gate.run_id=?1 AND gate.node_id=?2",
        params![run, node],
        |r| {
            Ok(Gate {
                proposal: Proposal {
                    proposal_sha256: r.get(0)?,
                    generation: r.get(1)?,
                    wait_deadline_ms: r.get(2)?,
                },
                wait_started_ms: r.get(3)?,
                state: r.get(4)?,
                epoch: r.get(5)?,
            })
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn open_gate(tx: &Transaction<'_>, run: i64, node: &str, now: i64) -> Result<Gate> {
    let gate = gate(tx, run, node)?;
    if !matches!(gate.state.as_str(), "awaiting_approval" | "approved")
        || now < gate.wait_started_ms
        || now >= gate.proposal.wait_deadline_ms
    {
        return Err(Error::Conflict("MCP approval gate is closed".into()));
    }
    Ok(gate)
}

fn bound_preview(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    fixture: &str,
    proposal: &str,
) -> Result<Preview> {
    let (id, number) = tx
        .query_row(
            "SELECT workflow_id,revision FROM runs WHERE id=?1 AND state='running'",
            [run],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?
        .ok_or(Error::Conflict("MCP run is closed".into()))?;
    let mut pinned = revision(tx, &id, Some(number))?.workflow;
    let preview = pinned
        .nodes
        .iter_mut()
        .find(|candidate| candidate.id == node && candidate.kind == NodeKind::McpPure)
        .and_then(|candidate| candidate.mcp.take())
        .ok_or_else(|| Error::Storage("missing MCP preview in pinned revision".into()))?;
    preview.validate(fixture).map_err(|_| Error::Forbidden)?;
    if digest(&id, number, run, node, &preview)? != proposal {
        return Err(Error::Conflict("MCP proposal has changed".into()));
    }
    Ok(preview)
}

pub struct McpLease {
    run_id: i64,
    node_id: String,
    worker: String,
    epoch: i64,
    deadline_ms: i64,
    arguments: Arguments,
}

impl McpLease {
    pub fn deadline_ms(&self) -> i64 {
        self.deadline_ms
    }
    pub fn arguments(&self) -> &Arguments {
        &self.arguments
    }
}

#[derive(Clone, Copy)]
pub enum McpFailure {
    Timeout,
    Failed,
}

impl SqliteStore {
    /// Read a proposal through a trusted supervisor. No lease or receipt is created.
    pub fn mcp_proposal(&self, run: i64, node: &str) -> Result<Proposal> {
        Ok(gate(&self.connection, run, node)?.proposal)
    }

    pub fn approve_workflow_mcp(
        &mut self,
        run: i64,
        node: &str,
        reviewed: &Proposal,
        authority: &Authority<'_>,
        now: i64,
    ) -> Result<ApprovalReceipt> {
        if !valid_id(&authority.scope.operator) {
            return Err(Error::Forbidden);
        }
        let tx = self.write()?;
        let gate = open_gate(&tx, run, node, now)?;
        if gate.proposal != *reviewed {
            return Err(Error::Conflict("MCP approval changed".into()));
        }
        bound_preview(&tx, run, node, authority.fixture, &reviewed.proposal_sha256)?;
        let generation = reviewed
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::Storage("MCP approval generation limit".into()))?;
        let expires_ms = now
            .saturating_add(APPROVAL_MS)
            .min(reviewed.wait_deadline_ms);
        tx.execute(
            "INSERT INTO workflow_mcp_approvals(run_id,node_id,generation,proposal_sha256,operator,issuer,
             login_scope,approved_ms,expires_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![run, node, generation, reviewed.proposal_sha256, authority.scope.operator,
                    &authority.issuer[..], &authority.scope.login_scope[..], now, expires_ms],
        )?;
        tx.execute(
            "UPDATE workflow_mcp_steps SET generation=?3 WHERE run_id=?1 AND node_id=?2",
            params![run, node, generation],
        )?;
        tx.execute(
            "UPDATE steps SET state='approved' WHERE run_id=?1 AND node_id=?2",
            params![run, node],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,approval_generation,operator)
             VALUES(?1,?2,'step.mcp_approved',?3,?4,?5)",
            params![run, node, now, generation, authority.scope.operator],
        )?;
        tx.commit()?;
        Ok(ApprovalReceipt {
            generation,
            operator: authority.scope.operator.clone(),
            expires_ms,
        })
    }

    pub fn reserve_workflow_mcp(
        &mut self,
        run: i64,
        node: &str,
        generation: i64,
        authority: &Authority<'_>,
        worker: &str,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<McpLease> {
        if !valid_id(worker) {
            return Err(Error::Invalid("invalid worker id".into()));
        }
        let tx = self.write()?;
        let now = clock()?;
        let gate = open_gate(&tx, run, node, now)?;
        if gate.state != "approved" || gate.proposal.generation != generation {
            return Err(Error::Conflict("MCP approval is inactive".into()));
        }
        let preview = bound_preview(
            &tx,
            run,
            node,
            authority.fixture,
            &gate.proposal.proposal_sha256,
        )?;
        let consumed = tx.execute(
            "UPDATE workflow_mcp_approvals SET consumed_ms=?4
             WHERE run_id=?1 AND node_id=?2 AND generation=?3 AND proposal_sha256=?5
             AND operator=?6 AND issuer=?7 AND login_scope=?8
             AND consumed_ms IS NULL AND approved_ms<=?4 AND ?4<expires_ms",
            params![
                run,
                node,
                generation,
                now,
                gate.proposal.proposal_sha256,
                authority.scope.operator,
                &authority.issuer[..],
                &authority.scope.login_scope[..]
            ],
        )?;
        if consumed != 1 {
            return Err(Error::Forbidden);
        }
        let deadline_ms = now.saturating_add(LEASE_MS);
        tx.execute(
            "UPDATE steps SET state='leased',worker=?3,deadline_ms=?4,epoch=epoch+1,attempt=attempt+1
             WHERE run_id=?1 AND node_id=?2",
            params![run, node, worker, deadline_ms],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,worker,approval_generation,operator)
             VALUES(?1,?2,'step.mcp_reserved',?3,?4,?5,?6)",
            params![run, node, now, worker, generation, authority.scope.operator],
        )?;
        tx.commit()?;
        Ok(McpLease {
            run_id: run,
            node_id: node.into(),
            worker: worker.into(),
            epoch: gate.epoch + 1,
            deadline_ms,
            arguments: preview.arguments,
        })
    }

    pub fn finish_workflow_mcp(
        &mut self,
        lease: &McpLease,
        preview: &str,
        truncated: bool,
        clock: impl FnOnce() -> i64,
    ) -> Result<()> {
        if !lease.arguments.matches(preview, truncated) {
            return Err(Error::Invalid(
                "MCP output does not match the pinned preview".into(),
            ));
        }
        let output = Payload::from_iter([
            ("preview".into(), preview.into()),
            ("truncated".into(), truncated.into()),
        ]);
        let tx = self.write()?;
        let now = clock();
        check_lease(&tx, lease, now)?;
        finish_step(&tx, lease.run_id, &lease.node_id, &output, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn check_workflow_mcp_lease(&self, lease: &McpLease, now: i64) -> Result<()> {
        check_lease(&self.connection, lease, now)
    }

    pub fn fail_workflow_mcp(
        &mut self,
        lease: &McpLease,
        failure: McpFailure,
        clock: impl FnOnce() -> i64,
    ) -> Result<()> {
        let code = match failure {
            McpFailure::Timeout => "mcp_timeout",
            McpFailure::Failed => "mcp_failed",
        };
        let tx = self.write()?;
        let now = clock();
        check_lease(&tx, lease, now)?;
        terminal_failure(&tx, lease.run_id, &lease.node_id, code, now)?;
        tx.commit()?;
        Ok(())
    }
}

fn check_lease(tx: &Connection, lease: &McpLease, now: i64) -> Result<()> {
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM steps AS step JOIN workflow_mcp_steps AS gate USING(run_id,node_id)
         JOIN workflow_mcp_approvals AS receipt USING(run_id,node_id,generation)
         JOIN runs AS run ON run.id=step.run_id
         WHERE step.run_id=?1 AND step.node_id=?2 AND step.epoch=?3 AND step.worker=?4
         AND step.state='leased' AND run.state='running' AND receipt.consumed_ms<=?5
         AND ?5<step.deadline_ms)",
        params![lease.run_id, lease.node_id, lease.epoch, lease.worker, now],
        |r| r.get(0),
    )?;
    if !active {
        return Err(Error::StaleLease);
    }
    Ok(())
}

pub(crate) fn sweep(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let expired = {
        let mut select = tx.prepare(
            "SELECT step.run_id,step.node_id,step.state FROM steps AS step
             JOIN workflow_mcp_steps AS gate USING(run_id,node_id)
             WHERE (step.state='leased' AND step.deadline_ms<=?1)
                OR (step.state IN ('awaiting_approval','approved') AND gate.wait_deadline_ms<=?1)
             ORDER BY step.run_id,step.node_id",
        )?;
        select
            .query_map([now], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (run, node, state) in expired {
        let code = if state == "leased" {
            "mcp_outcome_unknown"
        } else {
            "mcp_approval_wait_expired"
        };
        terminal_failure(tx, run, &node, code, now)?;
    }
    let mut update = tx.prepare(
        "UPDATE steps SET state='awaiting_approval'
         WHERE state='approved' AND EXISTS(
            SELECT 1 FROM workflow_mcp_steps AS gate JOIN workflow_mcp_approvals AS receipt USING(run_id,node_id,generation)
            WHERE gate.run_id=steps.run_id AND gate.node_id=steps.node_id AND receipt.expires_ms<=?1)
         RETURNING run_id,node_id",
    )?;
    let expired_receipts = update
        .query_map([now], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (run, node) in expired_receipts {
        event(tx, run, Some(&node), "step.mcp_approval_expired", now)?;
    }
    Ok(())
}
