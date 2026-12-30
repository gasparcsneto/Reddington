//! Cloudroom-style Studio workspaces (rooms) with default backward compatibility.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::permission::PermissionMode;
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: i64 = 33;
pub const DEFAULT_WORKSPACE: &str = "default";
pub const MAX_WORKSPACES: i64 = 64;
const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 512;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS studio_workspaces (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    default_permission_mode TEXT NOT NULL CHECK(default_permission_mode IN ('manual','auto','plan','full_access')),
    default_provider_id TEXT,
    default_agent_id TEXT,
    created_ms INTEGER NOT NULL
);
";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceDraft {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default_permission_mode: PermissionMode,
    #[serde(default)]
    pub default_provider_id: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceUpdate {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub default_permission_mode: PermissionMode,
    #[serde(default)]
    pub default_provider_id: Option<String>,
    #[serde(default)]
    pub default_agent_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub default_permission_mode: PermissionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent_id: Option<String>,
    pub created_at: i64,
}

pub fn resolve_workspace_id(value: Option<&str>) -> Result<String> {
    let id = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_WORKSPACE);
    if !valid_id(id) {
        return Err(Error::Invalid("invalid workspace id".into()));
    }
    Ok(id.to_owned())
}

fn validate_optional_id(value: &Option<String>, label: &str) -> Result<()> {
    if let Some(id) = value
        && !valid_id(id)
    {
        return Err(Error::Invalid(format!("invalid {label}")));
    }
    Ok(())
}

impl WorkspaceDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid workspace id".into()));
        }
        if !valid_text(&self.name, MAX_NAME, false) || contains_secret_material(&self.name) {
            return Err(Error::Invalid(
                "workspace name must contain 1 to 120 bytes".into(),
            ));
        }
        if self.description.len() > MAX_DESCRIPTION || contains_secret_material(&self.description) {
            return Err(Error::Invalid("invalid workspace description".into()));
        }
        validate_optional_id(&self.default_provider_id, "default provider id")?;
        validate_optional_id(&self.default_agent_id, "default agent id")?;
        Ok(())
    }
}

impl WorkspaceUpdate {
    pub fn validate(&self) -> Result<()> {
        WorkspaceDraft {
            id: "workspace".into(),
            name: self.name.clone(),
            description: self.description.clone(),
            default_permission_mode: self.default_permission_mode,
            default_provider_id: self.default_provider_id.clone(),
            default_agent_id: self.default_agent_id.clone(),
        }
        .validate()
    }
}

fn read_workspace(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkspaceView> {
    let mode: String = row.get(3)?;
    Ok(WorkspaceView {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        default_permission_mode: PermissionMode::parse(&mode).unwrap_or(PermissionMode::Auto),
        default_provider_id: row.get(4)?,
        default_agent_id: row.get(5)?,
        created_at: row.get(6)?,
    })
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let mut statement = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

fn table_exists(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn add_workspace_column(tx: &Transaction<'_>, table: &str) -> Result<()> {
    if table_exists(tx, table)? && !has_column(tx, table, "workspace_id")? {
        tx.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN workspace_id TEXT NOT NULL DEFAULT 'default';"
        ))?;
    }
    Ok(())
}

fn recreate_memory_table(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "workspace_memory")? {
        return Ok(());
    }
    let sql: String = tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='workspace_memory'",
        [],
        |row| row.get(0),
    )?;
    if sql.contains("UNIQUE(workspace_id, namespace, key, scope)")
        || sql.contains("UNIQUE (workspace_id, namespace, key, scope)")
    {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE workspace_memory_v33 (
            id TEXT PRIMARY KEY,
            namespace TEXT NOT NULL,
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            tags TEXT NOT NULL,
            scope TEXT NOT NULL,
            updated_ms INTEGER NOT NULL,
            workspace_id TEXT NOT NULL DEFAULT 'default',
            UNIQUE(workspace_id, namespace, key, scope)
        );
        INSERT INTO workspace_memory_v33(id, namespace, key, value, tags, scope, updated_ms, workspace_id)
        SELECT id, namespace, key, value, tags, scope, updated_ms,
               COALESCE(workspace_id, 'default')
        FROM workspace_memory;
        DROP TABLE workspace_memory;
        ALTER TABLE workspace_memory_v33 RENAME TO workspace_memory;
        CREATE INDEX IF NOT EXISTS workspace_memory_lookup
            ON workspace_memory(namespace, scope, key);
        CREATE INDEX IF NOT EXISTS workspace_memory_workspace
            ON workspace_memory(workspace_id, updated_ms DESC);",
    )?;
    Ok(())
}

