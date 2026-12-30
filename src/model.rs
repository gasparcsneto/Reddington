use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type Payload = Map<String, Value>;

pub const MAX_NODES: usize = 100;
pub const MAX_PAYLOAD_BYTES: usize = 65_536;
pub const MAX_OPEN_RUNS: u32 = 128;
pub const MAX_ATTEMPTS: u32 = 3;
pub const LEASE_MS: i64 = 5_000;
pub(crate) const MAX_JSON_REVISION: i64 = (1 << 53) - 1;

pub(crate) fn valid_text(text: &str, limit: usize, multiline: bool) -> bool {
    !text.trim_matches([' ', '\t', '\r', '\n']).is_empty()
        && text.len() <= limit
        && text
            .chars()
            .all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\t')))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid(String),
    NotFound,
    Forbidden,
    Conflict(String),
    Capacity,
    StaleLease,
    Storage(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) | Self::Conflict(detail) | Self::Storage(detail) => {
                formatter.write_str(detail)
            }
            Self::Forbidden => formatter.write_str("operation is not allowed"),
            Self::NotFound => formatter.write_str("resource not found"),
            Self::Capacity => formatter.write_str("local execution queue is full"),
            Self::StaleLease => formatter.write_str("worker lease is no longer valid"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub item_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<crate::permission::PermissionMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<crate::workflow_annotations::Annotation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<crate::workflow_groups::CanvasGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_workflow_id: Option<String>,
    /// Ceilings on what one run of this workflow may spend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<crate::run_limits::RunLimits>,
    /// How long runs of this workflow keep what they carried, where that
    /// is less than the instance allows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_keep: Option<crate::workflow_run_keep::RunKeep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_reporting: Option<crate::run_annotations::RunReporting>,
    /// The zone this workflow's clock is read in: its schedules, `$now` and
    /// `$today`, and its date steps, each where it names no zone of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_version: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Payload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<crate::workflow_mcp::Preview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<crate::workflow_conditions::Predicate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_until_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_for_signal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub item_merge_by_index: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub join_first_produced: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub execute_once: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub always_output_data: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<crate::model_providers::ModelBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<crate::permission::PermissionMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<crate::agent_profiles::AgentBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<crate::workflow_nodes::TriggerBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<crate::workflow_nodes::MemoryBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<crate::session_checkpoints::CheckpointBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<crate::workflow_switch::SwitchBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subworkflow: Option<crate::workflow_subworkflow::SubworkflowBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_tool: Option<crate::mcp_connectors::McpToolBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<crate::workflow_compare::CompareBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http: Option<crate::workflow_http::HttpBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<crate::workflow_transform::TransformBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge: Option<crate::workflow_knowledge::KnowledgeBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crew: Option<crate::workflow_crew::CrewBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router: Option<crate::workflow_router::RouterBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_input: Option<crate::workflow_human_input::HumanInputBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<crate::workflow_code::CodeBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "loop")]
    pub loop_node: Option<crate::workflow_loop::LoopBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guardrail: Option<crate::workflow_guardrail::GuardrailBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<crate::workflow_media::MediaBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<crate::workflow_notify::NotifyBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<crate::workflow_cache::CacheBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_extract: Option<crate::workflow_web_extract::WebExtractBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_table: Option<crate::workflow_data_table::DataTableBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repair_on_invalid: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry: Option<crate::workflow_resilience::RetryPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_error: Option<crate::workflow_resilience::OnError>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pin_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_output: Option<Value>,
    /// Kept in the workflow and skipped by a run: hands on what it received.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    /// What the node is for, in its builder's words. A run does not read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    /// Show the note under the node's name on the canvas.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes_in_flow: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Manual,
    Set,
    McpPure,
    Condition,
    Wait,
    Join,
    Batch,
    Llm,
    Agent,
    Trigger,
    Memory,
    Checkpoint,
    Switch,
    Subworkflow,
    McpTool,
    Compare,
    Http,
    Transform,
    Knowledge,
    Crew,
    Router,
    HumanInput,
    Code,
    Loop,
    Guardrail,
    Media,
    Notify,
    Cache,
    WebExtract,
    DataTable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_port: Option<crate::workflow_conditions::Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_port: Option<String>,
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// The newest workflow schema this runtime reads. Older documents stay valid.
pub const MAX_SCHEMA: u32 = 32;

/// Makes a step's output fit what a step may hand on, by cutting the fields
/// named in `order`, most expendable first: a text is cut from its end, a
/// list loses its last entries. Returns the names of the fields that were
/// cut and notes them in the payload (`truncated`, `truncated_fields`).
/// Anything else that is too large is left for `validate_payload` to refuse.
pub fn fit_payload(payload: &mut Payload, order: &[&str]) -> Vec<String> {
    // Room for the note of what was cut.
    const NOTE: usize = 256;
    let size =
        |payload: &Payload| serde_json::to_vec(payload).map_or(usize::MAX, |bytes| bytes.len());
    let mut cut = Vec::new();
    if size(payload) <= MAX_PAYLOAD_BYTES {
        return cut;
    }
    let target = MAX_PAYLOAD_BYTES - NOTE;
    for name in order {
        let over = size(payload).saturating_sub(target);
        if over == 0 {
            break;
        }
        match payload.get_mut(*name) {
            Some(Value::String(text)) if !text.is_empty() => {
                // A character never takes less room encoded than in the text.
                let mut keep = text.len().saturating_sub(over);
                while !text.is_char_boundary(keep) {
                    keep -= 1;
                }
                text.truncate(keep);
                cut.push((*name).to_owned());
            }
            Some(Value::Array(items)) if !items.is_empty() => {
                let mut removed = 0;
                while removed < over {
                    let Some(item) = items.pop() else { break };
                    removed += serde_json::to_vec(&item).map_or(0, |bytes| bytes.len()) + 1;
                }
                cut.push((*name).to_owned());
            }
            _ => {}
        }
    }
    if !cut.is_empty() {
        payload.insert("truncated".into(), Value::Bool(true));
        payload.insert("truncated_fields".into(), serde_json::json!(cut));
    }
    cut
}

pub fn validate_payload(payload: &Payload) -> Result<()> {
    let encoded = serde_json::to_vec(payload).map_err(|_| Error::Invalid("invalid JSON".into()))?;
    if encoded.len() > MAX_PAYLOAD_BYTES {
        return Err(Error::Invalid("payload exceeds 64 KiB".into()));
    }
    Ok(())
}

pub(crate) fn valid_payload_path(path: &[String]) -> bool {
    (1..=16).contains(&path.len()) && path.iter().all(|key| key.len() <= 64)
}

pub(crate) fn payload_at_path<'a>(
    input: &'a Payload,
    path: &[String],
) -> Option<&'a serde_json::Value> {
    let (first, rest) = path.split_first()?;
    rest.iter()
        .try_fold(input.get(first)?, |value, key| value.as_object()?.get(key))
}

