//! Planning and persistence for manual execution through a selected node.

use crate::model::{Edge, Error, NodeKind, Result, Workflow, valid_id};
use crate::sqlite::{decode, encode};
use crate::workflow_conditions::Port;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 30;
pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_partial_runs (
    run_id INTEGER PRIMARY KEY REFERENCES runs(id),
    target TEXT NOT NULL,
    plan TEXT NOT NULL
);
PRAGMA user_version=30;
";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PartialPlan {
    pub version: u32,
    pub target: String,
    pub nodes: Vec<String>,
    pub edges: Vec<Edge>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PartialRunView {
    pub plan: PartialPlan,
    pub target_state: String,
}

impl PartialPlan {
    pub(crate) fn build(workflow: &Workflow, target: &str) -> Result<Self> {
        if !matches!(
            workflow.schema_version,
            1 | 3..=crate::workflow_expressions::IR_VERSION
        ) {
            return Err(Error::Invalid(
                "partial execution requires a pure publication".into(),
            ));
        }
        if !valid_id(target) || workflow.node(target).is_none() {
            return Err(Error::Invalid(
                "unknown destination in the pinned workflow".into(),
            ));
        }
        let mut parents: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in &workflow.edges {
            parents
                .entry(edge.to.as_str())
                .or_default()
                .push(edge.from.as_str());
        }
        let mut included = BTreeSet::new();
        let mut pending = vec![target];
        while let Some(node) = pending.pop() {
            if included.insert(node) {
                if workflow
                    .node(node)
                    .is_some_and(|node| node.kind == NodeKind::Call)
                {
                    return Err(Error::Invalid(
                        "selected ancestors include a subworkflow call".into(),
                    ));
                }
                if let Some(sources) = parents.get(node) {
                    pending.extend(sources.iter().copied());
                }
            }
        }
        let mut edges: Vec<_> = workflow
            .edges
            .iter()
            .filter(|edge| {
                included.contains(edge.from.as_str()) && included.contains(edge.to.as_str())
            })
            .cloned()
            .collect();
        for edge in &mut edges {
            edge.from_port.get_or_insert(Port::Main);
            edge.to_port.get_or_insert_with(|| "main".into());
        }
        edges.sort_by(|left, right| {
            (
                &left.to,
                &left.to_port,
                &left.from,
                left.from_port.map(Port::as_str),
            )
                .cmp(&(
                    &right.to,
                    &right.to_port,
                    &right.from,
                    right.from_port.map(Port::as_str),
                ))
        });
        Ok(Self {
            version: 1,
            target: target.to_owned(),
            nodes: included.into_iter().map(str::to_owned).collect(),
            edges,
        })
    }

    pub(crate) fn project(&self, workflow: &Workflow) -> Result<Workflow> {
        if self.version != 1 {
            return Err(Error::Storage(
                "unknown partial execution plan version".into(),
            ));
        }
        let mut projection = workflow.clone();
        projection
            .nodes
            .retain(|node| self.nodes.binary_search(&node.id).is_ok());
        projection.edges = self.edges.clone();
        projection.schema_version = workflow
            .schema_version
            .max(crate::workflow_join::IR_VERSION);
        if projection.nodes.len() != self.nodes.len()
            || projection.node(&self.target).is_none()
            || projection
                .nodes
                .iter()
                .any(|node| matches!(node.kind, NodeKind::Call | NodeKind::McpPure))
        {
            return Err(Error::Storage(
                "partial execution plan differs from its publication".into(),
            ));
        }
        Ok(projection)
    }
}

pub(crate) fn read(db: &Connection, run: i64) -> Result<Option<PartialPlan>> {
    let stored: Option<String> = db
        .query_row(
            "SELECT plan FROM workflow_partial_runs WHERE run_id=?1",
            [run],
            |row| row.get(0),
        )
        .optional()?;
    stored.as_deref().map(decode).transpose()
}

pub(crate) fn insert(db: &Connection, run: i64, plan: &PartialPlan) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_partial_runs(run_id,target,plan) VALUES(?1,?2,?3)",
        params![run, plan.target, encode(plan)?],
    )?;
    Ok(())
}

pub(crate) fn includes(db: &Connection, run: i64) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_partial_runs WHERE run_id=?1)",
        [run],
        |row| row.get(0),
    )?)
}
