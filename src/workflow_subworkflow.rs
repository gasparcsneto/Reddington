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
    /// The real child run behind this invocation (absent for plan previews).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_run_id: Option<i64>,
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
            child_run_id: None,
        },
    ))
}

pub(crate) const SCHEMA_VERSION: i64 = 53;
const _: () = assert!(SCHEMA_VERSION > crate::studio_chat::SCHEMA_VERSION);
const RESUME_BATCH: u32 = 32;

/// Links a sleeping parent `subworkflow` step to the real child run it started.
pub(crate) fn migrate(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workflow_subworkflow_children (
            parent_run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            epoch INTEGER NOT NULL,
            child_run_id INTEGER NOT NULL UNIQUE,
            depth INTEGER NOT NULL CHECK(depth >= 1),
            state TEXT NOT NULL CHECK(state IN ('pending','resumed','failed','cancelled')),
            created_ms INTEGER NOT NULL,
            PRIMARY KEY (parent_run_id, node_id)
        );
        CREATE INDEX IF NOT EXISTS workflow_subworkflow_children_pending
            ON workflow_subworkflow_children(child_run_id) WHERE state='pending';
        PRAGMA user_version=53;",
    )?;
    Ok(())
}

/// Workflow ids of every ancestor run (nearest first) and the depth of `run_id` itself.
fn ancestry(connection: &rusqlite::Connection, run_id: i64) -> Result<(Vec<String>, u32)> {
    let mut stack = Vec::new();
    let mut depth = 0;
    let mut current = run_id;
    for hop in 0..=MAX_DEPTH {
        let link: Option<(i64, u32)> = rusqlite::OptionalExtension::optional(connection.query_row(
            "SELECT parent_run_id,depth FROM workflow_subworkflow_children WHERE child_run_id=?1",
            [current],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ))?;
        let Some((parent, link_depth)) = link else {
            return Ok((stack, depth));
        };
        if hop == 0 {
            depth = link_depth;
        }
        stack.push(connection.query_row(
            "SELECT workflow_id FROM runs WHERE id=?1",
            [parent],
            |row| row.get(0),
        )?);
        current = parent;
    }
    Err(Error::Invalid(
        "subworkflow invocation exceeded the max depth".into(),
    ))
}

