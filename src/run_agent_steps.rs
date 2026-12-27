//! Secret-safe ReAct / tool-call traces for agent and crew workflow nodes.
use crate::agent_profiles::ResolvedRoute;
use crate::model::{Error, Node, Payload, Result, valid_id};
use crate::model_providers::contains_secret_material;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::workflow_crew::CrewTurn;
use crate::workflow_nodes::redact_value;
use crate::workflow_resilience::redact_summary;
use rusqlite::{Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 50;
const _: () = assert!(SCHEMA_VERSION > crate::studio_arena::SCHEMA_VERSION);

const MAX_SUMMARY_CHARS: usize = 800;
const MAX_STEPS: usize = 64;
const MAX_LIST: usize = 500;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS run_agent_steps (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    node_kind TEXT NOT NULL CHECK(node_kind IN ('agent','crew')),
    step_index INTEGER NOT NULL CHECK(step_index >= 0),
    step_type TEXT NOT NULL CHECK(step_type IN ('thought','tool_call','skill_call','mcp_call','handoff','final_answer','error')),
    actor_name TEXT NOT NULL,
    tool_name TEXT,
    input_summary_json TEXT NOT NULL,
    output_summary_json TEXT NOT NULL,
    provider_id TEXT,
    model_id TEXT,
    duration_ms INTEGER NOT NULL CHECK(duration_ms >= 0),
    status TEXT NOT NULL CHECK(status IN ('ok','error')),
    created_at INTEGER NOT NULL,
    UNIQUE(run_id, node_id, step_index)
);
CREATE INDEX IF NOT EXISTS run_agent_steps_run
    ON run_agent_steps(run_id, node_id, step_index);
CREATE INDEX IF NOT EXISTS run_agent_steps_workspace
    ON run_agent_steps(workspace_id, created_at DESC, id);
PRAGMA user_version=50;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AgentStep {
    pub id: String,
    pub workspace_id: String,
    pub run_id: i64,
    pub node_id: String,
    pub node_kind: String,
    pub step_index: i64,
    pub step_type: String,
    pub actor_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    pub input_summary_json: Value,
    pub output_summary_json: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub duration_ms: i64,
    pub status: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgentStepList {
    pub run_id: i64,
    pub steps: Vec<AgentStep>,
    pub total_steps: usize,
    pub total_duration_ms: i64,
}

#[derive(Clone, Debug)]
pub struct AgentStepDraft {
    pub step_type: String,
    pub actor_name: String,
    pub tool_name: Option<String>,
    pub input_summary: Value,
    pub output_summary: Value,
    pub provider_id: Option<String>,
    pub model_id: Option<String>,
    pub duration_ms: i64,
    pub status: String,
}

pub struct AgentNodeTrace<'a> {
    pub run_id: i64,
    pub node: &'a Node,
    pub route: &'a ResolvedRoute,
    pub prompt: &'a str,
    pub reply: &'a str,
    pub duration_ms: i64,
    pub status: &'a str,
    pub now: i64,
    /// Tools the agent really ran, in order.
    pub tool_calls: &'a [crate::agent_tools::Invocation],
}

pub struct CrewNodeTrace<'a> {
    pub run_id: i64,
    pub node: &'a Node,
    pub task: &'a str,
    pub transcript: &'a [CrewTurn],
    pub final_output: &'a str,
    pub duration_ms: i64,
    pub now: i64,
}

pub fn sanitize_summary(value: &Value) -> Value {
    let redacted = redact_value(value);
    clip_value(&redacted)
}

pub fn sanitize_text(value: &str) -> String {
    let redacted = redact_summary(value);
    if contains_secret_material(&redacted) {
        "[redacted]".into()
    } else {
        redacted.chars().take(MAX_SUMMARY_CHARS).collect()
    }
}

fn clip_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(sanitize_text(text)),
        Value::Array(items) => Value::Array(items.iter().take(24).map(clip_value).collect()),
        Value::Object(map) => {
            let mut clipped = serde_json::Map::new();
            for (key, item) in map.iter().take(24) {
                if secret_key(key) {
                    clipped.insert(key.clone(), json!("[redacted]"));
                } else {
                    clipped.insert(key.clone(), clip_value(item));
                }
            }
            Value::Object(clipped)
        }
        other => other.clone(),
    }
}

fn secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    contains_secret_material(key)
        || lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("password")
        || lowered.contains("authorization")
        || lowered.contains("api_key")
        || lowered.contains("apikey")
}

