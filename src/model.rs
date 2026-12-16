use crate::workflow_conditions::Port;
use crate::workflow_expressions::IR_VERSION as EXPRESSION_IR;
use crate::workflow_switch;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub type Payload = Map<String, Value>;

pub const MAX_NODES: usize = 100;
pub(crate) const LATEST_WORKFLOW_IR: u32 = workflow_switch::IR_VERSION;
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
    Gone,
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
            Self::Gone => formatter.write_str("run details have expired"),
            Self::Capacity => formatter.write_str("local execution queue is full"),
            Self::StaleLease => formatter.write_str("worker lease is no longer valid"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn encode(value: &impl Serialize) -> Result<String> {
    serde_json::to_string(value).map_err(|error| Error::Storage(error.to_string()))
}

pub(crate) fn decode<T: DeserializeOwned>(value: &str) -> Result<T> {
    serde_json::from_str(value).map_err(|error| Error::Storage(error.to_string()))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workflow {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignments: Option<crate::workflow_expressions::Assignments>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Payload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<crate::workflow_mcp::Preview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicate: Option<crate::workflow_conditions::Predicate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routes: Option<Vec<workflow_switch::Rule>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_port: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<usize>,
    #[serde(
        default,
        rename = "workflow_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub call_workflow: Option<String>,
    #[serde(default, rename = "revision", skip_serializing_if = "Option::is_none")]
    pub call_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Manual,
    Set,
    Transform,
    McpPure,
    Condition,
    Switch,
    Wait,
    Join,
    Batch,
    Call,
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
    pub from_port: Option<Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_port: Option<String>,
}

impl Edge {
    pub(crate) fn source_port(&self) -> Option<&str> {
        self.from_route
            .as_deref()
            .or_else(|| self.from_port.map(Port::as_str))
    }
}

pub fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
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
            3..=LATEST_WORKFLOW_IR => self.schema_version,
            _ => 1,
        };
        self.validate_version(expected_version, None)
    }

    fn validate_version(&self, expected_version: u32, fixture: Option<&str>) -> Result<()> {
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
        if self.nodes.is_empty() || self.nodes.len() > MAX_NODES || self.edges.len() >= MAX_NODES {
            return Err(Error::Invalid(
                "workflows require 1 to 100 nodes and at most 99 edges".into(),
            ));
        }

        let mut nodes = BTreeMap::new();
        let mut root = None;
        let mut has_preview = false;
        for node in &self.nodes {
            if !valid_id(&node.id) || nodes.insert(node.id.as_str(), node).is_some() {
                return Err(Error::Invalid("invalid or duplicate node id".into()));
            }
            if node.kind != NodeKind::Transform && node.assignments.is_some() {
                return Err(Error::Invalid(
                    "expression assignments require a transform node".into(),
                ));
            }
            if node.kind != NodeKind::Switch
                && (node.routes.is_some() || node.fallback_port.is_some())
            {
                return Err(Error::Invalid("named rules require a switch node".into()));
            }
            if node.kind != NodeKind::Batch
                && (node.item_path.is_some() || node.batch_size.is_some())
            {
                return Err(Error::Invalid(
                    "batch configuration requires a batch node".into(),
                ));
            }
            if node.kind != NodeKind::Call
                && (node.call_workflow.is_some() || node.call_revision.is_some())
            {
                return Err(Error::Invalid(
                    "a pinned target requires a call node".into(),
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
                (NodeKind::Set, Some(fields), None, None, None, None) => validate_payload(fields)?,
                (NodeKind::Condition, None, None, Some(predicate), None, None)
                    if expected_version >= 3 =>
                {
                    predicate.validate()?;
                }
                (NodeKind::Switch, None, None, None, None, None)
                    if expected_version >= workflow_switch::IR_VERSION =>
                {
                    let (Some(routes), Some(fallback)) =
                        (node.routes.as_deref(), node.fallback_port.as_deref())
                    else {
                        return Err(Error::Invalid(
                            "switch requires ordered routes and a fallback".into(),
                        ));
                    };
                    workflow_switch::validate(routes, fallback)?;
                }
                (NodeKind::Wait, None, None, None, Some(duration), None)
                    if expected_version >= 4
                        && (1..=crate::workflow_wait::MAX_DURATION_MS).contains(&duration) => {}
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
                (NodeKind::Transform, None, None, None, None, None)
                    if expected_version >= EXPRESSION_IR =>
                {
                    node.assignments
                        .as_ref()
                        .ok_or_else(|| {
                            Error::Invalid("transform requires expression assignments".into())
                        })?
                        .validate()?;
                }
                (NodeKind::Call, None, None, None, None, None) if expected_version >= 7 => {
                    if !node.call_workflow.as_deref().is_some_and(valid_id)
                        || !node
                            .call_revision
                            .is_some_and(|revision| (1..=9_007_199_254_740_991).contains(&revision))
                    {
                        return Err(Error::Invalid(
                            "call requires a workflow ID and an exact positive revision".into(),
                        ));
                    }
                }
                (NodeKind::McpPure, None, Some(preview), None, None, None)
                    if !has_preview && fixture.is_some() =>
                {
                    preview.validate(fixture.ok_or(Error::Forbidden)?)?;
                    has_preview = true;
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
        let root = root.ok_or_else(|| Error::Invalid("manual root is required".into()))?;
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
            let valid_port = matches!(
                (expected_version, from.kind, edge.from_port),
                (
                    3..=LATEST_WORKFLOW_IR,
                    NodeKind::Condition,
                    Some(Port::True | Port::False)
                ) | (
                    3..=LATEST_WORKFLOW_IR,
                    NodeKind::Manual | NodeKind::Set,
                    Some(Port::Main)
                ) | (4..=LATEST_WORKFLOW_IR, NodeKind::Wait, Some(Port::Main))
                    | (5..=LATEST_WORKFLOW_IR, NodeKind::Join, Some(Port::Main))
                    | (6..=LATEST_WORKFLOW_IR, NodeKind::Batch, Some(Port::Main))
                    | (7..=LATEST_WORKFLOW_IR, NodeKind::Call, Some(Port::Main))
                    | (
                        EXPRESSION_IR..=LATEST_WORKFLOW_IR,
                        NodeKind::Transform,
                        Some(Port::Main)
                    )
                    | (1 | 2, _, None)
            );
            let valid_port = match (from.kind, edge.from_route.as_deref()) {
                (NodeKind::Switch, Some(route)) => {
                    edge.from_port.is_none()
                        && (from.fallback_port.as_deref() == Some(route)
                            || from
                                .routes
                                .as_ref()
                                .is_some_and(|rules| rules.iter().any(|rule| rule.port == route)))
                }
                (_, None) => valid_port,
                _ => false,
            };
            if !valid_port {
                return Err(Error::Invalid(
                    "invalid source port for workflow version and node".into(),
                ));
            }
            let port = match (expected_version, edge.to_port.as_deref(), &to.inputs) {
                (5..=LATEST_WORKFLOW_IR, Some(port), Some(inputs))
                    if inputs.iter().any(|input| input == port) =>
                {
                    port
                }
                (5..=LATEST_WORKFLOW_IR, Some("main"), None) | (1..=4, None, _) => "main",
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
        self.nodes.iter().find(|node| node.kind == NodeKind::Manual)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publication {
    pub workflow: Workflow,
    pub expected_revision: Option<i64>,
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
    pub attempt: u32,
    pub output: Option<Payload>,
    pub failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_port: Option<Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch: Option<BatchProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_run: Option<i64>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial_target: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunView {
    pub id: i64,
    pub workflow_id: String,
    pub revision: i64,
    pub state: String,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
    pub replay_of: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partial: Option<crate::workflow_partial::PartialRunView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_delivery: Option<crate::workflow_failure_handler::Delivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_source: Option<i64>,
    pub input: Payload,
    pub output: BTreeMap<String, Payload>,
    pub steps: Vec<StepView>,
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
    pub worker: String,
    pub epoch: i64,
    pub attempt: u32,
    pub deadline_ms: i64,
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
    pub branch: Option<Port>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_first: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_next: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related_run: Option<i64>,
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
            from_route: None,
            to_port: None,
        });
        assert!(workflow.validate().is_err());
    }

    #[test]
    fn layout_does_not_enter_executor_configuration() {
        let mut workflow = example();
        workflow.nodes[1].position = Some(Position { x: -20, y: 42 });
        assert!(workflow.validate().is_ok());
        assert_eq!(workflow.nodes[1].fields.as_ref().unwrap()["x"], json!(1));
    }
}
