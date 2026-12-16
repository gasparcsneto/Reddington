//! Compare a saved draft with an explicit publication in a single SQLite snapshot.

use crate::model::{Edge, Error, Node, Result, Workflow, valid_id};
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, decode};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Serialize)]
pub struct Comparison {
    pub workflow_id: String,
    pub generation: i64,
    pub revision: i64,
    pub items: Vec<Change>,
    pub next_after: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Change {
    WorkflowField {
        field: &'static str,
    },
    NodeAdded {
        node: String,
    },
    NodeRemoved {
        node: String,
    },
    NodeChanged {
        node: String,
        fields: Vec<String>,
    },
    EdgeChanged {
        edge: EdgeIdentity,
        before_count: usize,
        after_count: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct EdgeIdentity {
    from: String,
    output_kind: OutputKind,
    output: String,
    to: String,
    input: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum OutputKind {
    Port,
    Route,
}

pub struct Selector<'a> {
    pub workflow: &'a str,
    pub revision: i64,
    pub generation: i64,
    pub after: usize,
    pub limit: usize,
}

impl SqliteStore {
    pub fn compare_workflow_draft(
        &self,
        access: SkillAccess<'_>,
        selector: Selector<'_>,
    ) -> Result<Comparison> {
        access.operator()?;
        if !valid_id(selector.workflow)
            || selector.revision < 1
            || selector.generation < 1
            || !(1..=50).contains(&selector.limit)
        {
            return Err(Error::Invalid(
                "invalid workflow comparison selector".into(),
            ));
        }
        let (generation, saved, draft): (i64, String, String) = self
            .connection
            .query_row(
                "SELECT d.generation,p.document,d.document
             FROM workflow_drafts d JOIN revisions p ON p.workflow_id=d.workflow_id
             WHERE d.workflow_id=?1 AND p.revision=?2",
                params![selector.workflow, selector.revision],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if generation != selector.generation {
            return Err(Error::Conflict("workflow draft generation changed".into()));
        }

        let mut items = changes(&decode(&saved)?, &decode(&draft)?)?
            .into_iter()
            .skip(selector.after)
            .take(selector.limit + 1)
            .collect::<Vec<_>>();
        let next_after = if items.len() > selector.limit {
            items.pop();
            Some(selector.after + items.len())
        } else {
            None
        };
        Ok(Comparison {
            workflow_id: selector.workflow.into(),
            generation,
            revision: selector.revision,
            items,
            next_after,
        })
    }
}

fn nodes(workflow: &Workflow) -> Result<BTreeMap<&str, &Node>> {
    let nodes: BTreeMap<_, _> = workflow
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    if nodes.len() != workflow.nodes.len() {
        return Err(Error::Invalid(
            "workflow comparison requires distinct node IDs".into(),
        ));
    }
    Ok(nodes)
}

fn fields(node: &Node) -> Result<Map<String, Value>> {
    match serde_json::to_value(node) {
        Ok(Value::Object(fields)) => Ok(fields),
        _ => Err(Error::Storage(
            "invalid workflow node representation".into(),
        )),
    }
}

impl From<&Edge> for EdgeIdentity {
    fn from(edge: &Edge) -> Self {
        let (output_kind, output) = match edge.from_route.as_deref() {
            Some(route) => (OutputKind::Route, route),
            None => (
                OutputKind::Port,
                edge.from_port.map_or("main", |port| port.as_str()),
            ),
        };
        Self {
            from: edge.from.clone(),
            output_kind,
            output: output.into(),
            to: edge.to.clone(),
            input: edge.to_port.as_deref().unwrap_or("main").into(),
        }
    }
}

fn counts(workflow: &Workflow) -> Result<BTreeMap<EdgeIdentity, usize>> {
    let mut counts = BTreeMap::new();
    for edge in &workflow.edges {
        if edge.from_route.is_some() && edge.from_port.is_some() {
            return Err(Error::Invalid(
                "workflow comparison requires one source port or route".into(),
            ));
        }
        *counts.entry(edge.into()).or_default() += 1;
    }
    Ok(counts)
}

fn changes(before: &Workflow, after: &Workflow) -> Result<Vec<Change>> {
    let mut items = Vec::new();
    if before.name != after.name {
        items.push(Change::WorkflowField { field: "name" });
    }
    if before.schema_version != after.schema_version {
        items.push(Change::WorkflowField {
            field: "schema_version",
        });
    }
    let old = nodes(before)?;
    let new = nodes(after)?;
    for id in old
        .keys()
        .chain(new.keys())
        .copied()
        .collect::<BTreeSet<_>>()
    {
        let item = match (old.get(id), new.get(id)) {
            (Some(left), Some(right)) if left != right => {
                let left = fields(left)?;
                let right = fields(right)?;
                let fields = left
                    .keys()
                    .chain(right.keys())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter(|key| left.get(*key) != right.get(*key))
                    .cloned()
                    .collect();
                Change::NodeChanged {
                    node: id.into(),
                    fields,
                }
            }
            (Some(_), None) => Change::NodeRemoved { node: id.into() },
            (None, Some(_)) => Change::NodeAdded { node: id.into() },
            _ => continue,
        };
        items.push(item);
    }
    let old = counts(before)?;
    let new = counts(after)?;
    for edge in old.keys().chain(new.keys()).collect::<BTreeSet<_>>() {
        let before_count = old.get(edge).copied().unwrap_or_default();
        let after_count = new.get(edge).copied().unwrap_or_default();
        if before_count != after_count {
            items.push(Change::EdgeChanged {
                edge: edge.clone(),
                before_count,
                after_count,
            });
        }
    }
    Ok(items)
}
