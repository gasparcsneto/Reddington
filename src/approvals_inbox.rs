//! Persistent approvals inbox over workflow permission gates.
use crate::model::{Error, NodeKind, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::permission::{ActionClass, PermissionMode};
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, event, revision, terminal_failure};
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

const MAX_NOTE: usize = 512;
const MAX_PREVIEW: usize = 240;
const MAX_PAGE: u32 = 100;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecision {
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalQuery {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ApprovalInboxItem {
    pub run_id: i64,
    pub workflow_id: String,
    pub workspace_id: String,
    pub node_id: String,
    pub node_kind: String,
    pub mode: PermissionMode,
    pub action_class: ActionClass,
    pub state: String,
    pub action_preview: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_class: Option<String>,
    pub permission_mode: PermissionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reviewer_note: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_at: Option<i64>,
}

fn parse_action_class(value: &str) -> Result<ActionClass> {
    match value {
        "safe" => Ok(ActionClass::Safe),
        "external" => Ok(ActionClass::External),
        "mutating" => Ok(ActionClass::Mutating),
        _ => Err(Error::Storage("invalid permission action class".into())),
    }
}

pub fn redact_preview(value: &str) -> String {
    let trimmed = value.trim();
    let redacted = if contains_secret_material(trimmed)
        || trimmed.to_ascii_lowercase().contains("api_key")
        || trimmed.contains("Bearer ")
    {
        "[redacted]".into()
    } else {
        trimmed.to_owned()
    };
    if redacted.len() <= MAX_PREVIEW {
        redacted
    } else {
        redacted.chars().take(MAX_PREVIEW).collect()
    }
}

pub fn action_preview(node: &crate::model::Node) -> String {
    let mut parts = vec![format!("{:?}", node.kind).to_ascii_lowercase()];
    if let Some(binding) = &node.model {
        parts.push(binding.provider_id.clone());
        if let Some(prompt) = &binding.prompt {
            parts.push(prompt.clone());
        }
    }
    if let Some(binding) = &node.agent {
        if let Some(profile) = &binding.profile_id {
            parts.push(profile.clone());
        }
        if let Some(provider) = &binding.provider_id {
            parts.push(provider.clone());
        }
        if let Some(prompt) = &binding.prompt {
            parts.push(prompt.clone());
        }
    }
    if let Some(binding) = &node.memory {
        parts.push(binding.operation.as_str().into());
        parts.push(binding.namespace.clone());
        if let Some(key) = &binding.key {
            parts.push(key.clone());
        }
    }
    if let Some(binding) = &node.mcp_tool {
        parts.push(binding.connector_id.clone());
    }
    if let Some(binding) = &node.http {
        parts.push(binding.method.as_str().into());
        parts.push(binding.url.clone());
        if let Some(name) = &binding.auth_env_var {
            parts.push(name.clone());
        }
    }
    if let Some(binding) = &node.transform {
        parts.push(binding.operation.as_str().into());
    }
    if let Some(binding) = &node.crew {
        parts.push(binding.mode.as_str().into());
        parts.push(format!("{} members", binding.members.len()));
        parts.push(binding.task_prompt.clone());
    }
    if let Some(id) = &node.agent_id {
        parts.push(id.clone());
    }
    // Each part is redacted on its own. A credential-shaped word in a prompt
    // hides that word, not the method, host and provider beside it; and the
    // name of an environment variable is a name, shown as it is.
    let preview = parts
        .iter()
        .map(|part| crate::workspace_knowledge::redact_secrets(part.trim()))
        .collect::<Vec<_>>()
        .join(" · ");
    preview.chars().take(MAX_PREVIEW).collect()
}

/// Closes the gates of a run that ended before anyone decided. Left open
/// they would stay in the inbox for ever, asking about a run that is over.
pub(crate) fn void_gates(tx: &rusqlite::Transaction<'_>, run_id: i64, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE workflow_permission_gates
         SET state='denied', resolved_ms=?2, reviewer_note='run ended before a decision'
         WHERE run_id=?1 AND state='awaiting_approval'",
        params![run_id, now],
    )?;
    Ok(())
}

/// Whether a gate's step still waits for its decision in a run that is open.
fn decision_pending(tx: &rusqlite::Transaction<'_>, run_id: i64, node_id: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM steps s JOIN runs r ON r.id=s.run_id
         WHERE s.run_id=?1 AND s.node_id=?2 AND s.state='awaiting_approval'
           AND r.state IN ('queued','running','waiting_human'))",
        params![run_id, node_id],
        |row| row.get(0),
    )?)
}