impl Node {
    pub(crate) fn execution_shape(&self) -> Self {
        let mut shape = self.clone();
        shape.position = None;
        shape.notes = None;
        shape.notes_in_flow = false;
        shape
    }

    /// Unversioned revisions retain the behavior selected by their saved settings.
    pub(crate) fn effective_version(&self) -> u16 {
        self.node_version.unwrap_or(match self.kind {
            NodeKind::Wait if self.wait_requires_v3() => 3,
            NodeKind::Wait if self.wait_for_signal => 2,
            _ => 1,
        })
    }

    fn wait_requires_v3(&self) -> bool {
        self.wait_until_ms.is_some() || (self.wait_for_signal && self.wait_ms.is_some())
    }

    fn validate_node_version(&self, schema_version: u32) -> Result<()> {
        if self.node_version.is_some() && schema_version < 32 {
            return Err(Error::Invalid(
                "node_version requires schema_version 32".into(),
            ));
        }
        let supported = match (self.kind, self.effective_version()) {
            (NodeKind::Wait, 1) => !self.wait_for_signal && !self.wait_requires_v3(),
            (NodeKind::Wait, 2) => !self.wait_requires_v3(),
            (NodeKind::Wait, 3) | (_, 1) => true,
            _ => false,
        };
        if !supported {
            return Err(Error::Invalid(format!(
                "node `{}` does not support version {} with its current settings",
                self.id,
                self.effective_version()
            )));
        }
        Ok(())
    }
}

impl Workflow {
    pub fn validate(&self) -> Result<()> {
        self.validate_with_fixture(None)
    }

    pub(crate) fn validate_with_fixture(&self, fixture: Option<&str>) -> Result<()> {
        let expected_version = if fixture.is_some() { 2 } else { 1 };
        self.validate_version(expected_version, fixture)
    }

    pub(crate) fn validate_manual(&self) -> Result<()> {
        let expected_version = match self.schema_version {
            3..=MAX_SCHEMA => self.schema_version,
            _ => 1,
        };
        self.validate_version(expected_version, None)
    }