/// Cancels the child runs a run is still waiting on, recursively.
pub(crate) fn cancel_children(tx: &rusqlite::Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let mut pending = vec![run];
    let mut hops = 0;
    while let Some(parent) = pending.pop() {
        hops += 1;
        if hops > 256 {
            break;
        }
        let children = {
            let mut statement = tx.prepare(
                "SELECT child_run_id FROM workflow_subworkflow_children
                 WHERE parent_run_id=?1 AND state='pending'",
            )?;
            statement
                .query_map([parent], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        tx.execute(
            "UPDATE workflow_subworkflow_children SET state='cancelled'
             WHERE parent_run_id=?1 AND state='pending'",
            [parent],
        )?;
        for child in children {
            let open = tx.execute(
                "UPDATE runs SET state='cancelled',finished_ms=?2
                 WHERE id=?1 AND state IN ('queued','running','waiting_human')",
                rusqlite::params![child, now],
            )?;
            if open == 0 {
                continue;
            }
            tx.execute(
                "UPDATE steps SET state='cancelled',worker=NULL,deadline_ms=NULL
                 WHERE run_id=?1 AND state IN ('waiting','ready','awaiting_approval','approved','leased','sleeping','waiting_human')",
                [child],
            )?;
            crate::workflow_wait::cancel_pending(tx, child)?;
            crate::workflow_human_input::cancel_pending(tx, child)?;
            crate::run_annotations::capture_run_metadata(tx, child)?;
            crate::sqlite::event(tx, child, None, "run.cancelled", now)?;
            pending.push(child);
        }
    }
    Ok(())
}

/// Flattens a finished child run into the parent's trace, nested children included.
fn child_steps(store: &SqliteStore, view: &crate::model::RunView) -> Vec<SubworkflowStepTrace> {
    let Ok(revision) = WorkflowStore::revision(store, &view.workflow_id, Some(view.revision))
    else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    for step in view.steps.iter().filter(|step| step.state == "succeeded") {
        let Some(node) = revision.workflow.node(&step.node_id) else {
            continue;
        };
        steps.push(SubworkflowStepTrace {
            id: step.node_id.clone(),
            kind: node.kind,
            branch: step
                .chosen_port
                .as_ref()
                .map(|port| port.as_str().to_owned()),
        });
        for nested in view
            .subworkflow_traces
            .iter()
            .filter(|trace| trace.node_id == step.node_id)
        {
            steps.extend(nested.steps.iter().map(|inner| SubworkflowStepTrace {
                id: format!("{}.{}", step.node_id, inner.id),
                kind: inner.kind,
                branch: inner.branch.clone(),
            }));
        }
    }
    steps
}

impl SqliteStore {
    /// Starts the child workflow as a real run on the shared queue and parks the
    /// parent step until that run reaches a terminal state.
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
            let (mut stack, parent_depth) = ancestry(&self.connection, claim.run_id)?;
            stack.push(parent.id.clone());
            if stack.iter().any(|id| id == &binding.workflow_id) {
                return Err(Error::Invalid(
                    "subworkflow invocation would create a cycle".into(),
                ));
            }
            let depth = parent_depth + 1;
            if depth > binding.max_depth.min(MAX_DEPTH) {
                return Err(Error::Invalid(
                    "subworkflow invocation exceeded the max depth".into(),
                ));
            }
            let revision = WorkflowStore::revision(self, &binding.workflow_id, None)?;
            let mapped = map_inputs(&binding, &claim.input)?;
            if plan || crate::permission::workflow_blocks_execution(&revision.workflow) {
                let (mut output, trace) = expand_plan(self, &parent, &claim.node, &stack, depth)?;
                output = claim.input.clone().into_iter().chain(output).collect();
                self.record_subworkflow_trace(claim.run_id, &trace, now)?;
                crate::model::validate_payload(&output)?;
                return Ok(Some(output));
            }
            crate::model::validate_payload(&mapped)?;
            crate::sqlite::check_admission(&revision, None)?;
            let tx = self.write()?;
            crate::sqlite::valid_lease(&tx, claim, now)?;
            if crate::sqlite::open_run_count(&tx)? >= crate::model::MAX_OPEN_RUNS {
                return Err(Error::Capacity);
            }
            let request = crate::model::StartRun {
                stop_after: None,
                workflow_id: binding.workflow_id.clone(),
                input: mapped.clone(),
                idempotency_key: None,
                revision: Some(revision.revision),
            };
            let child = crate::sqlite::enqueue_child(
                &tx,
                &request,
                &revision,
                &crate::sqlite::encode(&mapped)?,
                now,
            )?;
            tx.execute(
                "INSERT OR REPLACE INTO workflow_subworkflow_children(
                    parent_run_id,node_id,epoch,child_run_id,depth,state,created_ms
                 ) VALUES (?1,?2,?3,?4,?5,'pending',?6)",
                rusqlite::params![claim.run_id, claim.node.id, claim.epoch, child, depth, now],
            )?;
            tx.execute(
                "UPDATE steps SET state='sleeping',worker=NULL,deadline_ms=NULL,failure=NULL
                 WHERE run_id=?1 AND node_id=?2",
                rusqlite::params![claim.run_id, claim.node.id],
            )?;
            tx.execute(
                "INSERT INTO events(run_id,node_id,kind,time_ms,worker)
                 VALUES (?1,?2,'step.subworkflow_started',?3,?4)",
                rusqlite::params![claim.run_id, claim.node.id, now, claim.worker],
            )?;
            tx.commit()?;
            Ok(None)
        })();
        match outcome {
            Ok(Some(output)) => crate::ports::ExecutionQueue::finish(self, claim, &output, now),
            Ok(None) => Ok(()),
            Err(_) => crate::ports::ExecutionQueue::fail(
                self,
                claim,
                crate::ports::Failure::InvalidOutput,
                now,
            ),
        }
    }

    /// Settles parent steps whose child run finished: merges the child's output on
    /// success, fails the parent step when the child dead-lettered or was cancelled.
    pub(crate) fn resume_subworkflows(&mut self, now: i64) -> Result<()> {
        let due = {
            let mut statement = self.connection.prepare(
                "SELECT c.parent_run_id,c.node_id,c.child_run_id,c.depth FROM workflow_subworkflow_children c
                 JOIN runs child ON child.id=c.child_run_id
                      AND child.state NOT IN ('queued','running','waiting_human')
                 JOIN runs parent ON parent.id=c.parent_run_id
                      AND parent.state IN ('queued','running','waiting_human')
                 JOIN steps s ON s.run_id=c.parent_run_id AND s.node_id=c.node_id
                      AND s.state='sleeping' AND s.epoch=c.epoch
                 WHERE c.state='pending' ORDER BY c.child_run_id LIMIT ?1",
            )?;
            statement
                .query_map([RESUME_BATCH], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, u32>(3)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (parent_run, node_id, child_run, depth) in due {
            let child = crate::ports::ExecutionQueue::run(self, child_run)?;
            let parent_view = crate::ports::ExecutionQueue::run(self, parent_run)?;
            let parent = WorkflowStore::revision(
                self,
                &parent_view.workflow_id,
                Some(parent_view.revision),
            )?
            .workflow;
            let Some(node) = parent.node(&node_id).cloned() else {
                continue;
            };
            let input: Payload = {
                let encoded: String = self.connection.query_row(
                    "SELECT COALESCE(
                        (SELECT p.output FROM steps p WHERE p.run_id=s.run_id AND p.node_id=s.parent_id
                                AND p.state='succeeded'),
                        (SELECT r.input FROM runs r WHERE r.id=s.run_id))
                     FROM steps s WHERE s.run_id=?1 AND s.node_id=?2",
                    rusqlite::params![parent_run, node_id],
                    |row| row.get(0),
                )?;
                crate::sqlite::decode(&encoded)?
            };
            let succeeded = child.state == "succeeded";
            let mut output = input.clone();
            for leaf in child.output.values() {
                output.extend(leaf.clone());
            }
            output.insert(
                "subworkflow_id".into(),
                Value::String(child.workflow_id.clone()),
            );
            output.insert("subworkflow_run_id".into(), json!(child_run));
            let succeeded = succeeded && crate::model::validate_payload(&output).is_ok();
            let mode = node
                .subworkflow
                .as_ref()
                .map(|binding| child_mode(&parent, &node, binding))
                .unwrap_or(PermissionMode::Auto);
            let trace = SubworkflowTrace {
                run_id: parent_run,
                node_id: node_id.clone(),
                workflow_id: child.workflow_id.clone(),
                revision: child.revision,
                depth,
                permission_mode: mode,
                status: if succeeded { "succeeded" } else { "failed" }.into(),
                steps: child_steps(self, &child),
                output: succeeded.then(|| output.clone()),
                child_run_id: Some(child_run),
            };
            let tx = self.write()?;
            let claimed = tx.execute(
                "UPDATE workflow_subworkflow_children SET state=?3
                 WHERE parent_run_id=?1 AND node_id=?2 AND state='pending'",
                rusqlite::params![
                    parent_run,
                    node_id,
                    if succeeded { "resumed" } else { "failed" }
                ],
            )?;
            if claimed != 1 {
                continue;
            }
            tx.execute(
                "INSERT INTO events(run_id,node_id,kind,time_ms) VALUES (?1,?2,?3,?4)",
                rusqlite::params![
                    parent_run,
                    node_id,
                    if succeeded {
                        "step.subworkflow_finished"
                    } else {
                        "step.subworkflow_failed"
                    },
                    now
                ],
            )?;
            if succeeded {
                crate::sqlite::finish_step(&tx, parent_run, &node_id, &output, now)?;
            } else {
                let code = crate::ports::Failure::InvalidOutput.code();
                if !crate::workflow_resilience::settle_node_failure(
                    &tx, &parent, parent_run, &node, &input, code, now,
                )? {
                    crate::sqlite::terminal_failure(&tx, parent_run, &node_id, code, now)?;
                }
                crate::workflow_resilience::refresh_run_telemetry(&tx, parent_run, now)?;
            }
            tx.commit()?;
            self.record_subworkflow_trace(parent_run, &trace, now)?;
            if !succeeded {
                let _ = self.capture_run_failure(parent_run, now);
            }
        }
        Ok(())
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
            "SELECT t.run_id,t.node_id,t.workflow_id,t.revision,t.depth,t.permission_mode,t.status,t.steps,t.output,
                    (SELECT c.child_run_id FROM workflow_subworkflow_children c
                      WHERE c.parent_run_id=t.run_id AND c.node_id=t.node_id)
             FROM workflow_subworkflow_traces t WHERE t.run_id=?1 ORDER BY t.node_id",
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
                child_run_id: row.get(9)?,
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