fn recreate_permission_gates(tx: &Transaction<'_>) -> Result<()> {
    if !table_exists(tx, "workflow_permission_gates")? {
        return Ok(());
    }
    let sql: String = tx.query_row(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='workflow_permission_gates'",
        [],
        |row| row.get(0),
    )?;
    if sql.contains("'denied'") && has_column(tx, "workflow_permission_gates", "reviewer_note")? {
        return Ok(());
    }
    tx.execute_batch(
        "CREATE TABLE workflow_permission_gates_v33 (
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            mode TEXT NOT NULL CHECK(mode IN ('manual','auto','plan','full_access')),
            action_class TEXT NOT NULL CHECK(action_class IN ('safe','external','mutating')),
            state TEXT NOT NULL CHECK(state IN ('awaiting_approval','approved','denied')),
            approved_by TEXT,
            approved_ms INTEGER,
            reviewer_note TEXT,
            resolved_ms INTEGER,
            PRIMARY KEY (run_id, node_id),
            FOREIGN KEY (run_id, node_id) REFERENCES steps(run_id, node_id)
        );
        INSERT INTO workflow_permission_gates_v33(
            run_id, node_id, mode, action_class, state, approved_by, approved_ms, reviewer_note, resolved_ms
        )
        SELECT run_id, node_id, mode, action_class, state, approved_by, approved_ms, NULL, approved_ms
        FROM workflow_permission_gates;
        DROP TABLE workflow_permission_gates;
        ALTER TABLE workflow_permission_gates_v33 RENAME TO workflow_permission_gates;
        CREATE INDEX IF NOT EXISTS workflow_permission_pending
            ON workflow_permission_gates(run_id, state)
            WHERE state='awaiting_approval';
        CREATE INDEX IF NOT EXISTS workflow_permission_inbox
            ON workflow_permission_gates(state, run_id);",
    )?;
    Ok(())
}

pub(crate) fn migrate(tx: &Transaction<'_>, now: i64) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    add_workspace_column(tx, "workflows")?;
    add_workspace_column(tx, "workspace_memory")?;
    add_workspace_column(tx, "workspace_routines")?;
    add_workspace_column(tx, "session_checkpoints")?;
    add_workspace_column(tx, "side_chat_threads")?;
    recreate_memory_table(tx)?;
    recreate_permission_gates(tx)?;
    tx.execute(
        "INSERT OR IGNORE INTO studio_workspaces(
            id, name, description, default_permission_mode, default_provider_id, default_agent_id, created_ms
         ) VALUES(?1, 'Default', 'Default workspace for existing Studio resources.', 'auto', NULL, NULL, ?2)",
        params![DEFAULT_WORKSPACE, now],
    )?;
    tx.execute_batch("PRAGMA user_version=33;")?;
    Ok(())
}

impl SqliteStore {
    pub fn require_workspace(&self, workspace_id: &str) -> Result<WorkspaceView> {
        self.studio_workspace(workspace_id)
    }

    pub fn list_studio_workspaces(&self) -> Result<Vec<WorkspaceView>> {
        let mut statement = self.connection.prepare(
            "SELECT id, name, description, default_permission_mode, default_provider_id, default_agent_id, created_ms
             FROM studio_workspaces ORDER BY created_ms, id",
        )?;
        let rows = statement.query_map([], read_workspace)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn studio_workspace(&self, id: &str) -> Result<WorkspaceView> {
        let id = resolve_workspace_id(Some(id))?;
        self.connection
            .query_row(
                "SELECT id, name, description, default_permission_mode, default_provider_id, default_agent_id, created_ms
                 FROM studio_workspaces WHERE id=?1",
                [&id],
                read_workspace,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_studio_workspace(
        &mut self,
        draft: WorkspaceDraft,
        now: i64,
    ) -> Result<WorkspaceView> {
        draft.validate()?;
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM studio_workspaces", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_WORKSPACES {
            return Err(Error::Capacity);
        }
        if self.studio_workspace(&draft.id).is_ok() {
            return Err(Error::Conflict("workspace already exists".into()));
        }
        self.connection.execute(
            "INSERT INTO studio_workspaces(
                id, name, description, default_permission_mode, default_provider_id, default_agent_id, created_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                draft.id,
                draft.name,
                draft.description,
                draft.default_permission_mode.as_str(),
                draft.default_provider_id,
                draft.default_agent_id,
                now
            ],
        )?;
        let workspace = self.studio_workspace(&draft.id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &workspace.id,
                entity_type: "workspace",
                entity_id: &workspace.id,
                entity_name: &workspace.name,
                action: "create",
                summary: "Created workspace",
                metadata: serde_json::json!({}),
            },
            now,
        );
        Ok(workspace)
    }