    fn validate_version(&self, expected_version: u32, fixture: Option<&str>) -> Result<()> {
        use crate::workflow_conditions::Port;

        if self.schema_version != expected_version || !valid_id(&self.id) {
            return Err(Error::Invalid(format!(
                "expected schema_version {expected_version} and a valid workflow id"
            )));
        }
        if self.name.trim().is_empty() || self.name.len() > 120 {
            return Err(Error::Invalid(
                "workflow name must contain 1 to 120 bytes".into(),
            ));
        }
        if self
            .error_workflow_id
            .as_deref()
            .is_some_and(|id| !valid_id(id))
        {
            return Err(Error::Invalid("invalid error_workflow_id".into()));
        }
        if let Some(limits) = &self.limits {
            limits.validate()?;
        }
        if let Some(keep) = &self.run_keep {
            keep.validate()?;
        }
        if let Some(report) = &self.run_reporting {
            if self.schema_version < 32 {
                return Err(Error::Invalid(
                    "run_reporting requires schema_version 32".into(),
                ));
            }
            report.validate(self)?;
        }
        if let Some(zone) = &self.time_zone {
            crate::workflow_zone::validate(zone)?;
        }
        if self.nodes.is_empty() || self.nodes.len() > MAX_NODES || self.edges.len() >= MAX_NODES {
            return Err(Error::Invalid(
                "workflows require 1 to 100 nodes and at most 99 edges".into(),
            ));
        }
        crate::workflow_items::validate_workflow(self)?;

        let mut nodes = BTreeMap::new();
        let mut root = None;
        let mut has_preview = false;
        for node in &self.nodes {
            if !valid_id(&node.id) || nodes.insert(node.id.as_str(), node).is_some() {
                return Err(Error::Invalid("invalid or duplicate node id".into()));
            }
            node.validate_node_version(expected_version)?;
            if node.join_first_produced
                && (expected_version < 32 || self.item_mode || node.kind != NodeKind::Join)
            {
                return Err(Error::Invalid(
                    "first produced input requires a schema 32 legacy Join".into(),
                ));
            }
            if node.item_merge_by_index && node.kind != NodeKind::Join {
                return Err(Error::Invalid(
                    "item merge by position requires a join node".into(),
                ));
            }
            if node.kind != NodeKind::Batch
                && (node.item_path.is_some() || node.batch_size.is_some())
            {
                return Err(Error::Invalid(
                    "batch configuration requires a batch node".into(),
                ));
            }
            if node.kind != NodeKind::Llm && node.model.is_some() {
                return Err(Error::Invalid(
                    "model configuration requires an LLM node".into(),
                ));
            }
            if node.kind != NodeKind::Agent && node.agent.is_some() {
                return Err(Error::Invalid(
                    "agent configuration requires an agent node".into(),
                ));
            }
            if node.kind != NodeKind::Trigger && node.trigger.is_some() {
                return Err(Error::Invalid(
                    "trigger configuration requires a trigger node".into(),
                ));
            }
            if node.kind != NodeKind::Memory && node.memory.is_some() {
                return Err(Error::Invalid(
                    "memory configuration requires a memory node".into(),
                ));
            }
            if node.kind != NodeKind::Checkpoint && node.checkpoint.is_some() {
                return Err(Error::Invalid(
                    "checkpoint configuration requires a checkpoint node".into(),
                ));
            }
            if node.kind != NodeKind::Switch && node.switch.is_some() {
                return Err(Error::Invalid(
                    "switch configuration requires a switch node".into(),
                ));
            }
            if node.kind != NodeKind::Subworkflow && node.subworkflow.is_some() {
                return Err(Error::Invalid(
                    "subworkflow configuration requires a subworkflow node".into(),
                ));
            }
            if node.kind != NodeKind::McpTool && node.mcp_tool.is_some() {
                return Err(Error::Invalid(
                    "MCP tool configuration requires an MCP tool node".into(),
                ));
            }
            if node.kind != NodeKind::Compare && node.compare.is_some() {
                return Err(Error::Invalid(
                    "compare configuration requires a compare node".into(),
                ));
            }
            if node.kind != NodeKind::Http && node.http.is_some() {
                return Err(Error::Invalid(
                    "HTTP configuration requires an HTTP node".into(),
                ));
            }
            if node.kind != NodeKind::Transform && node.transform.is_some() {
                return Err(Error::Invalid(
                    "transform configuration requires a transform node".into(),
                ));
            }
            if node.kind != NodeKind::Knowledge && node.knowledge.is_some() {
                return Err(Error::Invalid(
                    "knowledge configuration requires a knowledge node".into(),
                ));
            }
            if node.kind != NodeKind::Crew && node.crew.is_some() {
                return Err(Error::Invalid(
                    "crew configuration requires a crew node".into(),
                ));
            }
            if node.kind != NodeKind::Router && node.router.is_some() {
                return Err(Error::Invalid(
                    "router configuration requires a router node".into(),
                ));
            }
            if node.kind != NodeKind::HumanInput && node.human_input.is_some() {
                return Err(Error::Invalid(
                    "human_input configuration requires a human_input node".into(),
                ));
            }
            if node.kind != NodeKind::Code && node.code.is_some() {
                return Err(Error::Invalid(
                    "code configuration requires a code node".into(),
                ));
            }
            if node.kind != NodeKind::Loop && node.loop_node.is_some() {
                return Err(Error::Invalid(
                    "loop configuration requires a loop node".into(),
                ));
            }
            if node.kind != NodeKind::Guardrail && node.guardrail.is_some() {
                return Err(Error::Invalid(
                    "guardrail configuration requires a guardrail node".into(),
                ));
            }
            if node.kind != NodeKind::Media && node.media.is_some() {
                return Err(Error::Invalid(
                    "media configuration requires a media node".into(),
                ));
            }
            if node.kind != NodeKind::Notify && node.notify.is_some() {
                return Err(Error::Invalid(
                    "notify configuration requires a notify node".into(),
                ));
            }
            if node.kind != NodeKind::Cache && node.cache.is_some() {
                return Err(Error::Invalid(
                    "cache configuration requires a cache node".into(),
                ));
            }
            if node.kind != NodeKind::WebExtract && node.web_extract.is_some() {
                return Err(Error::Invalid(
                    "web_extract configuration requires a web_extract node".into(),
                ));
            }
            if node.kind != NodeKind::DataTable && node.data_table.is_some() {
                return Err(Error::Invalid(
                    "data_table configuration requires a data_table node".into(),
                ));
            }
            if node
                .agent_id
                .as_deref()
                .is_some_and(|agent| !valid_id(agent))
            {
                return Err(Error::Invalid("invalid agent id".into()));
            }
            crate::workflow_resilience::validate_node(node, self.schema_version)?;
            crate::workflow_pin::validate_node(node)?;
            crate::workflow_disabled::validate_node(node, self.schema_version)?;
            crate::workflow_node_notes::validate_node(node, self.schema_version)?;
            crate::workflow_output_schema::validate_node(node, self.schema_version)?;
            if node.wait_for_signal && node.kind != NodeKind::Wait {
                return Err(Error::Invalid(
                    "wait_for_signal requires a wait node".into(),
                ));
            }
            if let Some(until) = node.wait_until_ms
                && (node.kind != NodeKind::Wait
                    || node.wait_ms.is_some()
                    || !(1..=crate::workflow_wait::MAX_UTC_MS).contains(&until))
            {
                return Err(Error::Invalid(
                    "wait_until_ms requires a valid UTC instant on a wait node without a duration"
                        .into(),
                ));
            }
            if node.wait_requires_v3() && expected_version < 32 {
                return Err(Error::Invalid(
                    "wait deadlines require workflow schema_version 32".into(),
                ));
            }
            match (
                node.kind,
                &node.fields,
                &node.mcp,
                &node.predicate,
                node.wait_ms,
                node.inputs.as_deref(),
            ) {
                (NodeKind::Manual, None, None, None, None, None) if root.is_none() => {
                    root = Some(node.id.as_str())
                }
                (NodeKind::Trigger, None, None, None, None, None)
                    if expected_version >= 9 && root.is_none() =>
                {
                    let binding = node.trigger.as_ref().ok_or_else(|| {
                        Error::Invalid("trigger nodes require a trigger binding".into())
                    })?;
                    binding.validate()?;
                    if binding.response_mode.is_some()
                        && expected_version < crate::workflow_transform::FLOW_VERSION
                    {
                        return Err(Error::Invalid(format!(
                            "trigger response_mode requires workflow schema_version {}",
                            crate::workflow_transform::FLOW_VERSION
                        )));
                    }
                    if binding.options.is_some()
                        && expected_version < crate::webhook_options::IR_VERSION
                    {
                        return Err(Error::Invalid(format!(
                            "trigger options require workflow schema_version {}",
                            crate::webhook_options::IR_VERSION
                        )));
                    }
                    root = Some(node.id.as_str())
                }
                (NodeKind::Set, Some(fields), None, None, None, None) => validate_payload(fields)?,
                (NodeKind::Condition, None, None, Some(predicate), None, None)
                    if expected_version >= 3 =>
                {
                    if predicate.min_schema() > self.schema_version {
                        return Err(Error::Invalid(format!(
                            "node `{}`: this comparison requires workflow schema_version {}",
                            node.id,
                            predicate.min_schema()
                        )));
                    }
                    predicate.validate()?;
                }
                (NodeKind::Wait, None, None, None, Some(duration), None)
                    if expected_version >= 4
                        && (1..=crate::workflow_wait::MAX_DURATION_MS).contains(&duration) => {}
                (NodeKind::Wait, None, None, None, None, None)
                    if expected_version >= 32
                        && (node.wait_for_signal || node.wait_until_ms.is_some()) => {}
                (NodeKind::Join, None, None, None, None, Some(inputs)) if expected_version >= 5 => {
                    if !(2..=8).contains(&inputs.len())
                        || inputs.iter().any(|port| !valid_id(port))
                        || inputs.iter().collect::<BTreeSet<_>>().len() != inputs.len()
                    {
                        return Err(Error::Invalid(
                            "join requires 2 to 8 distinct named input ports".into(),
                        ));
                    }
                }
                (NodeKind::Batch, None, None, None, None, None) if expected_version >= 6 => {
                    if !node.item_path.as_deref().is_some_and(valid_payload_path)
                        || !node.batch_size.is_some_and(|size| {
                            (1..=crate::workflow_batch::MAX_BATCH_SIZE).contains(&size)
                        })
                    {
                        return Err(Error::Invalid(
                            "batch requires an item path and an integer size from 1 to 64".into(),
                        ));
                    }
                }
                (NodeKind::McpPure, None, Some(preview), None, None, None)
                    if !has_preview && fixture.is_some() =>
                {
                    preview.validate(fixture.ok_or(Error::Forbidden)?)?;
                    has_preview = true;
                }
                (NodeKind::Llm, None, None, None, None, None) if expected_version >= 7 => {
                    node.model
                        .as_ref()
                        .ok_or_else(|| Error::Invalid("LLM nodes require a model binding".into()))?
                        .validate()?;
                }
                (NodeKind::Agent, None, None, None, None, None) if expected_version >= 8 => {
                    node.agent
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("agent nodes require an agent binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Memory, None, None, None, None, None) if expected_version >= 9 => {
                    node.memory
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("memory nodes require a memory binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Checkpoint, None, None, None, None, None) if expected_version >= 10 => {
                    node.checkpoint
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("checkpoint nodes require a checkpoint binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Switch, None, None, None, None, None) if expected_version >= 11 => {
                    node.switch
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("switch nodes require a switch binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Subworkflow, None, None, None, None, None) if expected_version >= 11 => {
                    node.subworkflow
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("subworkflow nodes require a subworkflow binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::McpTool, None, None, None, None, None) if expected_version >= 11 => {
                    node.mcp_tool
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("MCP tool nodes require a connector binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Compare, None, None, None, None, None) if expected_version >= 13 => {
                    node.compare
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("compare nodes require a compare binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Http, None, None, None, None, None) if expected_version >= 14 => {
                    node.http
                        .as_ref()
                        .ok_or_else(|| Error::Invalid("HTTP nodes require an HTTP binding".into()))?
                        .validate()?;
                }
                (NodeKind::Transform, None, None, None, None, None) if expected_version >= 14 => {
                    let binding = node.transform.as_ref().ok_or_else(|| {
                        Error::Invalid("transform nodes require a transform binding".into())
                    })?;
                    binding.validate()?;
                    let needed = binding.operation.min_schema();
                    if expected_version < needed {
                        return Err(Error::Invalid(format!(
                            "transform operation {} requires workflow schema_version {needed}",
                            binding.operation.as_str()
                        )));
                    }
                }
                (NodeKind::Knowledge, None, None, None, None, None) if expected_version >= 15 => {
                    node.knowledge
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("knowledge nodes require a knowledge binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Crew, None, None, None, None, None) if expected_version >= 16 => {
                    node.crew
                        .as_ref()
                        .ok_or_else(|| Error::Invalid("crew nodes require a crew binding".into()))?
                        .validate()?;
                }
                (NodeKind::Router, None, None, None, None, None) if expected_version >= 17 => {
                    node.router
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("router nodes require a router binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::HumanInput, None, None, None, None, None) if expected_version >= 18 => {
                    node.human_input
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("human_input nodes require a human_input binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Code, None, None, None, None, None) if expected_version >= 19 => {
                    node.code
                        .as_ref()
                        .ok_or_else(|| Error::Invalid("code nodes require a code binding".into()))?
                        .validate()?;
                }
                (NodeKind::Loop, None, None, None, None, None) if expected_version >= 20 => {
                    node.loop_node
                        .as_ref()
                        .ok_or_else(|| Error::Invalid("loop nodes require a loop binding".into()))?
                        .validate()?;
                }
                (NodeKind::Guardrail, None, None, None, None, None) if expected_version >= 21 => {
                    node.guardrail
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("guardrail nodes require a guardrail binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Media, None, None, None, None, None) if expected_version >= 22 => {
                    node.media
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("media nodes require a media binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Notify, None, None, None, None, None) if expected_version >= 23 => {
                    node.notify
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("notify nodes require a notify binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Cache, None, None, None, None, None) if expected_version >= 24 => {
                    node.cache
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("cache nodes require a cache binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::WebExtract, None, None, None, None, None) if expected_version >= 25 => {
                    node.web_extract
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("web_extract nodes require a web_extract binding".into())
                        })?
                        .validate()?;
                }
                (NodeKind::DataTable, None, None, None, None, None) if expected_version >= 26 => {
                    node.data_table
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("data_table nodes require a data_table binding".into())
                        })?
                        .validate()?;
                }
                _ => {
                    return Err(Error::Invalid(
                        "invalid node configuration for this workflow version".into(),
                    ));
                }
            }
        }
        if fixture.is_some() && !has_preview {
            return Err(Error::Invalid("expected one MCP preview node".into()));
        }
        crate::workflow_annotations::validate_workflow(self)?;
        crate::workflow_groups::validate_workflow(self)?;
        let root =
            root.ok_or_else(|| Error::Invalid("manual or trigger root is required".into()))?;
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        let mut used_inputs = BTreeSet::new();
        let mut incoming: BTreeMap<_, usize> = nodes.keys().map(|&id| (id, 0)).collect();
        for edge in &self.edges {
            let (source, target) = (edge.from.as_str(), edge.to.as_str());
            let (Some(from), Some(to)) = (nodes.get(source), nodes.get(target)) else {
                return Err(Error::Invalid("invalid edge endpoints".into()));
            };
            if source == target || target == root {
                return Err(Error::Invalid("invalid edge to self or to the root".into()));
            }
            let valid_port = match (expected_version, from.kind, edge.from_port.as_ref()) {
                (3..=MAX_SCHEMA, NodeKind::Condition, Some(Port::True | Port::False)) => true,
                (
                    3..=MAX_SCHEMA,
                    NodeKind::Manual
                    | NodeKind::Set
                    | NodeKind::Llm
                    | NodeKind::Agent
                    | NodeKind::Trigger
                    | NodeKind::Memory
                    | NodeKind::Checkpoint
                    | NodeKind::Subworkflow
                    | NodeKind::McpTool
                    | NodeKind::Compare
                    | NodeKind::Http
                    | NodeKind::Transform
                    | NodeKind::Knowledge
                    | NodeKind::Crew
                    | NodeKind::Router
                    | NodeKind::HumanInput
                    | NodeKind::Code
                    | NodeKind::Loop
                    | NodeKind::Guardrail
                    | NodeKind::Media
                    | NodeKind::Notify
                    | NodeKind::Cache
                    | NodeKind::WebExtract
                    | NodeKind::DataTable,
                    Some(Port::Main),
                ) => true,
                (4..=MAX_SCHEMA, NodeKind::Wait, Some(Port::Main))
                | (5..=MAX_SCHEMA, NodeKind::Join, Some(Port::Main))
                | (6..=MAX_SCHEMA, NodeKind::Batch, Some(Port::Main)) => true,
                (12..=MAX_SCHEMA, _, Some(port))
                    if crate::workflow_resilience::error_port_allowed(from, port.as_str()) =>
                {
                    true
                }
                (11..=MAX_SCHEMA, NodeKind::Switch, Some(port)) => {
                    from.switch.as_ref().is_some_and(|binding| {
                        binding
                            .branches()
                            .iter()
                            .any(|branch| branch == port.as_str())
                    })
                }
                (1 | 2, _, None) => true,
                _ => false,
            };
            if !valid_port {
                return Err(Error::Invalid(
                    "invalid source port for workflow version and node".into(),
                ));
            }
            let port = match (expected_version, edge.to_port.as_deref(), &to.inputs) {
                (5..=MAX_SCHEMA, Some(port), Some(inputs))
                    if inputs.iter().any(|input| input == port) =>
                {
                    port
                }
                (5..=MAX_SCHEMA, Some("main"), None) | (1..=4, None, _) => "main",
                _ => {
                    return Err(Error::Invalid(
                        "invalid destination port for workflow version and node".into(),
                    ));
                }
            };
            if !used_inputs.insert((target, port)) {
                return Err(Error::Invalid("duplicate destination port".into()));
            }
            *incoming.get_mut(target).expect("validated endpoint") += 1;
            children.entry(source).or_default().push(target);
        }
        for (&id, node) in &nodes {
            if id != root && incoming[id] != node.inputs.as_ref().map_or(1, Vec::len) {
                return Err(Error::Invalid(
                    "every declared input must be connected".into(),
                ));
            }
            if node.on_error == Some(crate::workflow_resilience::OnError::RouteError)
                && !self.edges.iter().any(|edge| {
                    edge.from == id
                        && edge.from_port.as_ref().map(|port| port.as_str()) == Some("error")
                })
            {
                return Err(Error::Invalid(
                    "route_error nodes require an error-labeled outgoing edge".into(),
                ));
            }
        }

        let mut reachable = 0;
        let mut pending = vec![root];
        while let Some(node) = pending.pop() {
            reachable += 1;
            if let Some(next) = children.get(node) {
                for target in next {
                    let remaining = incoming.get_mut(target).expect("validated endpoint");
                    *remaining -= 1;
                    if *remaining == 0 {
                        pending.push(target);
                    }
                }
            }
        }
        if reachable != nodes.len() {
            return Err(Error::Invalid(
                "workflow contains a cycle or unreachable node".into(),
            ));
        }
        Ok(())
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    pub fn root(&self) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| crate::workflow_nodes::node_is_root(node.kind))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    pub workflow: Workflow,
    pub expected_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub revision: i64,
    pub workflow: Workflow,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowSummary {
    pub id: String,
    pub name: String,
    pub revision: i64,
    pub schema_version: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartRun {
    pub workflow_id: String,
    #[serde(default)]
    pub input: Payload,
    pub idempotency_key: Option<String>,
    pub revision: Option<i64>,
    /// Run this node and what leads to it, and nothing else: every other
    /// step is settled without running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_after: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Admission {
    pub run_id: i64,
    pub revision: i64,
    pub reused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StepView {
    pub node_id: String,
    pub state: String,
    /// The step was outside what the run was asked for (`stop_after`): it
    /// handed on what it received and its node did not run. Also set for
    /// a prefix restored by a checkpoint continuation or compatible partial run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_run: bool,
    /// Output loaded from a saved execution without running the node again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub restored: bool,
    pub attempt: u32,
    pub output: Option<Payload>,
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_port: Option<crate::workflow_conditions::Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_state: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_for_signal: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_until_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<BatchProgress>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchProgress {
    pub cursor: u32,
    pub total: u32,
    pub state: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunSummary {
    pub id: i64,
    pub revision: i64,
    pub state: String,
    pub created_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunView {
    pub id: i64,
    /// The node the run was asked to stop after, if it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_after: Option<String>,
    /// The checkpoint node after which this new run continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_after: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub used_saved_inputs: bool,
    /// When the run's keep time removed its input and outputs, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_ms: Option<i64>,
    pub workflow_id: String,
    pub revision: i64,
    pub state: String,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
    pub replay_of: Option<i64>,
    pub input: Payload,
    pub output: BTreeMap<String, Payload>,
    pub steps: Vec<StepView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub switch_traces: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subworkflow_traces: Vec<crate::workflow_subworkflow::SubworkflowTrace>,
}

impl RunView {
    pub fn awaiting_signal(&self) -> bool {
        self.waiting_on(|step| step.wait_for_signal)
    }

    pub fn parked_in_chat(&self) -> bool {
        self.waiting_on(|step| step.wait_for_signal || step.wait_until_ms.is_some())
    }

    fn waiting_on(&self, matches: impl Fn(&StepView) -> bool) -> bool {
        self.state == "running"
            && self.steps.iter().any(|step| {
                step.state == "sleeping"
                    && step.timer_state.as_deref() == Some("pending")
                    && matches(step)
            })
            && !self
                .steps
                .iter()
                .any(|step| matches!(step.state.as_str(), "ready" | "leased"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineStats {
    pub queued: u32,
    pub running: u32,
    pub succeeded: u32,
    pub dead_letter: u32,
    pub cancelled: u32,
    pub capacity: u32,
}

#[derive(Clone, Debug)]
pub struct Claim {
    pub run_id: i64,
    pub node: Node,
    pub input: Payload,
    pub item_mode: bool,
    pub worker: String,
    pub epoch: i64,
    pub attempt: u32,
    pub deadline_ms: i64,
    /// The run's ceilings and what it had spent when this step was handed out.
    pub budget: crate::run_limits::Budget,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub sequence: i64,
    pub run_id: i64,
    pub node_id: Option<String>,
    pub kind: String,
    pub time_ms: i64,
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<crate::workflow_conditions::Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_first: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_next: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn example() -> Workflow {
        serde_json::from_value(json!({
            "schema_version":1,"id":"demo","name":"Demo",
            "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"x":1}}],
            "edges":[{"from":"start","to":"set"}]
        }))
        .unwrap()
    }

    #[test]
    fn a_contracted_linear_chain_preserves_a_valid_workflow() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": "contracted", "name": "Contracted",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "omega", "kind": "set", "fields": {"kept": true}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "omega", "to_port": "main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut broken = workflow;
        broken.edges.clear();
        assert!(broken.validate_manual().is_err());
    }

    #[test]
    fn a_copied_static_chain_can_be_a_separate_branch() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": "copied-chain", "name": "Copied chain",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "entry", "kind": "set", "fields": {"entry": true}},
                {"id": "alpha", "kind": "set", "fields": {"a": 1}},
                {"id": "beta", "kind": "wait", "wait_ms": 1},
                {"id": "alpha-copy", "kind": "set", "fields": {"a": 1}},
                {"id": "beta-copy", "kind": "wait", "wait_ms": 1}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "entry", "to_port": "main"},
                {"from": "entry", "from_port": "main", "to": "alpha", "to_port": "main"},
                {"from": "alpha", "from_port": "main", "to": "beta", "to_port": "main"},
                {"from": "entry", "from_port": "main", "to": "alpha-copy", "to_port": "main"},
                {"from": "alpha-copy", "from_port": "main", "to": "beta-copy", "to_port": "main"}
            ]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut broken = workflow.clone();
        broken.nodes[4].id = "alpha".into();
        assert!(broken.validate_manual().is_err());
        let mut broken = workflow;
        broken.edges.pop();
        assert!(broken.validate_manual().is_err());
    }

    #[test]
    fn repeated_static_chain_copies_need_unique_ids_and_can_be_removed() {
        let mut workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": "duplicate-chain", "name": "Duplicate chain",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "entry", "kind": "set", "fields": {"entry": true}},
                {"id": "alpha", "kind": "set", "fields": {"a": 1}},
                {"id": "beta", "kind": "wait", "wait_ms": 1},
                {"id": "alpha-copy", "kind": "set", "fields": {"a": 1}},
                {"id": "beta-copy", "kind": "wait", "wait_ms": 1},
                {"id": "alpha-copy-2", "kind": "set", "fields": {"a": 1}},
                {"id": "beta-copy-2", "kind": "wait", "wait_ms": 1}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "entry", "to_port": "main"},
                {"from": "entry", "from_port": "main", "to": "alpha", "to_port": "main"},
                {"from": "alpha", "from_port": "main", "to": "beta", "to_port": "main"},
                {"from": "entry", "from_port": "main", "to": "alpha-copy", "to_port": "main"},
                {"from": "alpha-copy", "from_port": "main", "to": "beta-copy", "to_port": "main"},
                {"from": "entry", "from_port": "main", "to": "alpha-copy-2", "to_port": "main"},
                {"from": "alpha-copy-2", "from_port": "main", "to": "beta-copy-2", "to_port": "main"}
            ]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut broken = workflow.clone();
        broken.nodes[6].id = "alpha-copy".into();
        assert!(broken.validate_manual().is_err());
        workflow.nodes.truncate(6);
        workflow.edges.truncate(5);
        workflow.validate_manual().unwrap();
    }

    #[test]
    fn canvas_selection_remains_outside_the_workflow_document() {
        let mut serialized = serde_json::to_value(example()).unwrap();
        assert!(serialized.get("selection").is_none());
        serialized["selection"] = json!(["start", "set"]);
        assert!(serde_json::from_value::<Workflow>(serialized).is_err());
    }

    #[test]
    fn unpinned_copy_serializes_configuration_without_observed_data() {
        let original: Node = serde_json::from_value(json!({
            "id": "source", "kind": "set", "fields": {"a": 1},
            "pin_enabled": true, "pinned_output": {"a": 99}
        }))
        .unwrap();
        let mut copied = original.clone();
        copied.id = "source-copy".into();
        copied.pin_enabled = false;
        copied.pinned_output = None;
        let document = serde_json::to_value(copied).unwrap();
        assert_eq!(document["fields"], json!({"a": 1}));
        assert!(document.get("pin_enabled").is_none());
        assert!(document.get("pinned_output").is_none());
        assert!(original.pin_enabled);
        assert_eq!(original.pinned_output, Some(json!({"a": 99})));
    }

    #[test]
    fn rejects_invalid_and_unreachable_edges() {
        let mut workflow = example();
        assert!(workflow.validate().is_ok());
        let edge = workflow.edges[0].clone();
        workflow.edges.push(edge);
        assert!(workflow.validate().is_err());
        workflow.edges.clear();
        assert!(workflow.validate().is_err());
        workflow.edges.push(Edge {
            from: "set".into(),
            to: "start".into(),
            from_port: None,
            to_port: None,
        });
        assert!(workflow.validate().is_err());
    }

    #[test]
    fn llm_nodes_require_schema_seven_and_a_binding() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":7,"id":"ask","name":"Ask",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"model","kind":"llm","model":{"provider_id":"llama-local","prompt":"Hello"}}
            ],
            "edges":[{"from":"start","from_port":"main","to":"model","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let encoded = serde_json::to_value(&workflow).unwrap();
        assert_eq!(encoded["nodes"][1]["model"]["provider_id"], "llama-local");
        assert!(!encoded.to_string().contains("api_key"));
    }

    #[test]
    fn trigger_and_memory_nodes_require_schema_nine() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":9,"id":"remember","name":"Remember",
            "nodes":[
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"store","kind":"memory","memory":{
                    "operation":"write","namespace":"studio","key":"note","value":"hello"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"store","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 8;
        assert!(legacy.validate_manual().is_err());
    }

    #[test]
    fn checkpoint_nodes_require_schema_ten() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":10,"id":"pause","name":"Pause",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"save","kind":"checkpoint","checkpoint":{"label":"mid-session"}}
            ],
            "edges":[{"from":"start","from_port":"main","to":"save","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 9;
        assert!(legacy.validate_manual().is_err());
    }

    #[test]
    fn switch_and_subworkflow_nodes_require_schema_eleven() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":11,"id":"route","name":"Route",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"gate","kind":"switch","switch":{
                    "rules":[{"branch":"creative","path":["task"],"op":"equals","value":"creative"}],
                    "default_branch":"structured"
                }},
                {"id":"child","kind":"subworkflow","subworkflow":{"workflow_id":"nested","max_depth":4}},
                {"id":"plain","kind":"set","fields":{"ok":true}}
            ],
            "edges":[
                {"from":"start","from_port":"main","to":"gate","to_port":"main"},
                {"from":"gate","from_port":"creative","to":"child","to_port":"main"},
                {"from":"gate","from_port":"structured","to":"plain","to_port":"main"}
            ]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 10;
        assert!(legacy.validate_manual().is_err());
        let v1: Workflow = serde_json::from_value(json!({
            "schema_version":1,"id":"demo","name":"Demo",
            "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"x":1}}],
            "edges":[{"from":"start","to":"set"}]
        }))
        .unwrap();
        v1.validate_manual().unwrap();
    }

    #[test]
    fn knowledge_nodes_require_schema_fifteen() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":15,"id":"recall","name":"Recall",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"lookup","kind":"knowledge","knowledge":{
                    "operation":"search","query":"{{input.prompt}}","top_k":4
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"lookup","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 14;
        assert!(legacy.validate_manual().is_err());
        let previous: Workflow = serde_json::from_value(json!({
            "schema_version":14,"id":"fetch","name":"Fetch",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"http","kind":"http","http":{"method":"GET","url":"https://example.test/status"}}
            ],
            "edges":[{"from":"start","from_port":"main","to":"http","to_port":"main"}]
        }))
        .unwrap();
        previous.validate_manual().unwrap();
    }

    #[test]
    fn crew_nodes_require_schema_sixteen() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":16,"id":"team","name":"Team",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"crew","kind":"crew","crew":{
                    "mode":"sequential",
                    "task_prompt":"{{input.prompt}}",
                    "members":[
                        {"id":"researcher","name":"Researcher","role":"Researcher","provider_id":"llama-local","system_prompt":"Research."},
                        {"id":"critic","name":"Critic","role":"Critic","provider_id":"llama-local","system_prompt":"Critique."}
                    ]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"crew","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 15;
        assert!(legacy.validate_manual().is_err());
        let previous: Workflow = serde_json::from_value(json!({
            "schema_version":15,"id":"recall","name":"Recall",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"lookup","kind":"knowledge","knowledge":{
                    "operation":"search","query":"{{input.prompt}}","top_k":4
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"lookup","to_port":"main"}]
        }))
        .unwrap();
        previous.validate_manual().unwrap();
    }

    #[test]
    fn router_nodes_require_schema_seventeen() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":17,"id":"route","name":"Route",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"router","kind":"router","router":{
                    "strategy":"fallback_chain",
                    "provider_chain":["llama-local"],
                    "fallback_on_refusal":true,
                    "prompt":"{{input.prompt}}"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"router","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 16;
        assert!(legacy.validate_manual().is_err());
        let previous: Workflow = serde_json::from_value(json!({
            "schema_version":16,"id":"team","name":"Team",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"crew","kind":"crew","crew":{
                    "mode":"sequential",
                    "task_prompt":"{{input.prompt}}",
                    "members":[
                        {"id":"researcher","name":"Researcher","role":"Researcher","provider_id":"llama-local","system_prompt":"Research."},
                        {"id":"critic","name":"Critic","role":"Critic","provider_id":"llama-local","system_prompt":"Critique."}
                    ]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"crew","to_port":"main"}]
        }))
        .unwrap();
        previous.validate_manual().unwrap();
    }

    #[test]
    fn human_input_nodes_require_schema_eighteen() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":18,"id":"review","name":"Review",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"review","kind":"human_input","human_input":{
                    "title":"Review draft",
                    "instructions":"Check {{input}}",
                    "require_decision":true,
                    "fields":[{"key":"notes","label":"Notes","field_type":"textarea","required":true}]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"review","to_port":"main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 17;
        assert!(legacy.validate_manual().is_err());
        let previous: Workflow = serde_json::from_value(json!({
            "schema_version":17,"id":"route","name":"Route",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"router","kind":"router","router":{
                    "strategy":"fallback_chain",
                    "provider_chain":["llama-local"],
                    "fallback_on_refusal":true,
                    "prompt":"{{input.prompt}}"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"router","to_port":"main"}]
        }))
        .unwrap();
        previous.validate_manual().unwrap();
    }

    #[test]
    fn code_nodes_require_schema_nineteen() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":19,"id":"script","name":"Script",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"shape","kind":"code","code":{
                    "language":"python",
                    "script":"result = {'ok': True}",
                    "timeout_ms":2000
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"shape","to_port":"main"}],
            "annotations":[{
                "id":"note-1","kind":"sticky","title":"Transform",
                "body":"Sandboxed Python","color":"amber",
                "x":40,"y":220,"width":220,"height":120
            }]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 18;
        assert!(legacy.validate_manual().is_err());
        let looped: Workflow = serde_json::from_value(json!({
            "schema_version":20,"id":"foreach","name":"For each",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"each","kind":"loop","loop":{
                    "items_path":"items",
                    "item_var":"item",
                    "mode":"sequential",
                    "max_iterations":25,
                    "action_kind":"template",
                    "template":"{{item}}"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"each","to_port":"main"}]
        }))
        .unwrap();
        looped.validate_manual().unwrap();
        let mut old_loop = looped.clone();
        old_loop.schema_version = 19;
        assert!(old_loop.validate_manual().is_err());
        let guarded: Workflow = serde_json::from_value(json!({
            "schema_version":21,"id":"safe","name":"Safe",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"filter","kind":"guardrail","guardrail":{
                    "redact_pii":true,
                    "blocked_patterns":["password"],
                    "action":"redact"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"filter","to_port":"main"}]
        }))
        .unwrap();
        guarded.validate_manual().unwrap();
        let mut old_guard = guarded.clone();
        old_guard.schema_version = 20;
        assert!(old_guard.validate_manual().is_err());
        let media: Workflow = serde_json::from_value(json!({
            "schema_version":22,"id":"files","name":"Files",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"media","kind":"media","media":{
                    "mode":"extract_text",
                    "max_chars":12000
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"media","to_port":"main"}]
        }))
        .unwrap();
        media.validate_manual().unwrap();
        let mut old_media = media.clone();
        old_media.schema_version = 21;
        assert!(old_media.validate_manual().is_err());
        let cached: Workflow = serde_json::from_value(json!({
            "schema_version":24,"id":"cached","name":"Cached",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"cache","kind":"cache","cache":{
                    "mode":"get",
                    "namespace":"default",
                    "key_template":"{{input.query}}",
                    "ttl_seconds":3600
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"cache","to_port":"main"}]
        }))
        .unwrap();
        cached.validate_manual().unwrap();
        let mut old_cache = cached.clone();
        old_cache.schema_version = 23;
        assert!(old_cache.validate_manual().is_err());
        let extracted: Workflow = serde_json::from_value(json!({
            "schema_version":25,"id":"reader","name":"Reader",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"page","kind":"web_extract","web_extract":{
                    "html_input":"<html><title>Hi</title><p>Hello</p></html>",
                    "mode":"markdown"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"page","to_port":"main"}]
        }))
        .unwrap();
        extracted.validate_manual().unwrap();
        let mut old_extract = extracted.clone();
        old_extract.schema_version = 24;
        assert!(old_extract.validate_manual().is_err());
        let tabulated: Workflow = serde_json::from_value(json!({
            "schema_version":26,"id":"crm","name":"CRM",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"table","kind":"data_table","data_table":{
                    "table_name":"research_crm",
                    "operation":"insert",
                    "record_template":{"title":"{{input.title}}"}
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"table","to_port":"main"}],
            "groups":[{"id":"group-store","title":"Storage","color":"emerald","x":20,"y":40,"width":420,"height":180}]
        }))
        .unwrap();
        tabulated.validate_manual().unwrap();
        let mut old_table = tabulated.clone();
        old_table.schema_version = 25;
        assert!(old_table.validate_manual().is_err());
        let mut legacy: Workflow = serde_json::from_value(json!({
            "schema_version":25,"id":"reader","name":"Reader",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"page","kind":"web_extract","web_extract":{
                    "html_input":"<html><title>Hi</title><p>Hello</p></html>",
                    "mode":"markdown"
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"page","to_port":"main"}]
        }))
        .unwrap();
        legacy.validate_manual().unwrap();
        legacy.groups = tabulated.groups.clone();
        assert!(legacy.validate_manual().is_err());
        let previous: Workflow = serde_json::from_value(json!({
            "schema_version":18,"id":"review","name":"Review",
            "nodes":[
                {"id":"start","kind":"manual"},
                {"id":"review","kind":"human_input","human_input":{
                    "title":"Review draft",
                    "instructions":"Check {{input}}",
                    "require_decision":true,
                    "fields":[{"key":"notes","label":"Notes","field_type":"textarea","required":true}]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"review","to_port":"main"}]
        }))
        .unwrap();
        previous.validate_manual().unwrap();
    }

    #[test]
    fn layout_does_not_enter_executor_configuration() {
        let mut workflow = example();
        workflow.nodes[1].position = Some(Position { x: -20, y: 42 });
        assert!(workflow.validate().is_ok());
        assert_eq!(workflow.nodes[1].fields.as_ref().unwrap()["x"], json!(1));
    }

    #[test]
    fn an_output_is_cut_where_named_until_it_fits() {
        let mut payload = Payload::new();
        payload.insert("kept".into(), serde_json::json!("k".repeat(20_000)));
        payload.insert("first".into(), serde_json::json!("é".repeat(15_000)));
        payload.insert("second".into(), serde_json::json!("\n".repeat(30_000)));
        payload.insert("rows".into(), serde_json::json!(vec!["row"; 2_000]));
        let whole = payload.clone();
        // What fits is not touched.
        let mut small = Payload::new();
        small.insert("text".into(), serde_json::json!("short"));
        assert!(fit_payload(&mut small, &["text"]).is_empty());
        assert!(!small.contains_key("truncated"));

        let cut = fit_payload(&mut payload, &["missing", "first", "second", "rows"]);
        assert!(validate_payload(&payload).is_ok());
        assert_eq!(payload["kept"], whole["kept"]);
        assert_eq!(payload["truncated"], serde_json::json!(true));
        assert_eq!(payload["truncated_fields"], serde_json::json!(cut));
        // The most expendable field goes first, cut at a whole character.
        assert_eq!(cut[0], "first");
        let first = payload["first"].as_str().unwrap();
        assert!(first.chars().all(|character| character == 'é'));
        assert!(whole["first"].as_str().unwrap().starts_with(first));
        // A later field is cut only when the earlier ones were not enough.
        if payload["second"] == whole["second"] {
            assert_eq!(cut, ["first"]);
        } else {
            assert!(first.is_empty());
        }
    }

    #[test]
    fn a_list_loses_its_last_entries_and_the_rest_is_refused() {
        let mut payload = Payload::new();
        payload.insert(
            "rows".into(),
            serde_json::json!((0..20_000).collect::<Vec<u32>>()),
        );
        let cut = fit_payload(&mut payload, &["rows"]);
        assert_eq!(cut, ["rows"]);
        let rows = payload["rows"].as_array().unwrap();
        assert!(validate_payload(&payload).is_ok());
        assert!(!rows.is_empty() && rows.len() < 20_000);
        assert_eq!(rows[0], 0);
        assert_eq!(rows[rows.len() - 1], rows.len() as u64 - 1);
        // What cannot be cut is still refused.
        let mut fixed = Payload::new();
        fixed.insert("fixed".into(), serde_json::json!("f".repeat(70_000)));
        fixed.insert("text".into(), serde_json::json!("t".repeat(10)));
        fit_payload(&mut fixed, &["text"]);
        assert!(validate_payload(&fixed).is_err());
    }

    #[test]
    fn the_later_condition_tests_need_their_schema() {
        let workflow = |schema: u32, predicate: Value| {
            serde_json::from_value::<Workflow>(json!({
                "schema_version": schema, "id": "tests", "name": "tests",
                "nodes": [
                    { "id": "start", "kind": "trigger", "trigger": { "trigger_type": "manual" } },
                    { "id": "check", "kind": "condition", "predicate": predicate },
                ],
                "edges": [{ "from": "start", "from_port": "main", "to": "check", "to_port": "main" }],
            }))
            .unwrap()
            .validate_manual()
        };
        let old = json!({ "op": "eq", "path": ["a"], "value": 1 });
        let later = json!({ "op": "ne", "path": ["a"], "value": 1 });
        let group = json!({ "op": "all", "tests": [old.clone()] });
        let newest = crate::workflow_conditions::TESTS_VERSION;
        assert!(workflow(newest - 1, old.clone()).is_ok());
        assert!(workflow(newest, old).is_ok());
        for predicate in [later, group] {
            let refused = workflow(newest - 1, predicate.clone())
                .unwrap_err()
                .to_string();
            assert!(
                refused.contains(&format!("requires workflow schema_version {newest}")),
                "{refused}"
            );
            assert!(workflow(newest, predicate).is_ok());
        }
        assert!(workflow(newest, json!({ "op": "all", "tests": [] })).is_err());
    }
}
