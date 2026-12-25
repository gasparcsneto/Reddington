//! Schema-11 composable subworkflow invocation with cycle and depth guards.
use crate::model::{
    Error, Node, NodeKind, Payload, Result, Workflow, payload_at_path, valid_id, valid_payload_path,
};
use crate::permission::{PermissionMode, effective_mode, is_plan, plan_workflow};
use crate::ports::WorkflowStore;
use crate::sqlite::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const IR_VERSION: u32 = 11;
pub const DEFAULT_MAX_DEPTH: u32 = 4;
pub const MAX_DEPTH: u32 = 8;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubworkflowBinding {
    pub workflow_id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub input_map: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
    #[serde(default = "default_depth")]
    pub max_depth: u32,
}

fn default_depth() -> u32 {
    DEFAULT_MAX_DEPTH
}

impl SubworkflowBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.workflow_id) {
            return Err(Error::Invalid("invalid subworkflow id".into()));
        }
        if !(1..=MAX_DEPTH).contains(&self.max_depth) {
            return Err(Error::Invalid(
                "subworkflow max_depth must be between 1 and 8".into(),
            ));
        }
        if self.input_map.len() > 32 {
            return Err(Error::Invalid(
                "subworkflow input maps accept at most 32 fields".into(),
            ));
        }
        for (key, path) in &self.input_map {
            if !valid_id(key) || !valid_payload_path(path) {
                return Err(Error::Invalid("invalid subworkflow input mapping".into()));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubworkflowStepTrace {
    pub id: String,
    pub kind: NodeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubworkflowTrace {
    pub run_id: i64,
    pub node_id: String,
    pub workflow_id: String,
    pub revision: i64,
    pub depth: u32,
    pub permission_mode: PermissionMode,
    pub status: String,
    pub steps: Vec<SubworkflowStepTrace>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Payload>,
}

pub fn map_inputs(binding: &SubworkflowBinding, input: &Payload) -> Result<Payload> {
    if binding.input_map.is_empty() {
        return Ok(input.clone());
    }
    let mut mapped = Payload::new();
    for (key, path) in &binding.input_map {
        let value = payload_at_path(input, path).cloned().ok_or_else(|| {
            Error::Invalid(format!("subworkflow input path for {key} is missing"))
        })?;
        mapped.insert(key.clone(), value);
    }
    Ok(mapped)
}

fn child_mode(parent: &Workflow, node: &Node, binding: &SubworkflowBinding) -> PermissionMode {
    binding
        .permission_mode
        .unwrap_or_else(|| effective_mode(parent, node))
}

pub fn expand_plan(
    store: &SqliteStore,
    parent: &Workflow,
    node: &Node,
    stack: &[String],
    depth: u32,
) -> Result<(Payload, SubworkflowTrace)> {
    let binding = node
        .subworkflow
        .as_ref()
        .ok_or_else(|| Error::Invalid("subworkflow nodes require a binding".into()))?;
    binding.validate()?;
    if stack.iter().any(|id| id == &binding.workflow_id) || parent.id == binding.workflow_id {
        return Err(Error::Invalid(
            "subworkflow invocation would create a cycle".into(),
        ));
    }
    if depth > binding.max_depth {
        return Err(Error::Invalid(
            "subworkflow invocation exceeded the max depth".into(),
        ));
    }
    let revision = store.revision(&binding.workflow_id, None)?;
    let mut child = revision.workflow;
    child.permission_mode = Some(child_mode(parent, node, binding));
    let plan = plan_workflow(&child, revision.revision)?;
    let mut steps = Vec::new();
    for plan_node in &plan.nodes {
        steps.push(SubworkflowStepTrace {
            id: plan_node.id.clone(),
            kind: plan_node.kind,
            branch: None,
        });
        if plan_node.kind == NodeKind::Subworkflow
            && let Some(child_node) = child.node(&plan_node.id)
        {
            let mut next_stack = stack.to_vec();
            next_stack.push(parent.id.clone());
            let (_, nested) = expand_plan(store, &child, child_node, &next_stack, depth + 1)?;
            steps.extend(nested.steps.into_iter().map(|step| SubworkflowStepTrace {
                id: format!("{}.{}", plan_node.id, step.id),
                kind: step.kind,
                branch: step.branch,
            }));
        }
    }
    let mut output = Payload::new();
    output.insert("planned".into(), Value::Bool(true));
    output.insert(
        "subworkflow_id".into(),
        Value::String(binding.workflow_id.clone()),
    );
    output.insert("subworkflow_revision".into(), json!(revision.revision));
    output.insert(
        "subworkflow_steps".into(),
        serde_json::to_value(&steps).unwrap_or(Value::Array(Vec::new())),
    );
    Ok((
        output,
        SubworkflowTrace {
            run_id: 0,
            node_id: node.id.clone(),
            workflow_id: binding.workflow_id.clone(),
            revision: revision.revision,
            depth,
            permission_mode: child.permission_mode.unwrap_or(PermissionMode::Plan),
            status: "planned".into(),
            steps,
            output: None,
        },
    ))
}

fn execute_pure_graph(
    store: &mut SqliteStore,
    workflow: &Workflow,
    input: Payload,
    stack: &[String],
    depth: u32,
    plan: bool,
) -> Result<(Payload, Vec<SubworkflowStepTrace>)> {
    let mut values: BTreeMap<String, Payload> = BTreeMap::new();
    let mut skipped = std::collections::BTreeSet::new();
    let mut steps = Vec::new();
    let root = workflow
        .root()
        .ok_or_else(|| Error::Invalid("subworkflow is missing a root node".into()))?;
    let mut pending = vec![root.id.clone()];
    let mut last = input.clone();
    while let Some(node_id) = pending.pop() {
        if skipped.contains(&node_id) {
            continue;
        }
        let node = workflow
            .node(&node_id)
            .ok_or_else(|| Error::Storage("subworkflow node is missing".into()))?;
        let parent_input = workflow
            .edges
            .iter()
            .find(|edge| edge.to == node.id)
            .and_then(|edge| values.get(&edge.from).cloned())
            .unwrap_or_else(|| input.clone());
        let mut output = parent_input;
        let mut branch = None;
        if crate::workflow_pin::is_pinned(node) {
            output = crate::workflow_pin::pinned_payload(node)?;
        } else {
            match node.kind {
                NodeKind::Manual
                | NodeKind::Trigger
                | NodeKind::Wait
                | NodeKind::Join
                | NodeKind::Batch => {}
                NodeKind::Set => {
                    if let Some(fields) = &node.fields {
                        output.extend(fields.clone());
                    }
                }
                NodeKind::Condition => {
                    if let Some(predicate) = &node.predicate {
                        let port = if predicate_matches(predicate, &output) {
                            "true"
                        } else {
                            "false"
                        };
                        branch = Some(port.to_string());
                    }
                }
                NodeKind::Switch => {
                    if let Some(binding) = &node.switch {
                        let (selected, _) = binding.select(&output);
                        output = crate::workflow_switch::preview_switch(node, output)?;
                        branch = Some(selected);
                    }
                }
                NodeKind::Llm
                | NodeKind::Agent
                | NodeKind::Compare
                | NodeKind::Crew
                | NodeKind::Router
                | NodeKind::HumanInput => {
                    if plan {
                        output.insert("planned".into(), Value::Bool(true));
                    } else {
                        output.insert(
                            "reply".into(),
                            Value::String("subworkflow local reply".into()),
                        );
                    }
                }
                NodeKind::Memory
                | NodeKind::Checkpoint
                | NodeKind::McpPure
                | NodeKind::McpTool
                | NodeKind::Http => {
                    if plan {
                        output.insert("planned".into(), Value::Bool(true));
                    }
                }
                NodeKind::Transform => {
                    if let Some(binding) = &node.transform {
                        let vars = store.vars_for_workflow(&workflow.id).unwrap_or_default();
                        output =
                            crate::workflow_transform::apply_transform(binding, &vars, &output)?;
                    }
                    if plan {
                        output.insert("planned".into(), Value::Bool(true));
                    }
                }
                NodeKind::Knowledge => {
                    if plan {
                        output.insert("planned".into(), Value::Bool(true));
                    }
                }
                NodeKind::Code => {
                    if let Some(binding) = &node.code {
                        let vars = store.vars_for_workflow(&workflow.id).unwrap_or_default();
                        output = crate::workflow_code::apply_code(binding, &vars, &output, plan)?;
                    }
                }
                NodeKind::Loop => {
                    if let Some(binding) = &node.loop_node {
                        let vars = store.vars_for_workflow(&workflow.id).unwrap_or_default();
                        output = crate::workflow_loop::apply_loop(binding, &vars, &output, plan)?;
                    }
                }
                NodeKind::Guardrail => {
                    if let Some(binding) = &node.guardrail {
                        output =
                            crate::workflow_guardrail::apply_guardrail(binding, &output, plan)?;
                    }
                }
                NodeKind::Media => {
                    if let Some(binding) = &node.media {
                        let workspace_id = store
                            .workflow_workspace_id(&workflow.id)
                            .unwrap_or_else(|_| {
                                crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned()
                            });
                        output = crate::workflow_media::apply_media(
                            store,
                            binding,
                            &output,
                            &workspace_id,
                            plan,
                        )?;
                    }
                }
                NodeKind::Notify => {
                    if plan {
                        output.insert("planned".into(), Value::Bool(true));
                    }
                }
                NodeKind::Cache => {
                    if let Some(binding) = &node.cache {
                        let workspace_id = store
                            .workflow_workspace_id(&workflow.id)
                            .unwrap_or_else(|_| {
                                crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned()
                            });
                        output = crate::workflow_cache::apply_cache(
                            store,
                            binding,
                            &output,
                            &workspace_id,
                            Some(&workflow.id),
                            plan,
                        )?;
                    }
                }
                NodeKind::WebExtract => {
                    if plan {
                        output.insert("planned".into(), serde_json::Value::Bool(true));
                    }
                }
                NodeKind::DataTable => {
                    if let Some(binding) = &node.data_table {
                        let workspace_id = store
                            .workflow_workspace_id(&workflow.id)
                            .unwrap_or_else(|_| {
                                crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned()
                            });
                        output = crate::workflow_data_table::apply_data_table(
                            store,
                            binding,
                            &output,
                            &workspace_id,
                            Some(&workflow.id),
                            plan,
                        )?;
                    }
                }
                NodeKind::Subworkflow => {
                    let nested_binding = node.subworkflow.as_ref().ok_or_else(|| {
                        Error::Invalid("subworkflow nodes require a binding".into())
                    })?;
                    if stack.iter().any(|id| id == &nested_binding.workflow_id)
                        || workflow.id == nested_binding.workflow_id
                    {
                        return Err(Error::Invalid(
                            "subworkflow invocation would create a cycle".into(),
                        ));
                    }
                    if depth + 1 > nested_binding.max_depth {
                        return Err(Error::Invalid(
                            "subworkflow invocation exceeded the max depth".into(),
                        ));
                    }
                    let nested = store.revision(&nested_binding.workflow_id, None)?;
                    let mapped = map_inputs(nested_binding, &output)?;
                    let mut next_stack = stack.to_vec();
                    next_stack.push(workflow.id.clone());
                    let nested_plan = plan
                        || is_plan(child_mode(workflow, node, nested_binding))
                        || is_plan(
                            nested
                                .workflow
                                .permission_mode
                                .unwrap_or(PermissionMode::Auto),
                        );
                    let (nested_output, nested_steps) = execute_pure_graph(
                        store,
                        &nested.workflow,
                        mapped,
                        &next_stack,
                        depth + 1,
                        nested_plan,
                    )?;
                    output.extend(nested_output);
                    steps.extend(nested_steps);
                }
            }
        }
        crate::model::validate_payload(&output)?;
        last = output.clone();
        values.insert(node.id.clone(), output);
        steps.push(SubworkflowStepTrace {
            id: node.id.clone(),
            kind: node.kind,
            branch: branch.clone(),
        });
        for edge in workflow.edges.iter().filter(|edge| edge.from == node.id) {
            let port = edge
                .from_port
                .as_ref()
                .map(|port| port.as_str())
                .unwrap_or("main");
            let selected = branch.as_deref().unwrap_or("main");
            if node.kind == NodeKind::Condition || node.kind == NodeKind::Switch {
                if port == selected {
                    pending.push(edge.to.clone());
                } else {
                    skip_descendants(workflow, &edge.to, &mut skipped);
                }
            } else {
                pending.push(edge.to.clone());
            }
        }
    }
    Ok((last, steps))
}

fn skip_descendants(
    workflow: &Workflow,
    start: &str,
    skipped: &mut std::collections::BTreeSet<String>,
) {
    let mut pending = vec![start.to_owned()];
    while let Some(id) = pending.pop() {
        if !skipped.insert(id.clone()) {
            continue;
        }
        pending.extend(
            workflow
                .edges
                .iter()
                .filter(|edge| edge.from == id)
                .map(|edge| edge.to.clone()),
        );
    }
}

fn predicate_matches(predicate: &crate::workflow_conditions::Predicate, input: &Payload) -> bool {
    use crate::workflow_conditions::Predicate;
    let path = match predicate {
        Predicate::Exists { path }
        | Predicate::Eq { path, .. }
        | Predicate::Gt { path, .. }
        | Predicate::Lt { path, .. } => path,
    };
    let found = payload_at_path(input, path);
    match (predicate, found) {
        (Predicate::Exists { .. }, Some(_)) => true,
        (Predicate::Eq { value, .. }, Some(found)) => found == value,
        (Predicate::Gt { value, .. }, Some(found)) => found.as_i64().is_some_and(|n| n > *value),
        (Predicate::Lt { value, .. }, Some(found)) => found.as_i64().is_some_and(|n| n < *value),
        _ => false,
    }
}

impl SqliteStore {
    pub fn execute_subworkflow_claim(
        &mut self,
        claim: &crate::model::Claim,
        now: i64,
    ) -> Result<()> {
        let binding = claim
            .node
            .subworkflow
            .as_ref()
            .ok_or_else(|| Error::Invalid("subworkflow nodes require a binding".into()))?
            .clone();
        let view = crate::ports::ExecutionQueue::run(self, claim.run_id)?;
        let parent =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let plan = is_plan(effective_mode(&parent, &claim.node))
            || is_plan(child_mode(&parent, &claim.node, &binding));
        let outcome = (|| {
            binding.validate()?;
            if binding.workflow_id == parent.id {
                return Err(Error::Invalid(
                    "subworkflow invocation would create a cycle".into(),
                ));
            }
            let revision = WorkflowStore::revision(self, &binding.workflow_id, None)?;
            let mapped = map_inputs(&binding, &claim.input)?;
            let stack = vec![parent.id.clone()];
            if plan {
                let (mut output, trace) = expand_plan(self, &parent, &claim.node, &stack, 1)?;
                output = claim.input.clone().into_iter().chain(output).collect();
                self.record_subworkflow_trace(claim.run_id, &trace, now)?;
                crate::model::validate_payload(&output)?;
                return Ok(output);
            }
            let (child_output, steps) =
                execute_pure_graph(self, &revision.workflow, mapped, &stack, 1, false)?;
            let mut output = claim.input.clone();
            output.extend(child_output);
            output.insert(
                "subworkflow_id".into(),
                Value::String(binding.workflow_id.clone()),
            );
            let trace = SubworkflowTrace {
                run_id: claim.run_id,
                node_id: claim.node.id.clone(),
                workflow_id: binding.workflow_id.clone(),
                revision: revision.revision,
                depth: 1,
                permission_mode: child_mode(&parent, &claim.node, &binding),
                status: "succeeded".into(),
                steps,
                output: Some(output.clone()),
            };
            self.record_subworkflow_trace(claim.run_id, &trace, now)?;
            crate::model::validate_payload(&output)?;
            Ok(output)
        })();
        match outcome {
            Ok(output) => crate::ports::ExecutionQueue::finish(self, claim, &output, now),
            Err(_) => crate::ports::ExecutionQueue::fail(
                self,
                claim,
                crate::ports::Failure::InvalidOutput,
                now,
            ),
        }
    }

    fn record_subworkflow_trace(
        &mut self,
        run_id: i64,
        trace: &SubworkflowTrace,
        now: i64,
    ) -> Result<()> {
        let steps = serde_json::to_string(&trace.steps)
            .map_err(|_| Error::Storage("subworkflow trace could not be encoded".into()))?;
        let output = trace
            .output
            .as_ref()
            .map(crate::sqlite::encode)
            .transpose()?;
        self.connection.execute(
            "INSERT INTO workflow_subworkflow_traces(run_id,node_id,workflow_id,revision,depth,permission_mode,status,steps,output,created_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(run_id,node_id) DO UPDATE SET
                workflow_id=excluded.workflow_id, revision=excluded.revision, depth=excluded.depth,
                permission_mode=excluded.permission_mode, status=excluded.status, steps=excluded.steps,
                output=excluded.output, created_ms=excluded.created_ms",
            rusqlite::params![
                run_id,
                trace.node_id,
                trace.workflow_id,
                trace.revision,
                trace.depth,
                trace.permission_mode.as_str(),
                trace.status,
                steps,
                output,
                now
            ],
        )?;
        Ok(())
    }

    pub fn list_switch_traces(&self, run_id: i64) -> Result<Vec<Value>> {
        let mut statement = self.connection.prepare(
            "SELECT node_id,branch,matched_rule,rules FROM workflow_switch_traces WHERE run_id=?1 ORDER BY node_id",
        )?;
        let rows = statement.query_map([run_id], |row| {
            let rules: String = row.get(3)?;
            Ok(json!({
                "node_id": row.get::<_, String>(0)?,
                "branch": row.get::<_, String>(1)?,
                "matched_rule": row.get::<_, Option<i64>>(2)?,
                "rules": serde_json::from_str::<Value>(&rules).unwrap_or(Value::Array(Vec::new())),
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_subworkflow_traces(&self, run_id: i64) -> Result<Vec<SubworkflowTrace>> {
        let mut statement = self.connection.prepare(
            "SELECT run_id,node_id,workflow_id,revision,depth,permission_mode,status,steps,output
             FROM workflow_subworkflow_traces WHERE run_id=?1 ORDER BY node_id",
        )?;
        let rows = statement.query_map([run_id], |row| {
            let mode: String = row.get(5)?;
            let steps: String = row.get(7)?;
            let output: Option<String> = row.get(8)?;
            Ok(SubworkflowTrace {
                run_id: row.get(0)?,
                node_id: row.get(1)?,
                workflow_id: row.get(2)?,
                revision: row.get(3)?,
                depth: row.get::<_, i64>(4)? as u32,
                permission_mode: PermissionMode::parse(&mode).unwrap_or(PermissionMode::Auto),
                status: row.get(6)?,
                steps: serde_json::from_str(&steps).unwrap_or_default(),
                output: output.and_then(|value| serde_json::from_str(&value).ok()),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

pub fn preview_subworkflow(
    store: &SqliteStore,
    workflow: &Workflow,
    node: &Node,
    input: Payload,
) -> Result<Payload> {
    let (expanded, _) = expand_plan(store, workflow, node, std::slice::from_ref(&workflow.id), 1)?;
    let mut output = input;
    output.extend(expanded);
    Ok(output)
}
