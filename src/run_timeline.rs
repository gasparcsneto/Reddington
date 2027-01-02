//! Chronological, secret-safe execution timelines for visual replay.
use crate::model::{Payload, Result, RunView};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionEvents, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_pin::is_pinned;
use crate::workflow_resilience::redact_summary;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

const MAX_PREVIEW_CHARS: usize = 1_200;
const MAX_EVENTS: u32 = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelineStep {
    pub step_index: usize,
    pub node_id: String,
    pub node_kind: String,
    pub status: String,
    pub duration_ms: i64,
    pub pinned: bool,
    /// The node was deactivated: the step handed on what it received.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deactivated: bool,
    /// Outside the requested scope or restored from a checkpoint.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_run: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restored: bool,
    pub retries: u32,
    pub input_preview: Value,
    pub output_preview: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_lineage: Option<crate::workflow_items::LineagePreview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crew_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_output: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routed_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub results: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_valid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation_errors: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flagged: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub violations: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunTimeline {
    pub run_id: i64,
    pub workflow_id: String,
    pub revision: i64,
    pub state: String,
    pub steps: Vec<TimelineStep>,
}

impl SqliteStore {
    pub fn run_timeline(&self, run_id: i64) -> Result<RunTimeline> {
        self.run_timeline_in_workspace(run_id, None)
    }

    pub fn run_timeline_in_workspace(
        &self,
        run_id: i64,
        workspace: Option<&str>,
    ) -> Result<RunTimeline> {
        let view = self.run_in_workspace(run_id, workspace)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let events = load_events(self, run_id)?;
        let mut steps = Vec::new();
        for step in &view.steps {
            let node = workflow.node(&step.node_id);
            let kind = node
                .map(|item| kind_name(item.kind))
                .unwrap_or_else(|| "unknown".into());
            let telemetry = self
                .connection
                .query_row(
                    "SELECT status, retry_count, duration_ms, started_ms, finished_ms, error_summary,
                            prompt_tokens, completion_tokens, estimated_cost_usd
                     FROM workflow_node_telemetry WHERE run_id=?1 AND node_id=?2",
                    rusqlite::params![run_id, step.node_id],
                    |row| {
                        Ok(TelemetryRow {
                            status: row.get(0)?,
                            retries: row.get(1)?,
                            duration_ms: row.get(2)?,
                            started_ms: row.get(3)?,
                            finished_ms: row.get(4)?,
                            error_summary: row.get(5)?,
                            prompt_tokens: row.get::<_, i64>(6).unwrap_or(0),
                            completion_tokens: row.get::<_, i64>(7).unwrap_or(0),
                            estimated_cost_usd: row.get::<_, f64>(8).unwrap_or(0.0),
                        })
                    },
                )
                .optional()?;
            let (started_at, completed_at) =
                timestamps(&events, &step.node_id, telemetry.as_ref(), &view);
            let pinned = node.is_some_and(is_pinned)
                || step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("pinned"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            let duration_ms = if pinned {
                0
            } else {
                telemetry
                    .as_ref()
                    .map(|item| item.duration_ms)
                    .or_else(|| match (started_at, completed_at) {
                        (Some(start), Some(end)) => Some(end.saturating_sub(start).max(0)),
                        _ => None,
                    })
                    .unwrap_or(0)
            };
            let retries = telemetry
                .as_ref()
                .map(|item| item.retries)
                .unwrap_or_else(|| step.attempt.saturating_sub(1));
            let status = telemetry
                .as_ref()
                .map(|item| item.status.clone())
                .unwrap_or_else(|| map_status(&step.state));
            let error = step
                .failure
                .as_deref()
                .map(redact_summary)
                .or_else(|| {
                    telemetry
                        .as_ref()
                        .and_then(|item| item.error_summary.clone())
                })
                .filter(|value| !value.is_empty());
            let input = reconstruct_input(&view, &workflow, &step.node_id);
            steps.push(TimelineStep {
                step_index: 0,
                node_id: step.node_id.clone(),
                node_kind: kind,
                status,
                duration_ms,
                pinned,
                deactivated: events.iter().any(|event| {
                    event.kind == "step.deactivated"
                        && event.node_id.as_deref() == Some(step.node_id.as_str())
                }),
                not_run: step.not_run,
                restored: step.restored,
                retries,
                input_preview: preview_payload(&input),
                output_preview: step
                    .output
                    .as_ref()
                    .map(preview_payload)
                    .unwrap_or(Value::Null),
                item_lineage: if workflow.item_mode {
                    step.output
                        .as_ref()
                        .and_then(crate::workflow_items::lineage_preview)
                } else {
                    None
                },
                error,
                started_at,
                completed_at,
                transcript: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("transcript").map(redact_transcript)),
                crew_mode: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("mode"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                final_output: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("final_output").map(redact_value)),
                attempts: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("attempts").map(redact_value)),
                routed_to: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("routed_to"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                strategy: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("strategy"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                results: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("results").map(redact_value)),
                schema_valid: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("schema_valid"))
                    .and_then(Value::as_bool),
                validation_errors: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("validation_errors").map(redact_value)),
                prompt_tokens: telemetry
                    .as_ref()
                    .map(|item| item.prompt_tokens as u64)
                    .or_else(|| {
                        step.output.as_ref().map(|payload| {
                            crate::studio_budget::tokens_from_value(&Value::Object(payload.clone()))
                                .0
                        })
                    }),
                completion_tokens: telemetry
                    .as_ref()
                    .map(|item| item.completion_tokens as u64)
                    .or_else(|| {
                        step.output.as_ref().map(|payload| {
                            crate::studio_budget::tokens_from_value(&Value::Object(payload.clone()))
                                .1
                        })
                    }),
                estimated_cost_usd: telemetry.as_ref().map(|item| item.estimated_cost_usd),
                flagged: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("flagged"))
                    .and_then(Value::as_bool),
                violations: step
                    .output
                    .as_ref()
                    .and_then(|payload| payload.get("violations").map(redact_value)),
            });
        }
        steps.sort_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then(left.completed_at.cmp(&right.completed_at))
                .then(left.node_id.cmp(&right.node_id))
        });
        for (index, step) in steps.iter_mut().enumerate() {
            step.step_index = index;
        }
        Ok(RunTimeline {
            run_id: view.id,
            workflow_id: view.workflow_id,
            revision: view.revision,
            state: view.state,
            steps,
        })
    }
}

