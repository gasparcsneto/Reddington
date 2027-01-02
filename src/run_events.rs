//! Structured live run events with secret redaction for Studio SSE streams.
use crate::approvals_inbox::{action_preview, redact_preview};
use crate::model::{Error, Event, Result};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionEvents, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::params;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LiveRunEvent {
    pub sequence: i64,
    #[serde(rename = "type")]
    pub event_type: String,
    pub kind: String,
    pub run_id: i64,
    pub workflow_id: String,
    pub workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_kind: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_preview: Option<String>,
    pub time_ms: i64,
    pub redacted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// For a scheduled retry: when the step is due again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
}

pub fn live_type(kind: &str) -> &'static str {
    match kind {
        "run.queued" | "run.started" | "run.replayed" => "run_started",
        "step.claimed" | "step.crew_handoff" => "node_started",
        "step.retry_scheduled" => "node_retried",
        "step.approval_required" | "step.waiting_human" => "approval_required",
        "step.permission_approved"
        | "step.permission_denied"
        | "step.approval_resolved"
        | "step.mcp_approved"
        | "step.human_responded" => "approval_resolved",
        "step.succeeded" | "step.planned" | "step.continued" | "step.error_routed"
        | "step.skipped" | "step.pinned" | "step.deactivated" => "node_completed",
        // Outside what the run was asked for: nothing ran at this node.
        "step.not_run" => "node_not_run",
        "step.dead_letter" => "node_failed",
        "run.succeeded" | "run.dead_letter" | "run.cancelled" => "run_completed",
        _ => "run_event",
    }
}

pub fn live_status(kind: &str) -> &'static str {
    match live_type(kind) {
        "run_started" => "running",
        "node_started" => "running",
        "node_retried" => "retried",
        "approval_required" => "awaiting_approval",
        "approval_resolved" => "approved",
        "node_completed" => "ok",
        "node_not_run" => "not_run",
        "node_failed" => "error",
        "run_completed" => "completed",
        _ => "running",
    }
}

pub fn redact_event_text(value: &str) -> (String, bool) {
    if contains_secret_material(value)
        || value.to_ascii_lowercase().contains("api_key=")
        || value.contains("Bearer ")
        || value.to_ascii_lowercase().contains("authorization:")
    {
        ("[redacted]".into(), true)
    } else {
        (value.to_owned(), false)
    }
}