fn valid_step_type(value: &str) -> bool {
    matches!(
        value,
        "thought" | "tool_call" | "skill_call" | "mcp_call" | "handoff" | "final_answer" | "error"
    )
}

fn valid_node_kind(value: &str) -> bool {
    matches!(value, "agent" | "crew")
}

fn valid_status(value: &str) -> bool {
    matches!(value, "ok" | "error")
}

fn read_step(row: &Row<'_>) -> rusqlite::Result<AgentStep> {
    let input: String = row.get(9)?;
    let output: String = row.get(10)?;
    Ok(AgentStep {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        run_id: row.get(2)?,
        node_id: row.get(3)?,
        node_kind: row.get(4)?,
        step_index: row.get(5)?,
        step_type: row.get(6)?,
        actor_name: row.get(7)?,
        tool_name: row.get(8)?,
        input_summary_json: decode(&input).unwrap_or(Value::Null),
        output_summary_json: decode(&output).unwrap_or(Value::Null),
        provider_id: row.get(11)?,
        model_id: row.get(12)?,
        duration_ms: row.get(13)?,
        status: row.get(14)?,
        created_at: row.get(15)?,
    })
}

const STEP_SELECT: &str =
    "SELECT id, workspace_id, run_id, node_id, node_kind, step_index, step_type,
        actor_name, tool_name, input_summary_json, output_summary_json, provider_id, model_id,
        duration_ms, status, created_at
     FROM run_agent_steps";