fn load_events(store: &SqliteStore, run_id: i64) -> Result<Vec<crate::model::Event>> {
    let mut events = Vec::new();
    let mut after = 0;
    loop {
        let batch = ExecutionEvents::events(store, run_id, after, MAX_EVENTS)?;
        if batch.is_empty() {
            break;
        }
        after = batch.last().map(|event| event.sequence).unwrap_or(after);
        let done = batch.len() < MAX_EVENTS as usize;
        events.extend(batch);
        if done {
            break;
        }
    }
    Ok(events)
}

struct TelemetryRow {
    status: String,
    retries: u32,
    duration_ms: i64,
    started_ms: Option<i64>,
    finished_ms: Option<i64>,
    error_summary: Option<String>,
    prompt_tokens: i64,
    completion_tokens: i64,
    estimated_cost_usd: f64,
}

fn timestamps(
    events: &[crate::model::Event],
    node_id: &str,
    telemetry: Option<&TelemetryRow>,
    view: &RunView,
) -> (Option<i64>, Option<i64>) {
    let started = telemetry.and_then(|item| item.started_ms).or_else(|| {
        events
            .iter()
            .find(|event| {
                event.node_id.as_deref() == Some(node_id)
                    && matches!(
                        event.kind.as_str(),
                        "step.claimed"
                            | "step.planned"
                            | "step.pinned"
                            | "step.deactivated"
                            | "step.not_run"
                            | "run.started"
                    )
            })
            .map(|event| event.time_ms)
    });
    let completed = telemetry.and_then(|item| item.finished_ms).or_else(|| {
        events
            .iter()
            .rev()
            .find(|event| {
                event.node_id.as_deref() == Some(node_id)
                    && matches!(
                        event.kind.as_str(),
                        "step.succeeded"
                            | "step.dead_letter"
                            | "step.continued"
                            | "step.error_routed"
                            | "step.pinned"
                            | "step.planned"
                    )
            })
            .map(|event| event.time_ms)
    });
    (
        started.or(Some(view.created_ms)),
        completed.or(view.finished_ms),
    )
}

fn reconstruct_input(view: &RunView, workflow: &crate::model::Workflow, node_id: &str) -> Payload {
    if workflow.root().is_some_and(|root| root.id == node_id) {
        return view.input.clone();
    }
    let parents: Vec<&str> = workflow
        .edges
        .iter()
        .filter(|edge| edge.to == node_id)
        .map(|edge| edge.from.as_str())
        .collect();
    for parent in parents {
        if let Some(step) = view.steps.iter().find(|step| step.node_id == parent)
            && let Some(output) = &step.output
        {
            return output.clone();
        }
    }
    view.input.clone()
}

fn preview_payload(payload: &Payload) -> Value {
    redact_value(&Value::Object(payload.clone()))
}

fn redact_transcript(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(redact_turn).collect()),
        other => redact_value(other),
    }
}

fn redact_turn(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                if secret_key(key) {
                    out.insert(key.clone(), Value::String("[redacted]".into()));
                } else if let Value::String(text) = item {
                    if contains_secret_material(text) {
                        out.insert(key.clone(), Value::String("[redacted]".into()));
                    } else {
                        out.insert(
                            key.clone(),
                            Value::String(text.chars().take(MAX_PREVIEW_CHARS).collect()),
                        );
                    }
                } else {
                    out.insert(key.clone(), item.clone());
                }
            }
            Value::Object(out)
        }
        other => redact_value(other),
    }
}

fn redact_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                if secret_key(key) {
                    out.insert(key.clone(), Value::String("[redacted]".into()));
                } else {
                    out.insert(key.clone(), redact_value(item));
                }
            }
            truncate_preview(Value::Object(out))
        }
        Value::Array(items) => {
            truncate_preview(Value::Array(items.iter().map(redact_value).collect()))
        }
        Value::String(text) => {
            if contains_secret_material(text) {
                Value::String("[redacted]".into())
            } else {
                Value::String(text.chars().take(MAX_PREVIEW_CHARS).collect())
            }
        }
        other => other.clone(),
    }
}

fn truncate_preview(value: Value) -> Value {
    let encoded = serde_json::to_string(&value).unwrap_or_default();
    if encoded.len() <= MAX_PREVIEW_CHARS {
        value
    } else {
        Value::String(format!(
            "{}…",
            encoded.chars().take(MAX_PREVIEW_CHARS).collect::<String>()
        ))
    }
}

fn secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("password")
        || lowered.contains("api_key")
        || lowered.contains("authorization")
        || lowered == "apikey"
}

fn map_status(state: &str) -> String {
    match state {
        "succeeded" => "ok".into(),
        "failed" | "dead_letter" => "error".into(),
        other => other.into(),
    }
}

fn kind_name(kind: crate::model::NodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}