    pub fn update_studio_workspace(
        &mut self,
        id: &str,
        update: WorkspaceUpdate,
    ) -> Result<WorkspaceView> {
        update.validate()?;
        self.studio_workspace(id)?;
        self.connection.execute(
            "UPDATE studio_workspaces
             SET name=?2, description=?3, default_permission_mode=?4,
                 default_provider_id=?5, default_agent_id=?6
             WHERE id=?1",
            params![
                id,
                update.name,
                update.description,
                update.default_permission_mode.as_str(),
                update.default_provider_id,
                update.default_agent_id
            ],
        )?;
        let workspace = self.studio_workspace(id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &workspace.id,
                entity_type: "workspace",
                entity_id: &workspace.id,
                entity_name: &workspace.name,
                action: "update",
                summary: "Updated workspace",
                metadata: serde_json::json!({}),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(workspace)
    }

    pub fn workflow_workspace_id(&self, workflow_id: &str) -> Result<String> {
        Self::read_workflow_workspace_id(&self.connection, workflow_id)
    }

    pub(crate) fn read_workflow_workspace_id(
        connection: &rusqlite::Connection,
        workflow_id: &str,
    ) -> Result<String> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        connection
            .query_row(
                "SELECT COALESCE(workspace_id, 'default') FROM workflows WHERE id=?1",
                [workflow_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// The workspace whose variables, credentials, files, tables and records
    /// a workflow's steps and previews use.
    ///
    /// A workflow that was never saved has no row and no revision: a draft
    /// previewed in the editor, which is in the default workspace until it
    /// is saved somewhere. A workflow that has revisions is in the workspace
    /// its row names, and when that row cannot be read the error is
    /// returned: the default workspace does not stand in for a workspace
    /// that could not be read.
    pub fn workspace_for_workflow(&self, workflow_id: &str) -> Result<String> {
        match self.workflow_workspace_id(workflow_id) {
            Err(Error::NotFound) => {
                let saved: bool = self.connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM revisions WHERE workflow_id=?1)",
                    [workflow_id],
                    |row| row.get(0),
                )?;
                if saved {
                    Err(Error::Storage(format!(
                        "the workspace of workflow {workflow_id} could not be read"
                    )))
                } else {
                    Ok(DEFAULT_WORKSPACE.to_owned())
                }
            }
            read => read,
        }
    }

    pub fn assign_checkpoint_workspace(&self, id: &str, workspace_id: &str) -> Result<()> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        self.connection.execute(
            "UPDATE session_checkpoints SET workspace_id=?2 WHERE id=?1",
            params![id, workspace_id],
        )?;
        Ok(())
    }

