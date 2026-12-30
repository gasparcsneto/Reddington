//! Cloudroom-inspired permission modes for workflow execution.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id};
use crate::model_providers::contains_secret_material;
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, decode, event, finish_step, revision};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 27;
pub(crate) const DEFAULT_MODE: PermissionMode = PermissionMode::Auto;

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_permission_gates (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    mode TEXT NOT NULL CHECK(mode IN ('manual','auto','plan','full_access')),
    action_class TEXT NOT NULL CHECK(action_class IN ('safe','external','mutating')),
    state TEXT NOT NULL CHECK(state IN ('awaiting_approval','approved')),
    approved_by TEXT,
    approved_ms INTEGER,
    PRIMARY KEY (run_id, node_id),
    FOREIGN KEY (run_id, node_id) REFERENCES steps(run_id, node_id)
);
CREATE INDEX workflow_permission_pending
    ON workflow_permission_gates(run_id, state)
    WHERE state='awaiting_approval';
PRAGMA user_version=27;
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    Manual,
    #[default]
    Auto,
    Plan,
    FullAccess,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
            Self::Plan => "plan",
            Self::FullAccess => "full_access",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "manual" => Ok(Self::Manual),
            "auto" => Ok(Self::Auto),
            "plan" => Ok(Self::Plan),
            "full_access" => Ok(Self::FullAccess),
            _ => Err(Error::Invalid(
                "permission mode must be manual, auto, plan, or full_access".into(),
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionClass {
    Safe,
    External,
    Mutating,
}

impl ActionClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::External => "external",
            Self::Mutating => "mutating",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionModeUpdate {
    pub permission_mode: PermissionMode,
    pub expected_revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionModeView {
    pub workflow_id: String,
    pub revision: i64,
    pub permission_mode: PermissionMode,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlanNode {
    pub id: String,
    pub kind: NodeKind,
    pub permission_mode: PermissionMode,
    pub action_class: ActionClass,
    pub requires_approval: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classification: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locality: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switch_rules: Option<Vec<crate::workflow_switch::SwitchRule>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub switch_branches: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subworkflow_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare_candidates: Option<Vec<crate::workflow_compare::ResolvedCandidate>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ExecutionPlan {
    pub workflow_id: String,
    pub revision: i64,
    pub permission_mode: PermissionMode,
    pub dry_run: bool,
    pub nodes: Vec<PlanNode>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionGate {
    pub run_id: i64,
    pub node_id: String,
    pub mode: PermissionMode,
    pub action_class: ActionClass,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NavigatorAgent {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub available: bool,
    /// True for persisted profiles, not built-in fixture agents or ACP providers.
    pub profile: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NavigatorSkill {
    pub id: String,
    pub title: String,
    pub revision: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct NavigatorCatalog {
    pub providers: Vec<crate::model_providers::ModelProvider>,
    pub agents: Vec<NavigatorAgent>,
    pub skills: Vec<NavigatorSkill>,
    pub workflows: Vec<crate::model::WorkflowSummary>,
    #[serde(default)]
    pub routines: Vec<crate::workspace_routines::RoutineView>,
    #[serde(default)]
    pub memory: Vec<crate::workspace_memory::MemoryEntry>,
    #[serde(default)]
    pub checkpoints: Vec<crate::session_checkpoints::CheckpointView>,
    #[serde(default)]
    pub studio_skills: Vec<crate::skill_registry::StudioSkill>,
    #[serde(default)]
    pub mcp_connectors: Vec<crate::mcp_connectors::McpConnector>,
}

pub fn action_class(kind: NodeKind) -> ActionClass {
    match kind {
        NodeKind::Manual
        | NodeKind::Set
        | NodeKind::Condition
        | NodeKind::Wait
        | NodeKind::Join
        | NodeKind::Batch
        | NodeKind::Trigger
        | NodeKind::Switch => ActionClass::Safe,
        NodeKind::Llm
        | NodeKind::Agent
        | NodeKind::Subworkflow
        | NodeKind::Compare
        | NodeKind::Crew
        | NodeKind::Router => ActionClass::External,
        NodeKind::HumanInput => ActionClass::Safe,
        NodeKind::Code => ActionClass::Safe,
        NodeKind::Loop => ActionClass::Safe,
        NodeKind::Guardrail => ActionClass::Safe,
        NodeKind::Media => ActionClass::Mutating,
        NodeKind::Notify => ActionClass::External,
        NodeKind::Cache => ActionClass::Mutating,
        NodeKind::WebExtract => ActionClass::External,
        NodeKind::DataTable => ActionClass::Mutating,
        NodeKind::Http => ActionClass::External,
        NodeKind::Transform => ActionClass::Safe,
        NodeKind::Knowledge => ActionClass::Mutating,
        NodeKind::McpPure | NodeKind::McpTool => ActionClass::Mutating,
        NodeKind::Memory | NodeKind::Checkpoint => ActionClass::Mutating,
    }
}

pub fn action_class_for(node: &Node) -> ActionClass {
    if node.kind == NodeKind::Memory {
        return match node.memory.as_ref().map(|binding| binding.operation) {
            Some(
                crate::workflow_nodes::MemoryOp::Read | crate::workflow_nodes::MemoryOp::Search,
            ) => ActionClass::Safe,
            _ => ActionClass::Mutating,
        };
    }
    if node.kind == NodeKind::Http {
        return match node.http.as_ref().map(|binding| binding.method.mutating()) {
            Some(true) => ActionClass::Mutating,
            _ => ActionClass::Safe,
        };
    }
    if node.kind == NodeKind::Knowledge {
        return match node.knowledge.as_ref().map(|binding| binding.operation) {
            Some(crate::workflow_knowledge::KnowledgeOp::Search) => ActionClass::Safe,
            _ => ActionClass::Mutating,
        };
    }
    if node.kind == NodeKind::Loop {
        return match node.loop_node.as_ref().map(|binding| binding.action_kind) {
            Some(
                crate::workflow_loop::LoopActionKind::Llm
                | crate::workflow_loop::LoopActionKind::Router,
            ) => ActionClass::External,
            _ => ActionClass::Safe,
        };
    }
    if node.kind == NodeKind::Media {
        return match node.media.as_ref() {
            Some(binding)
                if binding.mode == crate::workflow_media::MediaMode::IngestKnowledge
                    || binding.auto_ingest =>
            {
                ActionClass::Mutating
            }
            _ => ActionClass::Safe,
        };
    }
    if node.kind == NodeKind::Notify {
        return match node.notify.as_ref() {
            Some(binding) if binding.channel.external() && !binding.dry_run => {
                ActionClass::External
            }
            Some(binding) if binding.channel == crate::workflow_notify::NotifyChannel::InApp => {
                ActionClass::Mutating
            }
            _ => ActionClass::Safe,
        };
    }
    if node.kind == NodeKind::Cache {
        return match node.cache.as_ref().map(|binding| binding.mode) {
            Some(
                crate::workflow_cache::CacheMode::Get | crate::workflow_cache::CacheMode::GetOrPass,
            ) => ActionClass::Safe,
            _ => ActionClass::Mutating,
        };
    }
    if node.kind == NodeKind::DataTable {
        return match node.data_table.as_ref().map(|binding| binding.operation) {
            Some(
                crate::workflow_data_table::TableOperation::Query
                | crate::workflow_data_table::TableOperation::Count,
            ) => ActionClass::Safe,
            _ => ActionClass::Mutating,
        };
    }
    if node.kind == NodeKind::WebExtract {
        return match node.web_extract.as_ref() {
            Some(binding) if binding.auto_ingest_knowledge => ActionClass::Mutating,
            Some(binding)
                if binding
                    .html_input
                    .as_deref()
                    .is_some_and(|html| !html.trim().is_empty())
                    && binding.url.trim().is_empty() =>
            {
                ActionClass::Safe
            }
            _ => ActionClass::External,
        };
    }
    action_class(node.kind)
}

pub fn workflow_mode(workflow: &Workflow) -> PermissionMode {
    workflow.permission_mode.unwrap_or(DEFAULT_MODE)
}

pub fn effective_mode(workflow: &Workflow, node: &Node) -> PermissionMode {
    node.permission_mode
        .unwrap_or_else(|| workflow_mode(workflow))
}

pub fn requires_approval(mode: PermissionMode, class: ActionClass) -> bool {
    match (mode, class) {
        (_, ActionClass::Safe) => false,
        (PermissionMode::FullAccess, _) => false,
        (PermissionMode::Plan, _) => false,
        (PermissionMode::Auto, ActionClass::External) => false,
        (PermissionMode::Auto, ActionClass::Mutating) => true,
        (PermissionMode::Manual, ActionClass::External | ActionClass::Mutating) => true,
    }
}

pub fn is_plan(mode: PermissionMode) -> bool {
    mode == PermissionMode::Plan
}

pub fn plan_workflow(workflow: &Workflow, revision: i64) -> Result<ExecutionPlan> {
    let mut remaining: Vec<&Node> = workflow.nodes.iter().collect();
    let mut ordered = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    if let Some(root) = workflow.root() {
        ordered.push(root);
        seen.insert(root.id.as_str());
    }
    while ordered.len() < workflow.nodes.len() {
        let next = remaining.iter().copied().find(|node| {
            !seen.contains(node.id.as_str())
                && workflow
                    .edges
                    .iter()
                    .filter(|edge| edge.to == node.id)
                    .all(|edge| seen.contains(edge.from.as_str()))
        });
        let Some(node) = next else {
            return Err(Error::Invalid(
                "workflow graph cannot be planned in order".into(),
            ));
        };
        seen.insert(node.id.as_str());
        ordered.push(node);
        remaining.retain(|candidate| candidate.id != node.id);
    }
    let nodes = ordered
        .into_iter()
        .map(|node| {
            let mode = effective_mode(workflow, node);
            let class = action_class_for(node);
            PlanNode {
                id: node.id.clone(),
                kind: node.kind,
                permission_mode: mode,
                action_class: class,
                requires_approval: requires_approval(mode, class)
                    || (is_plan(mode) && class != ActionClass::Safe),
                provider_id: node
                    .model
                    .as_ref()
                    .map(|binding| binding.provider_id.clone()),
                skill_id: node
                    .model
                    .as_ref()
                    .and_then(|binding| binding.skill_id.clone()),
                agent_id: node
                    .agent
                    .as_ref()
                    .and_then(|binding| binding.profile_id.clone())
                    .or_else(|| node.agent_id.clone()),
                agent_name: None,
                harness: node
                    .agent
                    .as_ref()
                    .and_then(|binding| binding.harness.clone()),
                fallback_provider_id: node
                    .agent
                    .as_ref()
                    .and_then(|binding| binding.fallback_provider_id.clone()),
                classification: None,
                locality: None,
                skill_ids: node
                    .agent
                    .as_ref()
                    .and_then(|binding| binding.skill_ids.clone()),
                switch_rules: node.switch.as_ref().map(|binding| binding.rules.clone()),
                switch_branches: node.switch.as_ref().map(|binding| binding.branches()),
                subworkflow_id: node
                    .subworkflow
                    .as_ref()
                    .map(|binding| binding.workflow_id.clone()),
                compare_strategy: node
                    .compare
                    .as_ref()
                    .map(|binding| binding.strategy.as_str().to_owned()),
                compare_candidates: None,
                pinned: crate::workflow_pin::is_pinned(node),
            }
        })
        .collect();
    Ok(ExecutionPlan {
        workflow_id: workflow.id.clone(),
        revision,
        permission_mode: workflow_mode(workflow),
        dry_run: true,
        nodes,
    })
}

fn load_workflow(tx: &Transaction<'_>, run: i64) -> Result<Workflow> {
    let (workflow_id, number): (String, i64) = tx.query_row(
        "SELECT workflow_id, revision FROM runs WHERE id=?1",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(revision(tx, &workflow_id, Some(number))?.workflow)
}

fn approved(tx: &Transaction<'_>, run: i64, node: &str) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT state FROM workflow_permission_gates WHERE run_id=?1 AND node_id=?2",
            params![run, node],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        == Some("approved"))
}

fn parent_input(
    tx: &Transaction<'_>,
    run: i64,
    node: &Node,
    parent: Option<&str>,
) -> Result<Payload> {
    if node.kind == NodeKind::Join {
        return Ok(Payload::new());
    }
    if let Some(parent) = parent {
        let output: String = tx.query_row(
            "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2 AND state='succeeded'",
            params![run, parent],
            |row| row.get(0),
        )?;
        decode(&output)
    } else {
        let input: String = tx.query_row("SELECT input FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })?;
        decode(&input)
    }
}

fn planned_output(node: &Node, mut input: Payload) -> Result<Payload> {
    input.insert("planned".into(), Value::Bool(true));
    input.insert("node_id".into(), Value::String(node.id.clone()));
    input.insert(
        "kind".into(),
        serde_json::to_value(node.kind).unwrap_or(json!("unknown")),
    );
    if let Some(binding) = &node.model {
        input.insert(
            "model_provider".into(),
            Value::String(binding.provider_id.clone()),
        );
        if let Some(skill) = &binding.skill_id {
            input.insert("skill_id".into(), Value::String(skill.clone()));
        }
    }
    if let Some(agent) = &node.agent_id {
        input.insert("agent_id".into(), Value::String(agent.clone()));
    }
    if let Some(binding) = &node.agent {
        if let Some(profile) = &binding.profile_id {
            input.insert("agent_id".into(), Value::String(profile.clone()));
        }
        if let Some(harness) = &binding.harness {
            input.insert("harness".into(), Value::String(harness.clone()));
        }
        if let Some(provider) = &binding.provider_id {
            input.insert("model_provider".into(), Value::String(provider.clone()));
        }
        if let Some(fallback) = &binding.fallback_provider_id {
            input.insert("fallback_provider".into(), Value::String(fallback.clone()));
        }
        if let Some(skills) = &binding.skill_ids {
            input.insert("skill_ids".into(), json!(skills));
        }
    }
    if let Some(binding) = &node.trigger {
        input.insert("trigger_type".into(), json!(binding.trigger_type.as_str()));
        if let Some(schedule) = &binding.schedule {
            input.insert("schedule".into(), json!(schedule));
        }
        if let Some(path) = &binding.path {
            input.insert("path".into(), json!(path));
        }
    }
    if let Some(binding) = &node.memory {
        input.insert("memory_operation".into(), json!(binding.operation.as_str()));
        input.insert("memory_namespace".into(), json!(binding.namespace));
        if let Some(key) = &binding.key {
            input.insert("memory_key".into(), json!(key));
        }
    }
    input = crate::session_checkpoints::preview_checkpoint(node, input)?;
    if node.kind == NodeKind::Switch {
        input = crate::workflow_switch::preview_switch(node, input)?;
    }
    if let Some(binding) = &node.subworkflow {
        input.insert(
            "subworkflow_id".into(),
            Value::String(binding.workflow_id.clone()),
        );
        input.insert("max_depth".into(), json!(binding.max_depth));
    }
    if let Some(binding) = &node.mcp_tool {
        input.insert(
            "mcp_connector".into(),
            Value::String(binding.connector_id.clone()),
        );
    }
    let encoded = serde_json::to_string(&input).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "planned output cannot include secret material".into(),
        ));
    }
    if crate::workflow_pin::is_pinned(node) {
        let pinned = crate::workflow_pin::pinned_payload(node)?;
        input.extend(pinned);
        input.insert("pinned".into(), Value::Bool(true));
        input.insert("planned".into(), Value::Bool(true));
    }
    crate::model::validate_payload(&input)?;
    Ok(input)
}

pub(crate) fn settle_run(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let workflow = load_workflow(tx, run)?;
    // What a run asked to stop after one node runs: that node and what leads
    // to it.
    let scope = crate::workflow_stop_after::target(tx, run)?
        .map(|node| crate::workflow_stop_after::scope(&workflow, &node));
    for _ in 0..workflow.nodes.len().saturating_mul(2).max(1) {
        let ready = {
            let mut statement = tx.prepare(
                "SELECT node_id, parent_id FROM steps
                 WHERE run_id=?1 AND state='ready' ORDER BY node_id",
            )?;
            let rows = statement.query_map([run], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if ready.is_empty() {
            break;
        }
        let mut planned = false;
        for (node_id, parent) in ready {
            let Some(node) = workflow.node(&node_id) else {
                continue;
            };
            // A deactivated node is skipped before anything else is decided
            // about it: it is not planned, approved or handed to a worker.
            if node.disabled && crate::workflow_disabled::can_deactivate(node.kind) {
                crate::workflow_disabled::settle_step(
                    tx,
                    run,
                    node,
                    parent.as_deref(),
                    now,
                    workflow.item_mode,
                )?;
                planned = true;
                break;
            }
            // A step outside what the run was asked for hands on what it
            // received, like a deactivated one. A condition, a switch or a
            // join has no single thing to hand on: it still decides, which
            // changes nothing outside the run.
            if scope
                .as_ref()
                .is_some_and(|scope| !scope.contains(&node_id))
                && crate::workflow_disabled::can_deactivate(node.kind)
            {
                crate::workflow_disabled::hand_on(
                    tx,
                    run,
                    node,
                    parent.as_deref(),
                    crate::workflow_stop_after::NOT_RUN,
                    now,
                    workflow.item_mode,
                )?;
                planned = true;
                break;
            }
            if matches!(
                node.kind,
                NodeKind::McpPure | NodeKind::Subworkflow | NodeKind::McpTool
            ) {
                continue;
            }
            let mode = effective_mode(&workflow, node);
            let class = action_class_for(node);
            if is_plan(mode) {
                let input = parent_input(tx, run, node, parent.as_deref())?;
                let mut output = if crate::workflow_pin::is_pinned(node) {
                    crate::workflow_pin::pinned_payload(node)?
                } else if node.kind == NodeKind::Compare {
                    crate::workflow_compare::planned_compare_tx(tx, &workflow, node, input, run)?
                } else if node.kind == NodeKind::Http {
                    crate::workflow_http::planned_http_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Transform {
                    crate::workflow_transform::planned_transform_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Knowledge {
                    crate::workflow_knowledge::planned_knowledge_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Crew {
                    crate::workflow_crew::planned_crew_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Router {
                    crate::workflow_router::planned_router_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::HumanInput {
                    crate::workflow_human_input::planned_human_input_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Code {
                    crate::workflow_code::planned_code_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Loop {
                    crate::workflow_loop::planned_loop_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Guardrail {
                    crate::workflow_guardrail::planned_guardrail_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Media {
                    crate::workflow_media::planned_media_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Notify {
                    crate::workflow_notify::planned_notify_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::Cache {
                    crate::workflow_cache::planned_cache_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::WebExtract {
                    crate::workflow_web_extract::planned_web_extract_tx(tx, node, input, run)?
                } else if node.kind == NodeKind::DataTable {
                    crate::workflow_data_table::planned_data_table_tx(tx, node, input, run)?
                } else {
                    planned_output(node, input)?
                };
                if crate::workflow_pin::is_pinned(node) {
                    output.insert("planned".into(), Value::Bool(true));
                    output.insert("pinned".into(), Value::Bool(true));
                }
                crate::workflow_output_schema::attach(node, &mut output)?;
                finish_step(tx, run, &node_id, &output, now)?;
                event(tx, run, Some(&node_id), "step.planned", now)?;
                planned = true;
                break;
            }
            if requires_approval(mode, class) && !approved(tx, run, &node_id)? {
                // An empty item input reaches the normal worker without preparing
                // a request. Any actual dispatch still authorizes the step.
                if workflow.item_mode
                    && node.kind == NodeKind::Http
                    && crate::workflow_items::claim_input(tx, run, node, "")?
                        .get("items")
                        .and_then(Value::as_array)
                        .is_some_and(Vec::is_empty)
                {
                    continue;
                }
                tx.execute(
                    "INSERT INTO workflow_permission_gates(run_id,node_id,mode,action_class,state)
                     VALUES(?1,?2,?3,?4,'awaiting_approval')
                     ON CONFLICT(run_id,node_id) DO UPDATE SET
                        mode=excluded.mode, action_class=excluded.action_class
                     WHERE workflow_permission_gates.state='awaiting_approval'",
                    params![run, node_id, mode.as_str(), class.as_str()],
                )?;
                tx.execute(
                    "UPDATE steps SET state='awaiting_approval' WHERE run_id=?1 AND node_id=?2 AND state='ready'",
                    params![run, node_id],
                )?;
                event(tx, run, Some(&node_id), "step.approval_required", now)?;
            }
        }
        if !planned {
            break;
        }
    }
    Ok(())
}

pub(crate) fn settle_open_runs(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let runs = {
        let mut statement = tx.prepare(
            "SELECT id FROM runs WHERE state IN ('queued','running','waiting_human') ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for run in runs {
        settle_run(tx, run, now)?;
    }
    Ok(())
}

impl SqliteStore {
    pub fn permission_mode(&self, workflow_id: &str) -> Result<PermissionModeView> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let revision = WorkflowStore::revision(self, workflow_id, None)?;
        Ok(PermissionModeView {
            workflow_id: workflow_id.to_owned(),
            revision: revision.revision,
            permission_mode: workflow_mode(&revision.workflow),
        })
    }

    pub fn update_permission_mode(
        &mut self,
        workflow_id: &str,
        update: PermissionModeUpdate,
        _actor: &str,
        _now: i64,
    ) -> Result<PermissionModeView> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let current = WorkflowStore::revision(self, workflow_id, None)?;
        if current.revision != update.expected_revision {
            return Err(Error::Conflict("workflow revision has changed".into()));
        }
        let mut workflow = current.workflow;
        workflow.permission_mode = Some(update.permission_mode);
        let saved = WorkflowStore::publish(
            self,
            crate::model::Publication {
                workflow,
                expected_revision: Some(current.revision),
                version_note: None,
            },
        )?;
        Ok(PermissionModeView {
            workflow_id: workflow_id.to_owned(),
            revision: saved.revision,
            permission_mode: workflow_mode(&saved.workflow),
        })
    }

    pub fn plan_workflow(
        &self,
        workflow_id: &str,
        revision_number: Option<i64>,
    ) -> Result<ExecutionPlan> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let revision = WorkflowStore::revision(self, workflow_id, revision_number)?;
        let mut plan = plan_workflow(&revision.workflow, revision.revision)?;
        for node in &mut plan.nodes {
            if node.kind != NodeKind::Agent {
                continue;
            }
            let Some(workflow_node) = revision.workflow.node(&node.id) else {
                continue;
            };
            if let Ok(route) = self.resolve_agent_route(&revision.workflow, workflow_node) {
                node.agent_id = route.agent_id;
                node.agent_name = Some(route.agent_name);
                node.harness = Some(route.harness);
                node.provider_id = Some(route.provider_id);
                node.fallback_provider_id = route.fallback_provider_id;
                node.classification = Some(match route.classification {
                    crate::model_providers::Classification::Standard => "standard".into(),
                    crate::model_providers::Classification::Abliterated => "abliterated".into(),
                });
                node.locality = Some(match route.locality {
                    crate::model_providers::Locality::Local => "local".into(),
                    crate::model_providers::Locality::Cloud => "cloud".into(),
                });
                node.skill_ids = Some(route.skill_ids);
                node.permission_mode = route.permission_mode;
                node.requires_approval = route.requires_approval;
            }
        }
        for node in &mut plan.nodes {
            if node.kind != NodeKind::Compare {
                continue;
            }
            let Some(workflow_node) = revision.workflow.node(&node.id) else {
                continue;
            };
            let Some(binding) = &workflow_node.compare else {
                continue;
            };
            let mut resolved = Vec::new();
            for candidate in &binding.candidates {
                if let Ok(item) =
                    self.resolve_candidate(&revision.workflow, workflow_node, candidate)
                {
                    resolved.push(item);
                }
            }
            node.compare_strategy = Some(binding.strategy.as_str().to_owned());
            node.compare_candidates = Some(resolved);
        }
        for node in &mut plan.nodes {
            if node.kind != NodeKind::Subworkflow {
                continue;
            }
            let Some(workflow_node) = revision.workflow.node(&node.id) else {
                continue;
            };
            if let Ok((_, trace)) = crate::workflow_subworkflow::expand_plan(
                self,
                &revision.workflow,
                workflow_node,
                std::slice::from_ref(&revision.workflow.id),
                1,
            ) {
                node.subworkflow_id = Some(trace.workflow_id);
            }
        }
        Ok(plan)
    }

    pub fn permission_gates(&self, run_id: i64) -> Result<Vec<PermissionGate>> {
        let mut statement = self.connection.prepare(
            "SELECT run_id, node_id, mode, action_class, state, approved_by
             FROM workflow_permission_gates WHERE run_id=?1 ORDER BY node_id",
        )?;
        let rows = statement.query_map([run_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut gates = Vec::new();
        for row in rows {
            let (run_id, node_id, mode, action_class, state, approved_by) = row?;
            gates.push(PermissionGate {
                run_id,
                node_id,
                mode: PermissionMode::parse(&mode)?,
                action_class: match action_class.as_str() {
                    "safe" => ActionClass::Safe,
                    "external" => ActionClass::External,
                    "mutating" => ActionClass::Mutating,
                    _ => {
                        return Err(Error::Storage("invalid permission action class".into()));
                    }
                },
                state,
                approved_by,
            });
        }
        Ok(gates)
    }

    pub fn approve_permission_gate(
        &mut self,
        run_id: i64,
        node_id: &str,
        actor: &str,
        now: i64,
    ) -> Result<PermissionGate> {
        if !valid_id(node_id) || !valid_id(actor) {
            return Err(Error::Invalid("invalid approval target".into()));
        }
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
        tx.execute(
            "UPDATE workflow_permission_gates
             SET state='approved', approved_by=?3, approved_ms=?4
             WHERE run_id=?1 AND node_id=?2",
            params![run_id, node_id, actor, now],
        )?;
        tx.execute(
            "UPDATE steps SET state='ready', ready_ms=?3
             WHERE run_id=?1 AND node_id=?2 AND state='awaiting_approval'",
            params![run_id, node_id, now],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,operator) VALUES(?1,?2,'step.permission_approved',?3,?4)",
            params![run_id, node_id, now, actor],
        )?;
        settle_run(&tx, run_id, now)?;
        tx.commit()?;
        self.refresh_delegation_traces(run_id, now)?;
        self.permission_gates(run_id)?
            .into_iter()
            .find(|gate| gate.node_id == node_id)
            .ok_or(Error::NotFound)
    }

    pub fn published_skill_catalog(&self) -> Result<Vec<NavigatorSkill>> {
        let mut statement = self.connection.prepare(
            "SELECT publication.skill_id, revision.title, publication.revision
             FROM skill_publications AS publication
             JOIN skill_revisions AS revision
               ON revision.skill_id=publication.skill_id
              AND revision.revision=publication.revision
              AND revision.package_sha256=publication.package_sha256
             ORDER BY publication.skill_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(NavigatorSkill {
                id: row.get(0)?,
                title: row.get(1)?,
                revision: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn navigator_catalog(&self) -> Result<NavigatorCatalog> {
        self.navigator_catalog_in(crate::studio_workspaces::DEFAULT_WORKSPACE)
    }

    pub fn navigator_catalog_in(&self, workspace_id: &str) -> Result<NavigatorCatalog> {
        let workspace_id = crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let providers = self.list_model_providers()?;
        let mut agents = vec![NavigatorAgent {
            id: "local".into(),
            name: "Local agent".into(),
            kind: "deterministic".into(),
            available: true,
            profile: false,
        }];
        for provider in &providers {
            if provider.kind == crate::model_providers::ProviderKind::Acp {
                agents.push(NavigatorAgent {
                    id: provider.id.clone(),
                    name: provider.name.clone(),
                    kind: "hermes_acp".into(),
                    available: provider.enabled,
                    profile: false,
                });
            }
        }
        agents.push(NavigatorAgent {
            id: "delegation.text.uppercase".into(),
            name: "Delegate text.uppercase".into(),
            kind: "delegation".into(),
            available: true,
            profile: false,
        });
        agents.push(NavigatorAgent {
            id: "delegation.math.sum".into(),
            name: "Delegate math.sum".into(),
            kind: "delegation".into(),
            available: true,
            profile: false,
        });
        if !agents.iter().any(|agent| agent.kind == "hermes_acp") {
            agents.push(NavigatorAgent {
                id: "hermes-acp".into(),
                name: "Hermes ACP".into(),
                kind: "hermes_acp".into(),
                available: false,
                profile: false,
            });
        }
        for profile in self.list_agent_profiles()? {
            agents.push(NavigatorAgent {
                id: profile.id,
                name: profile.name,
                kind: profile.harness,
                available: profile.enabled,
                profile: true,
            });
        }
        Ok(NavigatorCatalog {
            providers,
            agents,
            skills: self.published_skill_catalog()?,
            workflows: self.workflows_in_workspace(&workspace_id)?,
            routines: self.list_workspace_routines_in(&workspace_id)?,
            memory: self.list_workspace_memory(&crate::workspace_memory::MemoryQuery {
                limit: Some(50),
                workspace_id: Some(workspace_id.clone()),
                ..crate::workspace_memory::MemoryQuery::default()
            })?,
            checkpoints: self.list_session_checkpoints(
                &crate::session_checkpoints::CheckpointQuery {
                    limit: Some(50),
                    workspace_id: Some(workspace_id),
                    ..crate::session_checkpoints::CheckpointQuery::default()
                },
            )?,
            studio_skills: self.list_studio_skills(&crate::skill_registry::SkillQuery::default())?,
            mcp_connectors: self
                .list_mcp_connectors(&crate::mcp_connectors::ConnectorQuery::default())?,
        })
    }

    pub fn authorize_agent_dispatch(&self, run_id: i64, node_id: &str) -> Result<()> {
        self.authorize_llm_dispatch(run_id, node_id)
    }

    pub fn authorize_llm_dispatch(&self, run_id: i64, node_id: &str) -> Result<()> {
        let (workflow_id, revision_number): (String, i64) = self.connection.query_row(
            "SELECT workflow_id, revision FROM runs WHERE id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let workflow = WorkflowStore::revision(self, &workflow_id, Some(revision_number))?.workflow;
        let node = workflow
            .node(node_id)
            .ok_or_else(|| Error::Storage("node not in revision".into()))?;
        let mode = effective_mode(&workflow, node);
        if is_plan(mode) {
            return Err(Error::Forbidden);
        }
        if requires_approval(mode, action_class_for(node)) {
            let approved = self
                .connection
                .query_row(
                    "SELECT state FROM workflow_permission_gates WHERE run_id=?1 AND node_id=?2",
                    params![run_id, node_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .as_deref()
                == Some("approved");
            if !approved {
                return Err(Error::Forbidden);
            }
        }
        Ok(())
    }
}

pub fn workflow_blocks_execution(workflow: &Workflow) -> bool {
    is_plan(workflow_mode(workflow))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn workflow(mode: Option<&str>, node_mode: Option<&str>) -> Workflow {
        let mut value = json!({
            "schema_version": 7,
            "id": "ask",
            "name": "Ask",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "model", "kind": "llm", "model": {"provider_id": "llama-local", "prompt": "Hello"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "model", "to_port": "main"}]
        });
        if let Some(mode) = mode {
            value["permission_mode"] = json!(mode);
        }
        if let Some(mode) = node_mode {
            value["nodes"][1]["permission_mode"] = json!(mode);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn defaults_to_auto_and_honors_per_node_overrides() {
        let workflow = workflow(None, None);
        assert_eq!(workflow_mode(&workflow), PermissionMode::Auto);
        assert!(!requires_approval(
            effective_mode(&workflow, workflow.node("model").unwrap()),
            ActionClass::External
        ));

        let manual = self::workflow(Some("manual"), None);
        assert!(requires_approval(
            effective_mode(&manual, manual.node("model").unwrap()),
            ActionClass::External
        ));

        let overridden = self::workflow(Some("auto"), Some("manual"));
        assert_eq!(
            effective_mode(&overridden, overridden.node("model").unwrap()),
            PermissionMode::Manual
        );
        assert!(requires_approval(
            effective_mode(&overridden, overridden.node("model").unwrap()),
            ActionClass::External
        ));
    }

    #[test]
    fn four_modes_classify_external_and_mutating_actions() {
        assert!(requires_approval(
            PermissionMode::Manual,
            ActionClass::External
        ));
        assert!(requires_approval(
            PermissionMode::Manual,
            ActionClass::Mutating
        ));
        assert!(!requires_approval(
            PermissionMode::Auto,
            ActionClass::External
        ));
        assert!(requires_approval(
            PermissionMode::Auto,
            ActionClass::Mutating
        ));
        assert!(!requires_approval(
            PermissionMode::FullAccess,
            ActionClass::Mutating
        ));
        assert!(!requires_approval(
            PermissionMode::Plan,
            ActionClass::External
        ));
        assert!(!requires_approval(PermissionMode::Auto, ActionClass::Safe));
    }

    #[test]
    fn plan_lists_nodes_providers_and_required_approvals() {
        let workflow = workflow(Some("plan"), None);
        let plan = plan_workflow(&workflow, 3).unwrap();
        assert!(plan.dry_run);
        assert_eq!(plan.nodes.len(), 2);
        assert_eq!(plan.nodes[1].provider_id.as_deref(), Some("llama-local"));
        assert!(plan.nodes[1].requires_approval);
        let encoded = serde_json::to_string(&plan).unwrap();
        assert!(!encoded.contains("api_key"));
        assert!(!contains_secret_material(&encoded));
    }
}
