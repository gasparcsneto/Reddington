//! Immutable Studio workflow version history, structured diffs, and restore.
use crate::model::{Error, Publication, Result, Revision, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::DEFAULT_WORKSPACE;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA_VERSION: i64 = 35;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_compare::SCHEMA_VERSION);
const MAX_NOTE: usize = 240;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workflow_versions (
    workflow_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    note TEXT,
    graph_json TEXT NOT NULL,
    node_count INTEGER NOT NULL,
    edge_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (workflow_id, version)
);
CREATE INDEX IF NOT EXISTS workflow_versions_workspace
    ON workflow_versions(workspace_id, workflow_id, version DESC);
PRAGMA user_version=35;
";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowVersionMeta {
    pub workflow_id: String,
    pub workspace_id: String,
    pub version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub node_count: i64,
    pub edge_count: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeChange {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_kind: Option<String>,
    pub kind_changed: bool,
    pub config_changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowDiff {
    pub workflow_id: String,
    pub from_version: i64,
    pub compare_to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_version: Option<i64>,
    pub added_nodes: Vec<Value>,
    pub removed_nodes: Vec<Value>,
    pub modified_nodes: Vec<NodeChange>,
    pub added_edges: Vec<Value>,
    pub removed_edges: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_annotations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_annotations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_annotations: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub added_groups: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed_groups: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_groups: Vec<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestoreResult {
    pub restored_from: i64,
    pub revision: Revision,
    pub version: WorkflowVersionMeta,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

pub fn validate_note(note: Option<&str>) -> Result<Option<String>> {
    let Some(note) = note.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !valid_text(note, MAX_NOTE, false) || contains_secret_material(note) {
        return Err(Error::Invalid(
            "version_note must contain 1 to 240 bytes without secret material".into(),
        ));
    }
    Ok(Some(note.to_owned()))
}

fn kind_name(node: &crate::model::Node) -> String {
    serde_json::to_value(node.kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn node_config(node: &crate::model::Node) -> Value {
    let mut value = serde_json::to_value(node).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        object.remove("id");
        object.remove("kind");
        object.remove("position");
    }
    value
}

fn edge_key(edge: &crate::model::Edge) -> String {
    format!(
        "{}:{}>{}:{}",
        edge.from,
        edge.from_port
            .as_ref()
            .map(|port| port.as_str())
            .unwrap_or("main"),
        edge.to,
        edge.to_port.as_deref().unwrap_or("main")
    )
}

pub fn diff_workflows(from: &Workflow, to: &Workflow) -> WorkflowDiff {
    let from_nodes: BTreeMap<_, _> = from
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let to_nodes: BTreeMap<_, _> = to
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), node))
        .collect();
    let mut added_nodes = Vec::new();
    let mut removed_nodes = Vec::new();
    let mut modified_nodes = Vec::new();
    for (id, node) in &to_nodes {
        if !from_nodes.contains_key(id) {
            added_nodes.push(serde_json::to_value(node).unwrap_or(Value::Null));
        }
    }
    for (id, node) in &from_nodes {
        match to_nodes.get(id) {
            None => removed_nodes.push(serde_json::to_value(node).unwrap_or(Value::Null)),
            Some(next) => {
                let kind_changed = node.kind != next.kind;
                let from_config = node_config(node);
                let to_config = node_config(next);
                let config_changed = from_config != to_config;
                if kind_changed || config_changed {
                    let mut changes = Vec::new();
                    if kind_changed {
                        changes.push("kind".into());
                    }
                    if config_changed {
                        changes.push("config".into());
                    }
                    modified_nodes.push(NodeChange {
                        id: (*id).to_owned(),
                        from_kind: Some(kind_name(node)),
                        to_kind: Some(kind_name(next)),
                        kind_changed,
                        config_changed,
                        changes,
                    });
                }
            }
        }
    }
    let from_edges: BTreeSet<_> = from.edges.iter().map(edge_key).collect();
    let to_edges: BTreeSet<_> = to.edges.iter().map(edge_key).collect();
    let added_edges = to
        .edges
        .iter()
        .filter(|edge| !from_edges.contains(&edge_key(edge)))
        .map(|edge| serde_json::to_value(edge).unwrap_or(Value::Null))
        .collect();
    let removed_edges = from
        .edges
        .iter()
        .filter(|edge| !to_edges.contains(&edge_key(edge)))
        .map(|edge| serde_json::to_value(edge).unwrap_or(Value::Null))
        .collect();
    let from_notes: BTreeMap<_, _> = from
        .annotations
        .iter()
        .map(|note| (note.id.as_str(), note))
        .collect();
    let to_notes: BTreeMap<_, _> = to
        .annotations
        .iter()
        .map(|note| (note.id.as_str(), note))
        .collect();
    let added_annotations = to
        .annotations
        .iter()
        .filter(|note| !from_notes.contains_key(note.id.as_str()))
        .map(|note| serde_json::to_value(note).unwrap_or(Value::Null))
        .collect();
    let removed_annotations = from
        .annotations
        .iter()
        .filter(|note| !to_notes.contains_key(note.id.as_str()))
        .map(|note| serde_json::to_value(note).unwrap_or(Value::Null))
        .collect();
    let modified_annotations = to
        .annotations
        .iter()
        .filter(|note| {
            from_notes
                .get(note.id.as_str())
                .is_some_and(|previous| *previous != *note)
        })
        .map(|note| serde_json::to_value(note).unwrap_or(Value::Null))
        .collect();
    let from_groups: BTreeMap<_, _> = from
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group))
        .collect();
    let to_groups: BTreeMap<_, _> = to
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group))
        .collect();
    let added_groups = to
        .groups
        .iter()
        .filter(|group| !from_groups.contains_key(group.id.as_str()))
        .map(|group| serde_json::to_value(group).unwrap_or(Value::Null))
        .collect();
    let removed_groups = from
        .groups
        .iter()
        .filter(|group| !to_groups.contains_key(group.id.as_str()))
        .map(|group| serde_json::to_value(group).unwrap_or(Value::Null))
        .collect();
    let modified_groups = to
        .groups
        .iter()
        .filter(|group| {
            from_groups
                .get(group.id.as_str())
                .is_some_and(|previous| *previous != *group)
        })
        .map(|group| serde_json::to_value(group).unwrap_or(Value::Null))
        .collect();
    WorkflowDiff {
        workflow_id: from.id.clone(),
        from_version: 0,
        compare_to: String::new(),
        to_version: None,
        added_nodes,
        removed_nodes,
        modified_nodes,
        added_edges,
        removed_edges,
        added_annotations,
        removed_annotations,
        modified_annotations,
        added_groups,
        removed_groups,
        modified_groups,
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    backfill(tx)?;
    Ok(())
}

