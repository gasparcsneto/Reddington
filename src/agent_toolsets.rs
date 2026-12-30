//! Workspace presets that copy catalog tool IDs into existing agent configuration.
use crate::agent_profiles::MAX_TOOLS;
use crate::model::{Error, Result, valid_text};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const MAX_TOOLSETS: i64 = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolsetChange {
    pub name: String,
    pub tools: Vec<String>,
    pub expected_revision: Option<i64>,
}

#[derive(Serialize)]
pub struct AgentToolset {
    pub id: i64,
    pub name: String,
    pub tools: Vec<String>,
    pub revision: i64,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS studio_agent_toolsets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
            name TEXT NOT NULL COLLATE NOCASE,
            tools TEXT NOT NULL,
            revision INTEGER NOT NULL DEFAULT 1,
            UNIQUE(workspace_id, name)
        ) STRICT;",
    )?;
    Ok(())
}

fn decode(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentToolset> {
    let json: String = row.get(2)?;
    let tools = serde_json::from_str(&json).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(AgentToolset {
        id: row.get(0)?,
        name: row.get(1)?,
        tools,
        revision: row.get(3)?,
    })
}

impl SqliteStore {
    pub fn agent_toolsets(&self, workspace: &str) -> Result<Vec<AgentToolset>> {
        self.require_workspace(workspace)?;
        let mut query = self.connection.prepare(
            "SELECT id,name,tools,revision FROM studio_agent_toolsets
             WHERE workspace_id=?1 ORDER BY name,id",
        )?;
        Ok(query
            .query_map([workspace], decode)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_agent_toolset(
        &mut self,
        workspace: &str,
        id: Option<i64>,
        draft: ToolsetChange,
    ) -> Result<AgentToolset> {
        self.require_workspace(workspace)?;
        let name = draft.name.trim();
        if !valid_text(name, 96, false) || crate::model_providers::contains_secret_material(name) {
            return Err(Error::Invalid("invalid toolset name".into()));
        }
        let mut unique = HashSet::new();
        if draft.tools.len() > MAX_TOOLS
            || draft
                .tools
                .iter()
                .any(|tool| crate::agent_tools::spec(tool).is_none() || !unique.insert(tool))
        {
            return Err(Error::Invalid(
                "toolsets require distinct catalog tools within the agent limit".into(),
            ));
        }
        let tools = serde_json::to_string(&draft.tools)
            .map_err(|_| Error::Invalid("invalid toolset".into()))?;
        let tx = self.write()?;
        let (id, revision) =
            if let Some(id) = id {
                let current: i64 = tx.query_row(
                "SELECT revision FROM studio_agent_toolsets WHERE workspace_id=?1 AND id=?2",
                params![workspace,id], |row| row.get(0),
            ).optional()?.ok_or(Error::NotFound)?;
                if draft.expected_revision != Some(current) {
                    return Err(Error::Conflict(
                        "toolset changed; reload it before editing".into(),
                    ));
                }
                (id, current + 1)
            } else {
                if draft.expected_revision.is_some() {
                    return Err(Error::Invalid(
                        "a new toolset cannot have a revision".into(),
                    ));
                }
                let count: i64 = tx.query_row(
                    "SELECT count(*) FROM studio_agent_toolsets WHERE workspace_id=?1",
                    [workspace],
                    |row| row.get(0),
                )?;
                if count >= MAX_TOOLSETS {
                    return Err(Error::Capacity);
                }
                (0, 1)
            };
        let duplicate: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM studio_agent_toolsets WHERE workspace_id=?1 AND name=?2 AND id!=?3)",
            params![workspace,name,id], |row| row.get(0),
        )?;
        if duplicate {
            return Err(Error::Conflict(
                "a toolset with that name already exists in this workspace".into(),
            ));
        }
        let id = if id == 0 {
            tx.execute(
                "INSERT INTO studio_agent_toolsets (workspace_id,name,tools) VALUES (?1,?2,?3)",
                params![workspace, name, tools],
            )?;
            tx.last_insert_rowid()
        } else {
            tx.execute("UPDATE studio_agent_toolsets SET name=?3,tools=?4,revision=?5 WHERE workspace_id=?1 AND id=?2", params![workspace,id,name,tools,revision])?;
            id
        };
        tx.commit()?;
        Ok(AgentToolset {
            id,
            name: name.to_owned(),
            tools: draft.tools,
            revision,
        })
    }

    pub fn delete_agent_toolset(&mut self, workspace: &str, id: i64, revision: i64) -> Result<()> {
        self.require_workspace(workspace)?;
        let tx = self.write()?;
        let current: i64 = tx
            .query_row(
                "SELECT revision FROM studio_agent_toolsets WHERE workspace_id=?1 AND id=?2",
                params![workspace, id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if current != revision {
            return Err(Error::Conflict(
                "toolset changed; reload it before deleting".into(),
            ));
        }
        tx.execute(
            "DELETE FROM studio_agent_toolsets WHERE workspace_id=?1 AND id=?2",
            params![workspace, id],
        )?;
        tx.commit()?;
        Ok(())
    }
}