impl SqliteStore {
    pub fn replace_agent_steps(
        &mut self,
        run_id: i64,
        node_id: &str,
        node_kind: &str,
        drafts: &[AgentStepDraft],
        now: i64,
    ) -> Result<Vec<AgentStep>> {
        if !valid_id(node_id) {
            return Err(Error::Invalid("invalid node id".into()));
        }
        if !valid_node_kind(node_kind) {
            return Err(Error::Invalid("invalid agent step node kind".into()));
        }
        if drafts.len() > MAX_STEPS {
            return Err(Error::Invalid("too many agent steps".into()));
        }
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let workspace_id = self.workflow_workspace_id(&view.workflow_id)?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM run_agent_steps WHERE run_id=?1 AND node_id=?2",
            params![run_id, node_id],
        )?;
        for (index, draft) in drafts.iter().enumerate() {
            if !valid_step_type(&draft.step_type) || !valid_status(&draft.status) {
                return Err(Error::Invalid("invalid agent step".into()));
            }
            let actor = sanitize_text(&draft.actor_name);
            if actor.is_empty() {
                return Err(Error::Invalid("agent step actor is required".into()));
            }
            let tool_name = draft
                .tool_name
                .as_deref()
                .map(sanitize_text)
                .filter(|value| !value.is_empty());
            let input = encode(&sanitize_summary(&draft.input_summary))?;
            let output = encode(&sanitize_summary(&draft.output_summary))?;
            if contains_secret_material(&input) || contains_secret_material(&output) {
                return Err(Error::Invalid(
                    "agent step summaries cannot include secret material".into(),
                ));
            }
            let id = format!("ras-{run_id}-{node_id}-{index}");
            tx.execute(
                "INSERT INTO run_agent_steps(
                    id, workspace_id, run_id, node_id, node_kind, step_index, step_type,
                    actor_name, tool_name, input_summary_json, output_summary_json,
                    provider_id, model_id, duration_ms, status, created_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                params![
                    id,
                    workspace_id,
                    run_id,
                    node_id,
                    node_kind,
                    index as i64,
                    draft.step_type,
                    actor,
                    tool_name,
                    input,
                    output,
                    draft.provider_id,
                    draft.model_id,
                    draft.duration_ms.max(0),
                    draft.status,
                    now
                ],
            )?;
        }
        tx.commit()?;
        self.list_agent_steps(run_id, Some(node_id))
            .map(|list| list.steps)
    }

    pub fn list_agent_steps(&self, run_id: i64, node_id: Option<&str>) -> Result<AgentStepList> {
        let _ = crate::ports::ExecutionQueue::run(self, run_id)?;
        if let Some(node_id) = node_id
            && !valid_id(node_id)
        {
            return Err(Error::Invalid("invalid node id".into()));
        }
        let mut statement = if node_id.is_some() {
            self.connection.prepare(&format!(
                "{STEP_SELECT} WHERE run_id=?1 AND node_id=?2 ORDER BY node_id, step_index, created_at LIMIT {MAX_LIST}"
            ))?
        } else {
            self.connection.prepare(&format!(
                "{STEP_SELECT} WHERE run_id=?1 ORDER BY node_id, step_index, created_at LIMIT {MAX_LIST}"
            ))?
        };
        let steps = if let Some(node_id) = node_id {
            statement
                .query_map(params![run_id, node_id], read_step)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            statement
                .query_map(params![run_id], read_step)?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let total_duration_ms = steps.iter().map(|step| step.duration_ms).sum();
        Ok(AgentStepList {
            run_id,
            total_steps: steps.len(),
            total_duration_ms,
            steps,
        })
    }

    pub fn record_agent_node_steps(&mut self, trace: AgentNodeTrace<'_>) -> Result<Vec<AgentStep>> {
        let AgentNodeTrace {
            run_id,
            node,
            route,
            prompt,
            reply,
            duration_ms,
            status,
            now,
            tool_calls,
        } = trace;
        let mut drafts = Vec::new();
        drafts.push(AgentStepDraft {
            step_type: "thought".into(),
            actor_name: route.agent_name.clone(),
            tool_name: None,
            input_summary: json!({
                "prompt": sanitize_text(prompt),
                "harness": route.harness,
            }),
            output_summary: json!({
                "plan": format!("Route {} via {}", route.agent_name, route.provider_id),
            }),
            provider_id: Some(route.provider_id.clone()),
            model_id: Some(route.model_id.clone()),
            duration_ms: 0,
            status: "ok".into(),
        });
        for skill in &route.skill_ids {
            drafts.push(AgentStepDraft {
                step_type: "skill_call".into(),
                actor_name: route.agent_name.clone(),
                tool_name: Some(skill.clone()),
                input_summary: json!({ "skill_id": skill }),
                output_summary: json!({ "applied": true }),
                provider_id: Some(route.provider_id.clone()),
                model_id: Some(route.model_id.clone()),
                duration_ms: 0,
                status: "ok".into(),
            });
        }
        for call in tool_calls {
            drafts.push(AgentStepDraft {
                step_type: if call.tool.starts_with("mcp_") {
                    "mcp_call".into()
                } else {
                    "tool_call".into()
                },
                actor_name: route.agent_name.clone(),
                tool_name: Some(call.tool.clone()),
                input_summary: json!({ "tool": call.tool, "arguments": sanitize_summary(&call.arguments) }),
                // A call that was turned down before it ran did not run.
                output_summary: json!({
                    "invoked": !call.refused,
                    "ok": call.ok,
                    "result": sanitize_summary(&call.result),
                }),
                provider_id: Some(route.provider_id.clone()),
                model_id: Some(route.model_id.clone()),
                duration_ms: call.duration_ms,
                status: if call.ok { "ok" } else { "error" }.into(),
            });
        }
        if let Some(profile_id) = route.agent_id.as_deref()
            && let Ok(profile) = self.agent_profile(profile_id)
        {
            for tool in profile.allowed_tools {
                if drafts
                    .iter()
                    .any(|draft| draft.tool_name.as_deref() == Some(tool.as_str()))
                {
                    continue;
                }
                let step_type = if tool.contains("mcp") {
                    "mcp_call"
                } else {
                    "tool_call"
                };
                drafts.push(AgentStepDraft {
                    step_type: step_type.into(),
                    actor_name: route.agent_name.clone(),
                    tool_name: Some(tool.clone()),
                    input_summary: json!({ "tool": tool, "mode": "allowed" }),
                    output_summary: json!({ "invoked": false, "reason": "listed for the agent run" }),
                    provider_id: Some(route.provider_id.clone()),
                    model_id: Some(route.model_id.clone()),
                    duration_ms: 0,
                    status: "ok".into(),
                });
            }
        }
        if let Some(binding) = node.agent.as_ref()
            && let Some(tools) = binding.allowed_tools.as_ref()
        {
            for tool in tools {
                if drafts
                    .iter()
                    .any(|draft| draft.tool_name.as_deref() == Some(tool.as_str()))
                {
                    continue;
                }
                let step_type = if tool.contains("mcp") {
                    "mcp_call"
                } else {
                    "tool_call"
                };
                drafts.push(AgentStepDraft {
                    step_type: step_type.into(),
                    actor_name: route.agent_name.clone(),
                    tool_name: Some(tool.clone()),
                    input_summary: json!({ "tool": tool, "mode": "allowed" }),
                    output_summary: json!({ "invoked": false, "reason": "listed for the agent run" }),
                    provider_id: Some(route.provider_id.clone()),
                    model_id: Some(route.model_id.clone()),
                    duration_ms: 0,
                    status: "ok".into(),
                });
            }
        }
        let final_status = if status == "error" { "error" } else { "ok" };
        drafts.push(AgentStepDraft {
            step_type: if final_status == "error" {
                "error".into()
            } else {
                "final_answer".into()
            },
            actor_name: route.agent_name.clone(),
            tool_name: None,
            input_summary: json!({ "prompt": sanitize_text(prompt) }),
            output_summary: if final_status == "error" {
                json!({ "error": sanitize_text(reply) })
            } else {
                json!({ "reply": sanitize_text(reply) })
            },
            provider_id: Some(route.provider_id.clone()),
            model_id: Some(route.model_id.clone()),
            duration_ms,
            status: final_status.into(),
        });
        self.replace_agent_steps(run_id, &node.id, "agent", &drafts, now)
    }

    pub fn record_crew_node_steps(&mut self, trace: CrewNodeTrace<'_>) -> Result<Vec<AgentStep>> {
        let CrewNodeTrace {
            run_id,
            node,
            task,
            transcript,
            final_output,
            duration_ms,
            now,
        } = trace;
        let binding = node
            .crew
            .as_ref()
            .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?;
        let mut drafts = Vec::new();
        drafts.push(AgentStepDraft {
            step_type: "thought".into(),
            actor_name: node.id.clone(),
            tool_name: None,
            input_summary: json!({
                "mode": binding.mode.as_str(),
                "task": sanitize_text(task),
                "members": binding.members.iter().map(|member| member.name.clone()).collect::<Vec<_>>(),
            }),
            output_summary: json!({ "plan": format!("Run {} crew", binding.mode.as_str()) }),
            provider_id: None,
            model_id: None,
            duration_ms: 0,
            status: "ok".into(),
        });
        for turn in transcript {
            if let Some(member) = binding
                .members
                .iter()
                .find(|member| member.id == turn.member_id)
                && let Some(skill_id) = member.skill_id.as_deref()
            {
                drafts.push(AgentStepDraft {
                    step_type: "skill_call".into(),
                    actor_name: turn.name.clone(),
                    tool_name: Some(skill_id.to_owned()),
                    input_summary: json!({ "skill_id": skill_id, "member_id": turn.member_id }),
                    output_summary: json!({ "applied": true }),
                    provider_id: Some(turn.provider_id.clone()),
                    model_id: None,
                    duration_ms: 0,
                    status: "ok".into(),
                });
            }
            let step_type = if turn.to == "output" {
                "final_answer"
            } else {
                "handoff"
            };
            drafts.push(AgentStepDraft {
                step_type: step_type.into(),
                actor_name: turn.name.clone(),
                tool_name: None,
                input_summary: json!({
                    "from": turn.from,
                    "to": turn.to,
                    "round": turn.round,
                    "role": turn.role,
                }),
                output_summary: json!({ "content": sanitize_text(&turn.content) }),
                provider_id: Some(turn.provider_id.clone()),
                model_id: None,
                duration_ms: 0,
                status: if turn.status == "error" {
                    "error".into()
                } else {
                    "ok".into()
                },
            });
        }
        if drafts
            .last()
            .is_none_or(|draft| draft.step_type != "final_answer")
        {
            drafts.push(AgentStepDraft {
                step_type: "final_answer".into(),
                actor_name: node.id.clone(),
                tool_name: None,
                input_summary: json!({ "handoffs": transcript.len() }),
                output_summary: json!({ "final_output": sanitize_text(final_output) }),
                provider_id: None,
                model_id: None,
                duration_ms,
                status: "ok".into(),
            });
        } else if let Some(last) = drafts.last_mut() {
            last.duration_ms = duration_ms;
        }
        self.replace_agent_steps(run_id, &node.id, "crew", &drafts, now)
    }

    pub fn attach_agent_steps(output: &mut Payload, steps: &[AgentStep]) -> Result<()> {
        // The trace rides along only when it fits: the reply matters more,
        // and a trace that does not fit is still readable from its own route.
        let encoded = serde_json::to_value(steps).unwrap_or(json!([]));
        let mut with_steps = output.clone();
        with_steps.insert("agent_steps".into(), encoded);
        crate::model::validate_payload(&with_steps)?;
        *output = with_steps;
        Ok(())
    }
}