    pub fn assign_side_chat_workspace(&self, id: &str, workspace_id: &str) -> Result<()> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        self.connection.execute(
            "UPDATE side_chat_threads SET workspace_id=?2 WHERE id=?1",
            params![id, workspace_id],
        )?;
        Ok(())
    }

    pub fn assign_workflow_workspace(&self, workflow_id: &str, workspace_id: &str) -> Result<()> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let changed = self.connection.execute(
            "UPDATE workflows SET workspace_id=?2 WHERE id=?1",
            params![workflow_id, workspace_id],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        let _ = self.sync_workflow_version_workspace(workflow_id, &workspace_id);
        Ok(())
    }

    pub fn workflows_in_workspace(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<crate::model::WorkflowSummary>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(
            "SELECT w.id,w.name,w.revision,v.ir_version FROM workflows w
             JOIN revisions v ON v.workflow_id=w.id AND v.revision=w.revision
             WHERE COALESCE(w.workspace_id, 'default')=?1
             ORDER BY w.id",
        )?;
        let rows = statement.query_map([&workspace_id], |r| {
            Ok(crate::model::WorkflowSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                revision: r.get(2)?,
                schema_version: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

pub fn memory_entry_id(workspace_id: &str, namespace: &str, key: &str, scope: &str) -> String {
    if workspace_id == DEFAULT_WORKSPACE {
        format!("{scope}:{namespace}:{key}")
    } else {
        format!("ws:{workspace_id}:{scope}:{namespace}:{key}")
    }
}

#[cfg(test)]
mod workspace_for_workflow_tests {
    use crate::file_receipts::testing::{leased, publish, store};
    use crate::model::Error;
    use crate::run_limits::StepSpend;
    use crate::sqlite::SqliteStore;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;

    /// A saved workflow whose row cannot be read: its revisions are there,
    /// its row is not. Nothing in the product leaves a database like this;
    /// a damaged one, or another program writing to it, can.
    fn unread(store: &SqliteStore) {
        store
            .connection
            .execute_batch(
                "PRAGMA foreign_keys=OFF; DELETE FROM workflows WHERE id='keeper'; PRAGMA foreign_keys=ON;",
            )
            .unwrap();
    }

    /// A second workspace, and a variable of the same name in both.
    fn two_workspaces(store: &mut SqliteStore) {
        let draft = serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap();
        store.create_studio_workspace(draft, NOW).unwrap();
        for (workspace, value) in [("default", "of-default"), ("other", "of-other")] {
            let draft = serde_json::from_value(json!({
                "id": format!("whose-{workspace}"), "workspace_id": workspace,
                "key": "WHOSE", "value": value}))
            .unwrap();
            store.create_workspace_variable(draft, NOW).unwrap();
        }
    }

    fn in_progress(store: &mut SqliteStore, run_id: i64) {
        store.set_step_spend(Some(StepSpend {
            run_id,
            node_id: "fetch".into(),
            epoch: 1,
            calls: 0,
            prompt_tokens: 0,
            completion_tokens: 0,
            cost_usd: 0.0,
            refused: None,
        }));
    }

    #[test]
    fn a_draft_is_in_the_default_workspace_and_a_saved_workflow_in_its_own() {
        let (_home, mut store) = store("ws-own");
        two_workspaces(&mut store);
        assert_eq!(
            store.workspace_for_workflow("never-saved").unwrap(),
            "default"
        );
        publish(&mut store);
        assert_eq!(store.workspace_for_workflow("keeper").unwrap(), "default");
        store.assign_workflow_workspace("keeper", "other").unwrap();
        assert_eq!(store.workspace_for_workflow("keeper").unwrap(), "other");
        assert_eq!(
            store.vars_for_workflow("keeper").unwrap()["WHOSE"],
            "of-other"
        );
        // A draft reads the default workspace, where it is until it is saved.
        assert_eq!(
            store.vars_for_workflow("never-saved").unwrap()["WHOSE"],
            "of-default"
        );
    }

    #[test]
    fn a_saved_workflow_whose_row_cannot_be_read_is_in_no_workspace() {
        let (_home, mut store) = store("ws-unread");
        two_workspaces(&mut store);
        publish(&mut store);
        store.assign_workflow_workspace("keeper", "other").unwrap();
        unread(&store);
        let refused = store.workspace_for_workflow("keeper").unwrap_err();
        assert!(
            matches!(&refused, Error::Storage(why) if why == "the workspace of workflow keeper could not be read"),
            "{refused:?}"
        );
        // Neither its variables nor a credential profile come from the
        // default workspace in its place.
        assert!(matches!(
            store.vars_for_workflow("keeper"),
            Err(Error::Storage(_))
        ));
        assert!(matches!(
            store.credential_auth_for_workflow("keeper", "any-profile"),
            Err(Error::Storage(_))
        ));
        assert!(matches!(
            store.workspace_for_workflow("not an id"),
            Err(Error::Invalid(_))
        ));
    }

    #[test]
    fn a_step_whose_workspace_cannot_be_read_is_handed_no_file() {
        let (_home, mut store) = store("ws-step");
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        let file = store
            .upload_workspace_file(None, "notes.txt", Some("text/plain"), b"what the notes say")
            .unwrap()
            .file;
        let input = serde_json::from_value(json!({"file_id": file.id})).unwrap();
        let read = |store: &SqliteStore| crate::workflow_media::multimodal_context(store, &input).0;

        // No step in progress: there is no workspace to keep to.
        assert!(store.step_workspace().is_none());
        assert!(read(&store).contains("what the notes say"));
        // A step of a run in the file's workspace reads it.
        in_progress(&mut store, claim.run_id);
        assert_eq!(store.step_workspace().unwrap().unwrap(), "default");
        assert!(read(&store).contains("what the notes say"));
        // A step whose workspace cannot be read reads no file: not the
        // files of every workspace, which is what no workspace used to mean.
        unread(&store);
        assert!(matches!(
            store.step_workspace(),
            Some(Err(Error::Storage(_)))
        ));
        assert_eq!(read(&store), "");
    }
}