fn node_kind_name(kind: crate::model::NodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

impl SqliteStore {
    pub fn events_after(&self, after: i64, limit: u32) -> Result<Vec<Event>> {
        let mut statement = self.connection.prepare(
            "SELECT sequence,run_id,node_id,kind,time_ms,worker,approval_generation,operator,branch,decision,wake_ms,batch_first,batch_next FROM events
             WHERE sequence>?1 ORDER BY sequence LIMIT ?2",
        )?;
        let mut rows = statement.query(params![after, limit.clamp(1, 200)])?;
        let mut events = Vec::new();
        while let Some(r) = rows.next()? {
            events.push(Event {
                sequence: r.get(0)?,
                run_id: r.get(1)?,
                node_id: r.get(2)?,
                kind: r.get(3)?,
                time_ms: r.get(4)?,
                worker: r.get(5)?,
                approval_generation: r.get(6)?,
                operator: r.get(7)?,
                branch: crate::workflow_conditions::Port::from_checkpoint(r.get(8)?)?,
                decision: r.get(9)?,
                wake_ms: r.get(10)?,
                batch_first: r.get(11)?,
                batch_next: r.get(12)?,
            });
        }
        Ok(events)
    }

    pub fn run_event_state(&self, run: i64) -> Result<String> {
        use rusqlite::OptionalExtension;
        self.connection
            .query_row("SELECT state FROM runs WHERE id=?1", [run], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn run_events_in_workspace(
        &self,
        run: i64,
        after: i64,
        workspace: &str,
    ) -> Result<Vec<Event>> {
        let tx = self.connection.unchecked_transaction()?;
        crate::run_history_ops::require_run_diagnostics_scope(&tx, run, workspace)?;
        self.events(run, after, 200)
    }

    /// Sequences are global; a cursor from another run is not resumable.
    pub fn has_run_event_cursor(&self, run_id: i64, sequence: i64) -> Result<bool> {
        Ok(self
            .connection
            .prepare_cached("SELECT 1 FROM events WHERE sequence=?1 AND run_id=?2")?
            .exists(params![sequence, run_id])?)
    }

    pub fn live_run_events(
        &self,
        run_id: i64,
        after: i64,
        limit: u32,
    ) -> Result<Vec<LiveRunEvent>> {
        let events = self.events(run_id, after, limit)?;
        events
            .into_iter()
            .map(|event| self.structure_event(event))
            .collect()
    }

    pub fn live_workspace_events(
        &self,
        workspace_id: Option<&str>,
        after: i64,
        limit: u32,
    ) -> Result<Vec<LiveRunEvent>> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(
            "SELECT e.sequence,e.run_id,e.node_id,e.kind,e.time_ms,e.worker,e.approval_generation,e.operator,e.branch,e.decision,e.wake_ms,e.batch_first,e.batch_next
             FROM events e
             JOIN runs r ON r.id = e.run_id
             JOIN workflows w ON w.id = r.workflow_id
             WHERE e.sequence>?1 AND COALESCE(w.workspace_id, 'default')=?2
             ORDER BY e.sequence LIMIT ?3",
        )?;
        let mut rows = statement.query(params![after, workspace_id, limit.clamp(1, 200)])?;
        let mut events = Vec::new();
        while let Some(r) = rows.next()? {
            events.push(Event {
                sequence: r.get(0)?,
                run_id: r.get(1)?,
                node_id: r.get(2)?,
                kind: r.get(3)?,
                time_ms: r.get(4)?,
                worker: r.get(5)?,
                approval_generation: r.get(6)?,
                operator: r.get(7)?,
                branch: crate::workflow_conditions::Port::from_checkpoint(r.get(8)?)?,
                decision: r.get(9)?,
                wake_ms: r.get(10)?,
                batch_first: r.get(11)?,
                batch_next: r.get(12)?,
            });
        }
        events
            .into_iter()
            .map(|event| self.structure_event(event))
            .collect()
    }

    pub fn structure_event(&self, event: Event) -> Result<LiveRunEvent> {
        let view = crate::ports::ExecutionQueue::run(self, event.run_id)?;
        let workspace_id = self.workflow_workspace_id(&view.workflow_id)?;
        let revision = WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?;
        let node = event
            .node_id
            .as_deref()
            .and_then(|id| revision.workflow.node(id));
        let (kind, kind_redacted) = redact_event_text(&event.kind);
        let node_id = event.node_id.as_ref().map(|id| redact_event_text(id).0);
        let preview = if event.kind == "step.crew_handoff"
            || event.kind == "step.router_attempt"
            || event.kind == "step.loop_item"
        {
            event.decision.as_deref().map(redact_preview)
        } else {
            node.map(action_preview).map(|text| redact_preview(&text))
        };
        let preview_redacted = preview.as_deref() == Some("[redacted]");
        let (provider_id, model_class, permission_mode) = if let Some(node) = node {
            let mode = crate::permission::effective_mode(&revision.workflow, node);
            let provider = node
                .model
                .as_ref()
                .map(|binding| binding.provider_id.clone())
                .or_else(|| {
                    node.agent
                        .as_ref()
                        .and_then(|binding| binding.provider_id.clone())
                });
            let class = provider.as_ref().and_then(|id| {
                self.model_provider(id)
                    .ok()
                    .map(|provider| match provider.classification {
                        crate::model_providers::Classification::Standard => "standard".into(),
                        crate::model_providers::Classification::Abliterated => "abliterated".into(),
                    })
            });
            (provider, class, Some(mode.as_str().to_owned()))
        } else {
            (
                None,
                None,
                revision
                    .workflow
                    .permission_mode
                    .map(|mode| mode.as_str().to_owned()),
            )
        };
        let mut status = live_status(&event.kind).to_owned();
        if event.kind == "step.permission_denied" {
            status = "error".into();
        }
        let pinned =
            node.is_some_and(crate::workflow_pin::is_pinned) || event.kind == "step.pinned";
        let payload = LiveRunEvent {
            sequence: event.sequence,
            event_type: live_type(&event.kind).into(),
            kind,
            run_id: event.run_id,
            workflow_id: view.workflow_id,
            workspace_id,
            node_id,
            node_kind: node.map(|node| node_kind_name(node.kind)),
            status,
            permission_mode,
            provider_id,
            model_class,
            action_preview: preview,
            time_ms: event.time_ms,
            redacted: kind_redacted || preview_redacted,
            pinned,
            duration_ms: pinned.then_some(0),
            wake_ms: event
                .wake_ms
                .filter(|_| event.kind == "step.retry_scheduled"),
        };
        let encoded =
            serde_json::to_string(&payload).map_err(|error| Error::Storage(error.to_string()))?;
        if contains_secret_material(&encoded) {
            return Ok(LiveRunEvent {
                action_preview: Some("[redacted]".into()),
                redacted: true,
                ..payload
            });
        }
        Ok(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_runtime_kinds_onto_live_event_types() {
        assert_eq!(live_type("run.started"), "run_started");
        assert_eq!(live_type("step.claimed"), "node_started");
        assert_eq!(live_type("step.retry_scheduled"), "node_retried");
        assert_eq!(live_type("step.approval_required"), "approval_required");
        assert_eq!(live_type("step.permission_approved"), "approval_resolved");
        assert_eq!(live_type("step.succeeded"), "node_completed");
        assert_eq!(live_type("step.dead_letter"), "node_failed");
        // A step outside what the run was asked for is not shown as run.
        assert_eq!(live_type("step.not_run"), "node_not_run");
        assert_eq!(live_status("step.not_run"), "not_run");
        assert_eq!(live_type("run.succeeded"), "run_completed");
        assert_eq!(live_status("step.approval_required"), "awaiting_approval");
    }

    #[test]
    fn redacts_secret_material_from_live_event_text() {
        let (text, redacted) = redact_event_text("token sk-live-secret");
        assert_eq!(text, "[redacted]");
        assert!(redacted);
        let (safe, flag) = redact_event_text("memory write studio/note");
        assert_eq!(safe, "memory write studio/note");
        assert!(!flag);
    }
}