fn backfill(tx: &Transaction<'_>) -> Result<()> {
    let mut statement = tx.prepare(
        "SELECT r.workflow_id, r.revision, r.document, COALESCE(w.workspace_id, 'default')
         FROM revisions r
         JOIN workflows w ON w.id = r.workflow_id
         WHERE NOT EXISTS (
            SELECT 1 FROM workflow_versions v
            WHERE v.workflow_id = r.workflow_id AND v.version = r.revision
         )
         ORDER BY r.workflow_id, r.revision",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let snapshots = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let created_at = now_ms();
    for (workflow_id, revision, document, workspace_id) in snapshots {
        let workflow: Workflow = decode(&document)?;
        insert_version(
            tx,
            &workflow_id,
            &workspace_id,
            revision,
            Some("Imported from saved revision"),
            &workflow,
            created_at,
        )?;
    }
    Ok(())
}

fn insert_version(
    tx: &Transaction<'_>,
    workflow_id: &str,
    workspace_id: &str,
    version: i64,
    note: Option<&str>,
    workflow: &Workflow,
    created_at: i64,
) -> Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO workflow_versions(
            workflow_id, workspace_id, version, note, graph_json, node_count, edge_count, created_at
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            workflow_id,
            workspace_id,
            version,
            note,
            encode(workflow)?,
            workflow.nodes.len() as i64,
            workflow.edges.len() as i64,
            created_at
        ],
    )?;
    Ok(())
}

