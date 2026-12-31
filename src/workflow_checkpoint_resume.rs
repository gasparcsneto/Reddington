//! Local, revision-pinned continuation of a deliberately stopped workflow.
//! Only an engine-created checkpoint whose source actually stopped there is
//! eligible. No workflow node before that checkpoint is executed again.
use crate::model::{Admission, Error, NodeKind, Payload, Result, RunView, StartRun, Workflow};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::{SqliteStore, check_admission, encode, event, open_run_count, seed_run};
use crate::workflow_conditions::Port;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

const RESUMED: &str = "run.resumed_after";
const RESTORED: &str = "step.restored";

pub(crate) struct SavedStepOutput {
    pub payload: Payload,
    pub port: Option<Port>,
}

fn refusal(message: &str) -> Error {
    Error::Conflict(message.into())
}

pub(crate) fn resume_after(connection: &Connection, run: i64) -> Result<Option<String>> {
    Ok(connection
        .query_row(
            "SELECT node_id FROM events WHERE run_id=?1 AND kind=?2 ORDER BY sequence LIMIT 1",
            params![run, RESUMED],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn restored(connection: &Connection, run: i64) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare(
        "SELECT node_id FROM events WHERE run_id=?1 AND kind=?2 AND node_id IS NOT NULL",
    )?;
    let rows = statement.query_map(params![run, RESTORED], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn require_not_continuation(connection: &Connection, run: i64) -> Result<()> {
    if resume_after(connection, run)?.is_some() {
        return Err(refusal(
            "A checkpoint continuation cannot be replayed from the beginning; this would repeat restored side effects.",
        ));
    }

    if crate::workflow_partial_run::used_saved_inputs(connection, run)? {
        return Err(refusal(
            "A partial run using saved inputs cannot be replayed from the beginning.",
        ));
    }
    Ok(())
}

/// First supported topology: one path, one successor at each step, no
/// decision, error branch, join, or deactivated node. Reject anything else
/// rather than reconstructing an ambiguous execution frontier.
fn linear_nodes(workflow: &Workflow) -> Result<Vec<String>> {
    let unsupported = || {
        refusal(
            "Checkpoint continuation currently requires a single active linear workflow without branches or joins.",
        )
    };
    if workflow.nodes.iter().any(|node| {
        node.disabled
            || matches!(
                node.kind,
                NodeKind::Condition | NodeKind::Switch | NodeKind::Join | NodeKind::McpPure
            )
    }) || workflow.edges.iter().any(|edge| {
        edge.from_port.as_ref() != Some(&Port::Main) || edge.to_port.as_deref() != Some("main")
    }) {
        return Err(unsupported());
    }
    let mut roots = workflow
        .nodes
        .iter()
        .filter(|node| !workflow.edges.iter().any(|edge| edge.to == node.id));
    let mut current = roots.next().ok_or_else(unsupported)?.id.as_str();
    if roots.next().is_some() || workflow.edges.len() + 1 != workflow.nodes.len() {
        return Err(unsupported());
    }
    let mut nodes = Vec::new();
    loop {
        if nodes.iter().any(|node| node == current) || workflow.node(current).is_none() {
            return Err(unsupported());
        }
        nodes.push(current.to_owned());
        let mut outgoing = workflow.edges.iter().filter(|edge| edge.from == current);
        let next = outgoing.next();
        if outgoing.next().is_some() {
            return Err(unsupported());
        }
        match next {
            Some(edge) => current = &edge.to,
            None => break,
        }
    }
    if nodes.len() != workflow.nodes.len() {
        return Err(unsupported());
    }
    Ok(nodes)
}

fn prefix(
    workflow: &Workflow,
    source: &RunView,
    node: &str,
    checkpoint_id: &str,
) -> Result<Vec<(String, SavedStepOutput)>> {
    if source.state != "succeeded"
        || source.stop_after.as_deref() != Some(node)
        || workflow
            .node(node)
            .is_none_or(|node| node.kind != NodeKind::Checkpoint)
    {
        return Err(refusal(
            "Continue only a succeeded run that was explicitly stopped at its saved checkpoint node.",
        ));
    }
    let ordered = linear_nodes(workflow)?;
    let index = ordered
        .iter()
        .position(|id| id == node)
        .ok_or(Error::NotFound)?;
    if index + 1 == ordered.len() {
        return Err(refusal(
            "The checkpoint is the last node; nothing remains to run.",
        ));
    }
    let mut outputs = Vec::new();
    for (position, id) in ordered.into_iter().enumerate() {
        let step = source
            .steps
            .iter()
            .find(|step| step.node_id == id)
            .ok_or_else(|| refusal("The source run has incomplete step records."))?;
        if position > index {
            if !step.not_run || step.attempt != 0 {
                return Err(refusal("A step after the checkpoint has already executed."));
            }
            continue;
        }
        if step.state != "succeeded" || step.not_run || step.restored {
            return Err(refusal(
                "The source prefix is not a completed, original execution.",
            ));
        }
        let output = step
            .output
            .clone()
            .ok_or_else(|| refusal("A source step has no saved output."))?;
        crate::model::validate_payload(&output)?;
        crate::workflow_nodes::reject_secret_value(&serde_json::json!(output))?;
        if id == node
            && (output
                .get("checkpoint_saved")
                .and_then(|value| value.as_bool())
                != Some(true)
                || output.get("checkpoint_id").and_then(|value| value.as_str())
                    != Some(checkpoint_id))
        {
            return Err(refusal(
                "This checkpoint was not generated by the source step.",
            ));
        }
        outputs.push((
            id,
            SavedStepOutput {
                payload: output,
                port: None,
            },
        ));
    }
    Ok(outputs)
}

pub(crate) fn restore_outputs(
    tx: &rusqlite::Transaction<'_>,
    new_run: i64,
    workflow: &Workflow,
    outputs: Vec<(String, SavedStepOutput)>,
    now: i64,
) -> Result<()> {
    for (id, SavedStepOutput { payload, port }) in outputs {
        if tx.execute(
            "UPDATE steps SET state='succeeded',output=?3,chosen_branch=?4
                 WHERE run_id=?1 AND node_id=?2 AND state='ready' AND attempt=0",
            params![
                new_run,
                id,
                encode(&payload)?,
                port.as_ref().map(Port::as_str)
            ],
        )? != 1
        {
            return Err(refusal("Cannot restore an unexpected step state."));
        }
        event(tx, new_run, Some(&id), RESTORED, now)?;
        event(
            tx,
            new_run,
            Some(&id),
            crate::workflow_stop_after::NOT_RUN,
            now,
        )?;
        if workflow.schema_version >= crate::workflow_join::IR_VERSION {
            let selected = port.or_else(|| {
                workflow
                    .edges
                    .iter()
                    .any(|edge| {
                        edge.from == id
                            && edge.from_port.as_ref().map(Port::as_str) == Some("error")
                    })
                    .then_some(Port::Main)
            });
            crate::workflow_join::resolve(tx, new_run, &id, selected, now)?;
        } else {
            tx.execute(
                "UPDATE steps SET state='ready',ready_ms=?3
                 WHERE run_id=?1 AND parent_id=?2 AND state='waiting'",
                params![new_run, id, now],
            )?;
        }
    }
    Ok(())
}

impl SqliteStore {
    /// One continuation per checkpoint, with an atomic frontier restore.
    /// No prior approval, lease, usage receipt, or side-effect record is
    /// copied. All following nodes go through normal admission and gates.
    pub fn continue_workflow_checkpoint(
        &mut self,
        id: &str,
        workspace: &str,
        now: i64,
    ) -> Result<Admission> {
        self.require_workspace(workspace)?;
        let checkpoint = self.session_checkpoint(id)?;
        if checkpoint.parent_checkpoint_id.is_some() {
            return Err(refusal(
                "A prepared teleport is metadata, not an executable continuation.",
            ));
        }
        let run_id = checkpoint
            .run_id
            .ok_or_else(|| refusal("This checkpoint has no original workflow run."))?;
        let node = checkpoint
            .active_node_id
            .as_deref()
            .ok_or_else(|| refusal("This checkpoint has no saved workflow node."))?;
        let source = self.run(run_id)?;
        if checkpoint.workflow_id.as_deref() != Some(&source.workflow_id)
            || checkpoint
                .workflow_revision
                .is_some_and(|revision| revision != source.revision)
            || self.workflow_workspace_id(&source.workflow_id)? != workspace
        {
            return Err(Error::Forbidden);
        }
        let selected = WorkflowStore::revision(self, &source.workflow_id, Some(source.revision))?;
        check_admission(&selected, None)?;
        if crate::permission::workflow_blocks_execution(&selected.workflow) {
            return Err(refusal("Plan mode does not execute workflows."));
        }
        // Cumulative budgets across two runs are not yet implemented.
        // Fail closed instead of restarting a configured ceiling.
        if !crate::run_limits::effective(&selected.workflow).is_empty() {
            return Err(refusal(
                "Checkpoint continuation with run limits is not yet supported; cumulative budget accounting is required.",
            ));
        }
        let restored = prefix(&selected.workflow, &source, node, id)?;
        crate::model::validate_payload(&source.input)?;
        crate::workflow_nodes::reject_secret_value(&serde_json::json!(source.input))?;
        let request = StartRun {
            workflow_id: source.workflow_id.clone(),
            input: source.input,
            revision: Some(source.revision),
            idempotency_key: Some(format!("resume-{id}")),
            stop_after: None,
        };
        let key = request.idempotency_key.as_deref().ok_or(Error::NotFound)?;
        if !crate::model::valid_id(key) {
            return Err(refusal("Checkpoint id is too long to continue safely."));
        }
        let input = encode(&request.input)?;
        let tx = self.write()?;
        let verified: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_checkpoints c JOIN runs r ON r.id=c.run_id
              JOIN workflows w ON w.id=r.workflow_id
              WHERE c.id=?1 AND c.run_id=?2 AND c.active_node_id=?3 AND c.parent_checkpoint_id IS NULL
              AND c.workflow_id=r.workflow_id AND (c.workflow_revision IS NULL OR c.workflow_revision=r.revision)
              AND r.state='succeeded' AND c.workspace_id=?4 AND w.workspace_id=?4)",
            params![id, run_id, node, workspace],
            |row| row.get(0),
        )?;
        if !verified {
            return Err(refusal(
                "The source checkpoint changed or is no longer available.",
            ));
        }
        let prior: Option<(i64, Option<i64>, i64)> = tx.query_row(
            "SELECT id,replay_of,revision FROM runs WHERE workflow_id=?1 AND idempotency_key=?2",
            params![request.workflow_id, key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        if let Some((prior, origin, revision)) = prior {
            if origin != Some(run_id)
                || revision != selected.revision
                || resume_after(&tx, prior)?.as_deref() != Some(node)
            {
                return Err(refusal(
                    "Checkpoint continuation admission key is already in use.",
                ));
            }
            tx.commit()?;
            return Ok(Admission {
                run_id: prior,
                revision,
                reused: true,
            });
        }
        if open_run_count(&tx)? >= crate::model::MAX_OPEN_RUNS {
            return Err(Error::Capacity);
        }
        if !crate::run_month::admit(&tx, &request.workflow_id, now)? {
            return Err(refusal(
                "The workspace has started as many runs as its monthly limit allows.",
            ));
        }
        let new_run = seed_run(&tx, &request, &selected, &input, now, Some(run_id))?;
        event(&tx, new_run, Some(node), RESUMED, now)?;
        restore_outputs(&tx, new_run, &selected.workflow, restored, now)?;
        crate::permission::settle_run(&tx, new_run, now)?;
        crate::workflow_resilience::refresh_run_telemetry(&tx, new_run, now)?;
        tx.commit()?;
        self.refresh_delegation_traces(new_run, now)?;
        Ok(Admission {
            run_id: new_run,
            revision: selected.revision,
            reused: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_single_linear_path_can_be_restored() {
        let mut workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 32, "id": "example", "name": "example",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "save", "kind": "checkpoint", "checkpoint": {"label": "saved"}},
                {"id": "end", "kind": "set", "fields": {"ok": true}}
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "save", "to_port": "main"},
                {"from": "save", "from_port": "main", "to": "end", "to_port": "main"}
            ]
        }))
        .unwrap();
        assert_eq!(linear_nodes(&workflow).unwrap(), ["start", "save", "end"]);
        workflow.nodes[2].disabled = true;
        assert!(linear_nodes(&workflow).is_err());
        workflow.nodes[2].disabled = false;
        workflow.edges[1].from = "start".into();
        assert!(linear_nodes(&workflow).is_err());
    }
}