fn node_kind_name(kind: NodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn validate_note(note: &Option<String>) -> Result<Option<String>> {
    match note {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => {
            if !valid_text(value, MAX_NOTE, true) || contains_secret_material(value) {
                return Err(Error::Invalid("invalid reviewer note".into()));
            }
            Ok(Some(value.trim().to_owned()))
        }
    }
}

struct GateRow {
    run_id: i64,
    node_id: String,
    mode: String,
    action_class: String,
    state: String,
    approved_by: Option<String>,
    reviewer_note: Option<String>,
    approved_ms: Option<i64>,
    resolved_ms: Option<i64>,
    workflow_id: String,
    workspace_id: String,
    created_ms: i64,
}

fn read_gate_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<GateRow> {
    Ok(GateRow {
        run_id: row.get(0)?,
        node_id: row.get(1)?,
        mode: row.get(2)?,
        action_class: row.get(3)?,
        state: row.get(4)?,
        approved_by: row.get(5)?,
        reviewer_note: row.get(6)?,
        approved_ms: row.get(7)?,
        resolved_ms: row.get(8)?,
        workflow_id: row.get(9)?,
        workspace_id: row.get(10)?,
        created_ms: row.get(11)?,
    })
}

impl SqliteStore {
    fn approval_item(&self, row: GateRow) -> Result<ApprovalInboxItem> {
        // What is approved is what will run: the revision the run is pinned
        // to, not whatever the workflow was edited into since.
        let pinned: Option<i64> = self
            .connection
            .query_row("SELECT revision FROM runs WHERE id=?1", [row.run_id], |r| {
                r.get(0)
            })
            .optional()?;
        let revision = WorkflowStore::revision(self, &row.workflow_id, pinned)?;
        let node = revision.workflow.node(&row.node_id);
        let (provider_id, model_class) = node
            .map(|node| self.approval_route(&revision.workflow, node))
            .unwrap_or((None, None));
        Ok(ApprovalInboxItem {
            run_id: row.run_id,
            workflow_id: row.workflow_id,
            workspace_id: row.workspace_id,
            node_id: row.node_id.clone(),
            node_kind: node
                .map(|node| node_kind_name(node.kind))
                .unwrap_or_else(|| "unknown".into()),
            mode: PermissionMode::parse(&row.mode)?,
            action_class: parse_action_class(&row.action_class)?,
            state: row.state,
            action_preview: node
                .map(action_preview)
                .unwrap_or_else(|| redact_preview(&row.node_id)),
            provider_id,
            model_class,
            permission_mode: PermissionMode::parse(&row.mode)?,
            reviewer: row.approved_by,
            reviewer_note: row.reviewer_note.map(|note| redact_preview(&note)),
            created_at: row.created_ms,
            resolved_at: row.resolved_ms.or(row.approved_ms),
        })
    }

    fn approval_route(
        &self,
        workflow: &crate::model::Workflow,
        node: &crate::model::Node,
    ) -> (Option<String>, Option<String>) {
        if node.kind == NodeKind::Agent
            && let Ok(route) = self.resolve_agent_route(workflow, node)
        {
            let class = match route.classification {
                crate::model_providers::Classification::Standard => "standard",
                crate::model_providers::Classification::Abliterated => "abliterated",
            };
            return (Some(route.provider_id), Some(class.into()));
        }
        if let Some(binding) = &node.model {
            let class =
                self.model_provider(&binding.provider_id)
                    .ok()
                    .map(|provider| match provider.classification {
                        crate::model_providers::Classification::Standard => "standard".into(),
                        crate::model_providers::Classification::Abliterated => "abliterated".into(),
                    });
            return (Some(binding.provider_id.clone()), class);
        }
        if let Some(binding) = &node.agent
            && let Some(provider) = &binding.provider_id
        {
            return (Some(provider.clone()), None);
        }
        (None, None)
    }

    pub fn list_approvals(&self, query: &ApprovalQuery) -> Result<Vec<ApprovalInboxItem>> {
        let workspace_id = resolve_workspace_id(query.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        if let Some(state) = &query.state
            && !matches!(
                state.as_str(),
                "awaiting_approval" | "approved" | "denied" | "pending" | "recent"
            )
        {
            return Err(Error::Invalid("invalid approval state filter".into()));
        }
        let limit = query.limit.unwrap_or(50).clamp(1, MAX_PAGE);
        let mut statement = self.connection.prepare(
            "SELECT g.run_id, g.node_id, g.mode, g.action_class, g.state, g.approved_by,
                    g.reviewer_note, g.approved_ms, g.resolved_ms, r.workflow_id,
                    COALESCE(w.workspace_id, 'default'), r.created_ms
             FROM workflow_permission_gates g
             JOIN runs r ON r.id = g.run_id
             JOIN workflows w ON w.id = r.workflow_id
             WHERE COALESCE(w.workspace_id, 'default')=?1
             ORDER BY CASE g.state WHEN 'awaiting_approval' THEN 0 ELSE 1 END,
                      COALESCE(g.resolved_ms, g.approved_ms, r.created_ms) DESC, g.run_id DESC",
        )?;
        let rows = statement.query_map([&workspace_id], read_gate_row)?;
        let mut items = Vec::new();
        for row in rows {
            let row = row?;
            let pending = row.state == "awaiting_approval";
            match query.state.as_deref() {
                Some("pending" | "awaiting_approval") if !pending => continue,
                Some("recent") if pending => continue,
                Some("approved") if row.state != "approved" => continue,
                Some("denied") if row.state != "denied" => continue,
                _ => {}
            }
            items.push(self.approval_item(row)?);
            if items.len() as u32 >= limit {
                break;
            }
        }
        Ok(items)
    }

    pub fn approve_inbox_gate(
        &mut self,
        run_id: i64,
        node_id: &str,
        actor: &str,
        note: Option<String>,
        now: i64,
    ) -> Result<ApprovalInboxItem> {
        let note = validate_note(&note)?;
        {
            let tx = self.write()?;
            let waiting: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_permission_gates
                 WHERE run_id=?1 AND node_id=?2 AND state='awaiting_approval')",
                params![run_id, node_id],
                |row| row.get(0),
            )?;
            if waiting && !decision_pending(&tx, run_id, node_id)? {
                void_gates(&tx, run_id, now)?;
                tx.commit()?;
                return Err(Error::Conflict(
                    "the run ended before this approval; there is nothing left to approve".into(),
                ));
            }
        }
        self.approve_permission_gate(run_id, node_id, actor, now)?;
        if let Some(note) = note {
            self.connection.execute(
                "UPDATE workflow_permission_gates
                 SET reviewer_note=?3, resolved_ms=?4
                 WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id, note, now],
            )?;
        } else {
            self.connection.execute(
                "UPDATE workflow_permission_gates SET resolved_ms=?3 WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id, now],
            )?;
        }
        self.approval_by_target(run_id, node_id)
    }

    pub fn deny_permission_gate(
        &mut self,
        run_id: i64,
        node_id: &str,
        actor: &str,
        note: Option<String>,
        now: i64,
    ) -> Result<ApprovalInboxItem> {
        if !valid_id(node_id) || !valid_id(actor) {
            return Err(Error::Invalid("invalid approval target".into()));
        }
        let note = validate_note(&note)?;
        let tx = self.write()?;
        let state: String = tx
            .query_row(
                "SELECT state FROM workflow_permission_gates WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if state != "awaiting_approval" {
            return Err(Error::Conflict(
                "permission gate is not awaiting approval".into(),
            ));
        }
        if !decision_pending(&tx, run_id, node_id)? {
            // The run is over. Its gate is closed, and the run is left as it
            // ended: a finished run is not rewritten into a failed one.
            void_gates(&tx, run_id, now)?;
            tx.commit()?;
            return self.approval_by_target(run_id, node_id);
        }
        tx.execute(
            "UPDATE workflow_permission_gates
             SET state='denied', approved_by=?3, approved_ms=?4, reviewer_note=?5, resolved_ms=?4
             WHERE run_id=?1 AND node_id=?2",
            params![run_id, node_id, actor, now, note],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,operator) VALUES(?1,?2,'step.permission_denied',?3,?4)",
            params![run_id, node_id, now, actor],
        )?;
        let (workflow_id, revision_number): (String, i64) = tx.query_row(
            "SELECT workflow_id, revision FROM runs WHERE id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let workflow = revision(&tx, &workflow_id, Some(revision_number))?.workflow;
        let node = workflow
            .node(node_id)
            .cloned()
            .ok_or_else(|| Error::Storage("node not in revision".into()))?;
        let input = {
            let raw: String = tx.query_row(
                "SELECT COALESCE(
                    (SELECT output FROM steps WHERE run_id=?1 AND node_id=(
                        SELECT parent_id FROM steps WHERE run_id=?1 AND node_id=?2
                    ) AND state='succeeded'),
                    (SELECT input FROM runs WHERE id=?1)
                 )",
                params![run_id, node_id],
                |row| row.get(0),
            )?;
            crate::sqlite::decode(&raw)?
        };
        if !crate::workflow_resilience::settle_node_failure(
            &tx,
            &workflow,
            run_id,
            &node,
            &input,
            "approval_denied",
            now,
        )? {
            terminal_failure(&tx, run_id, node_id, "approval_denied", now)?;
        }
        event(&tx, run_id, Some(node_id), "step.approval_resolved", now)?;
        tx.commit()?;
        self.refresh_delegation_traces(run_id, now)?;
        self.approval_by_target(run_id, node_id)
    }

    fn approval_by_target(&self, run_id: i64, node_id: &str) -> Result<ApprovalInboxItem> {
        let row = self
            .connection
            .query_row(
                "SELECT g.run_id, g.node_id, g.mode, g.action_class, g.state, g.approved_by,
                        g.reviewer_note, g.approved_ms, g.resolved_ms, r.workflow_id,
                        COALESCE(w.workspace_id, 'default'), r.created_ms
                 FROM workflow_permission_gates g
                 JOIN runs r ON r.id = g.run_id
                 JOIN workflows w ON w.id = r.workflow_id
                 WHERE g.run_id=?1 AND g.node_id=?2",
                params![run_id, node_id],
                read_gate_row,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        self.approval_item(row)
    }
}