impl SqliteStore {
    pub(crate) fn record_workflow_version(
        &mut self,
        workflow: &Workflow,
        version: i64,
        note: Option<&str>,
    ) -> Result<WorkflowVersionMeta> {
        let workspace_id = self
            .connection
            .query_row(
                "SELECT COALESCE(workspace_id, 'default') FROM workflows WHERE id=?1",
                [&workflow.id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .unwrap_or_else(|| DEFAULT_WORKSPACE.to_owned());
        let created_at = now_ms();
        let tx = self.write()?;
        insert_version(
            &tx,
            &workflow.id,
            &workspace_id,
            version,
            note,
            workflow,
            created_at,
        )?;
        tx.commit()?;
        self.workflow_version_meta(&workflow.id, version)
    }

    pub fn sync_workflow_version_workspace(
        &self,
        workflow_id: &str,
        workspace_id: &str,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE workflow_versions SET workspace_id=?2 WHERE workflow_id=?1",
            params![workflow_id, workspace_id],
        )?;
        Ok(())
    }

    pub fn list_workflow_versions(&self, workflow_id: &str) -> Result<Vec<WorkflowVersionMeta>> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        WorkflowStore::revision(self, workflow_id, None)?;
        let mut statement = self.connection.prepare(
            "SELECT workflow_id, workspace_id, version, note, node_count, edge_count, created_at
             FROM workflow_versions WHERE workflow_id=?1 ORDER BY version DESC",
        )?;
        let rows = statement.query_map([workflow_id], |row| {
            Ok(WorkflowVersionMeta {
                workflow_id: row.get(0)?,
                workspace_id: row.get(1)?,
                version: row.get(2)?,
                note: row.get(3)?,
                node_count: row.get(4)?,
                edge_count: row.get(5)?,
                created_at: row.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn workflow_version_meta(
        &self,
        workflow_id: &str,
        version: i64,
    ) -> Result<WorkflowVersionMeta> {
        self.connection
            .query_row(
                "SELECT workflow_id, workspace_id, version, note, node_count, edge_count, created_at
                 FROM workflow_versions WHERE workflow_id=?1 AND version=?2",
                params![workflow_id, version],
                |row| {
                    Ok(WorkflowVersionMeta {
                        workflow_id: row.get(0)?,
                        workspace_id: row.get(1)?,
                        version: row.get(2)?,
                        note: row.get(3)?,
                        node_count: row.get(4)?,
                        edge_count: row.get(5)?,
                        created_at: row.get(6)?,
                    })
                },
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn workflow_version_graph(&self, workflow_id: &str, version: i64) -> Result<Workflow> {
        let document: String = self
            .connection
            .query_row(
                "SELECT graph_json FROM workflow_versions WHERE workflow_id=?1 AND version=?2",
                params![workflow_id, version],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        decode(&document)
    }

    pub fn diff_workflow_version(
        &self,
        workflow_id: &str,
        version: i64,
        compare_to: Option<&str>,
    ) -> Result<WorkflowDiff> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let from = self.workflow_version_graph(workflow_id, version)?;
        let compare = compare_to.unwrap_or("current").trim();
        let (to, to_version, compare_label) = if compare.eq_ignore_ascii_case("current") {
            let current = WorkflowStore::revision(self, workflow_id, None)?;
            (
                current.workflow,
                Some(current.revision),
                "current".to_owned(),
            )
        } else {
            let other = compare
                .parse::<i64>()
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| {
                    Error::Invalid("compare_to must be a version number or current".into())
                })?;
            (
                self.workflow_version_graph(workflow_id, other)?,
                Some(other),
                other.to_string(),
            )
        };
        let mut diff = diff_workflows(&from, &to);
        diff.workflow_id = workflow_id.to_owned();
        diff.from_version = version;
        diff.compare_to = compare_label;
        diff.to_version = to_version;
        Ok(diff)
    }

    pub fn restore_workflow_version(
        &mut self,
        workflow_id: &str,
        version: i64,
    ) -> Result<RestoreResult> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let current = WorkflowStore::revision(self, workflow_id, None)?;
        let mut workflow = self.workflow_version_graph(workflow_id, version)?;
        workflow.id = workflow_id.to_owned();
        let note = format!("Restored from v{version}");
        let revision = WorkflowStore::publish(
            self,
            Publication {
                workflow,
                expected_revision: Some(current.revision),
                version_note: Some(note),
            },
        )?;
        let meta = self.workflow_version_meta(workflow_id, revision.revision)?;
        let workspace_id = self
            .workflow_workspace_id(workflow_id)
            .unwrap_or_else(|_| "default".into());
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &workspace_id,
                entity_type: "workflow",
                entity_id: workflow_id,
                entity_name: &revision.workflow.name,
                action: "restore",
                summary: &format!("Restored workflow from version {version}"),
                metadata: serde_json::json!({
                    "restored_from": version,
                    "revision": revision.revision,
                }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(RestoreResult {
            restored_from: version,
            revision,
            version: meta,
        })
    }
}
