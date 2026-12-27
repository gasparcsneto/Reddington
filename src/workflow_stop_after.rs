//! A run that stops after one node ("run up to here"): that node and what
//! leads to it run, and every other step is settled without running.
//!
//! The request is kept as the run's `run.stop_after` event, written in the
//! transaction that queues the run. It is part of the run's history, and a
//! run's events are never rewritten or removed while the run exists.
use crate::model::{Error, Result, Workflow};
use crate::sqlite::event;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::BTreeSet;

/// On the run: the node the run was asked to stop after.
pub const EVENT: &str = "run.stop_after";
/// On a step: it was outside what the run was asked for and handed on what
/// it received.
pub const NOT_RUN: &str = "step.not_run";

/// The node has to be one of the workflow's.
pub(crate) fn validate(workflow: &Workflow, node: &str) -> Result<()> {
    if workflow.node(node).is_none() {
        return Err(Error::Invalid(format!(
            "stop_after names `{}`, which is not a node of this workflow",
            node.chars().take(64).collect::<String>()
        )));
    }
    Ok(())
}

pub(crate) fn record(tx: &Transaction<'_>, run: i64, node: &str, now: i64) -> Result<()> {
    event(tx, run, Some(node), EVENT, now)
}

/// The node a run was asked to stop after, if it was.
pub(crate) fn target(connection: &Connection, run: i64) -> Result<Option<String>> {
    Ok(connection
        .query_row(
            "SELECT node_id FROM events WHERE run_id=?1 AND kind=?2 ORDER BY sequence LIMIT 1",
            params![run, EVENT],
            |row| row.get(0),
        )
        .optional()?)
}

/// The node and every node that leads to it: what such a run runs.
pub fn scope(workflow: &Workflow, node: &str) -> BTreeSet<String> {
    let mut scope = BTreeSet::new();
    let mut open = vec![node];
    while let Some(at) = open.pop() {
        if scope.insert(at.to_owned()) {
            open.extend(
                workflow
                    .edges
                    .iter()
                    .filter(|edge| edge.to == at)
                    .map(|edge| edge.from.as_str()),
            );
        }
    }
    scope
}

/// The steps of a run that were settled without running.
pub(crate) fn not_run(connection: &Connection, run: i64) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT node_id FROM events WHERE run_id=?1 AND kind=?2 AND node_id IS NOT NULL",
    )?;
    let rows = statement.query_map(params![run, NOT_RUN], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn workflow() -> Workflow {
        serde_json::from_value(json!({
            "schema_version": 26, "id": "w", "name": "w",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "check", "kind": "condition", "predicate": {"op": "exists", "path": ["a"]}},
                {"id": "yes", "kind": "set", "fields": {"a": 1}},
                {"id": "no", "kind": "set", "fields": {"a": 2}},
                {"id": "both", "kind": "join", "inputs": ["left", "right"]},
                {"id": "after", "kind": "set", "fields": {"a": 3}},
                {"id": "side", "kind": "set", "fields": {"a": 4}},
            ],
            "edges": [
                {"from": "start", "from_port": "main", "to": "check", "to_port": "main"},
                {"from": "start", "from_port": "main", "to": "side", "to_port": "main"},
                {"from": "check", "from_port": "true", "to": "yes", "to_port": "main"},
                {"from": "check", "from_port": "false", "to": "no", "to_port": "main"},
                {"from": "yes", "from_port": "main", "to": "both", "to_port": "left"},
                {"from": "no", "from_port": "main", "to": "both", "to_port": "right"},
                {"from": "both", "from_port": "main", "to": "after", "to_port": "main"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn a_scope_is_the_node_and_what_leads_to_it() {
        let workflow = workflow();
        workflow.validate_manual().unwrap();
        let names = |node: &str| scope(&workflow, node).into_iter().collect::<Vec<_>>();
        assert_eq!(names("start"), ["start"]);
        assert_eq!(names("yes"), ["check", "start", "yes"]);
        assert_eq!(names("side"), ["side", "start"]);
        // A join is reached by every branch into it.
        assert_eq!(names("both"), ["both", "check", "no", "start", "yes"]);
        assert_eq!(names("after").len(), 6);
        assert!(!scope(&workflow, "after").contains("side"));
    }

    #[test]
    fn the_node_has_to_be_in_the_workflow() {
        let workflow = workflow();
        assert!(validate(&workflow, "yes").is_ok());
        let refused = validate(&workflow, "absent").unwrap_err().to_string();
        assert!(
            refused.contains("`absent`, which is not a node of this workflow"),
            "{refused}"
        );
        let long = "x".repeat(500);
        assert!(validate(&workflow, &long).unwrap_err().to_string().len() < 200);
    }
}
