//! Deactivated nodes: kept in the workflow, skipped by a run. A deactivated
//! node hands on what it received, unchanged, as if it were not there.
use crate::model::{Error, Node, NodeKind, Payload, Result, validate_payload};
use crate::sqlite::{decode, event, finish_step_with_ports};
use crate::workflow_conditions::Port;
use rusqlite::{OptionalExtension, Transaction, params};

/// The workflow schema that introduced `disabled` on a node.
pub const IR_VERSION: u32 = 31;

/// Whether a node of this kind can be skipped: it has one input and hands on
/// to one output. A root has nothing to hand on, and a node that chooses
/// between outputs or gathers inputs has no single thing to pass through.
pub fn can_deactivate(kind: NodeKind) -> bool {
    !matches!(
        kind,
        NodeKind::Manual
            | NodeKind::Trigger
            | NodeKind::Condition
            | NodeKind::Switch
            | NodeKind::Join
            | NodeKind::McpPure
    )
}

pub fn validate_node(node: &Node, schema_version: u32) -> Result<()> {
    if !node.disabled {
        return Ok(());
    }
    if schema_version < IR_VERSION {
        return Err(Error::Invalid(format!(
            "a deactivated node requires workflow schema_version {IR_VERSION}"
        )));
    }
    if !can_deactivate(node.kind) {
        return Err(Error::Invalid(format!(
            "node `{}` cannot be deactivated: a root, a condition, a switch or a join has no single input to hand on",
            node.id
        )));
    }
    Ok(())
}

/// Settles the ready step of a deactivated node with what it received.
/// Called where a run's ready steps are looked at, before anything decides
/// whether such a step may run, asks for it to be approved, plans it or hands
/// it to a worker: a deactivated node does nothing to decide about.
pub(crate) fn settle_step(
    tx: &Transaction<'_>,
    run: i64,
    node: &Node,
    parent: Option<&str>,
    now: i64,
    item_mode: bool,
) -> Result<()> {
    hand_on(tx, run, node, parent, "step.deactivated", now, item_mode)
}

/// Settles a ready step with what it received, without running its node, and
/// records why as an event of `kind` on the step. A deactivated node is one
/// reason; a step outside what a run was asked for (`stop_after`) is another.
pub(crate) fn hand_on(
    tx: &Transaction<'_>,
    run: i64,
    node: &Node,
    parent: Option<&str>,
    kind: &str,
    now: i64,
    item_mode: bool,
) -> Result<()> {
    let node_id = &node.id;
    crate::workflow_resilience::mark_started(tx, run, node_id, now)?;
    let input = if item_mode {
        // Deactivation passes every input, even if the active node would
        // have selected just one. Collect the same links a worker would use.
        let mut skipped = node.clone();
        skipped.execute_once = false;
        crate::workflow_items::claim_input(tx, run, &skipped, "")
            .ok()
            .filter(|input| validate_payload(input).is_ok())
    } else {
        received(tx, run, parent)?
    };
    match input {
        Some(input) => {
            event(tx, run, Some(node_id), kind, now)?;
            let ports = [Port::Main];
            finish_step_with_ports(
                tx,
                run,
                node_id,
                &input,
                item_mode.then_some(ports.as_slice()),
                now,
            )
        }
        // What the node before it wrote cannot be read: this run fails here.
        // Passed up, the error would fail the claim for every run.
        None => {
            crate::sqlite::terminal_failure(
                tx,
                run,
                node_id,
                "invalid_output: the input of a step that is not run cannot be read",
                now,
            )?;
            crate::workflow_resilience::refresh_run_telemetry(tx, run, now)
        }
    }
}

/// What a step received: what the step before it wrote, or what the run was
/// started with.
fn received(tx: &Transaction<'_>, run: i64, parent: Option<&str>) -> Result<Option<Payload>> {
    let stored: Option<String> = match parent {
        Some(parent) => tx
            .query_row(
                "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2 AND state='succeeded'",
                params![run, parent],
                |row| row.get(0),
            )
            .optional()?,
        None => tx
            .query_row("SELECT input FROM runs WHERE id=?1", [run], |row| {
                row.get(0)
            })
            .optional()?,
    };
    Ok(stored.and_then(|stored| decode(&stored).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(kind: &str, extra: serde_json::Value) -> Node {
        let mut value = json!({"id": "n", "kind": kind, "disabled": true});
        value
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn only_a_node_with_one_way_through_can_be_deactivated() {
        let set = node("set", json!({"fields": {"a": 1}}));
        assert!(validate_node(&set, IR_VERSION).is_ok());
        let refused = validate_node(&set, IR_VERSION - 1).unwrap_err().to_string();
        assert!(refused.contains("schema_version 31"), "{refused}");
        for kind in ["manual", "trigger", "condition", "switch", "join"] {
            let kind: NodeKind = serde_json::from_value(json!(kind)).unwrap();
            assert!(!can_deactivate(kind), "{kind:?}");
        }
        for kind in [
            "llm",
            "agent",
            "http",
            "code",
            "loop",
            "notify",
            "human_input",
            "subworkflow",
        ] {
            let kind: NodeKind = serde_json::from_value(json!(kind)).unwrap();
            assert!(can_deactivate(kind), "{kind:?}");
        }
        // Left out of what is written when it is not set.
        let mut active = set.clone();
        active.disabled = false;
        assert!(validate_node(&active, 26).is_ok());
        assert!(!serde_json::to_string(&active).unwrap().contains("disabled"));
        assert!(
            serde_json::to_string(&set)
                .unwrap()
                .contains("\"disabled\":true")
        );
    }
}
