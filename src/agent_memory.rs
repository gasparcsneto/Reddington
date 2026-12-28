//! Agent-managed memory and skill version history (SQLite, per workspace/agent).
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::skill_registry::{SkillDraft, SkillUpdate, StudioSkill};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 54;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_subworkflow::SCHEMA_VERSION);
pub const MAX_MEMORIES_PER_AGENT: i64 = 256;
const MAX_KEY: usize = 120;
const MAX_VALUE: usize = 4_000;
/// Budget for memories injected into an agent's context.
const CONTEXT_ENTRIES: usize = 12;
const CONTEXT_CHARS: usize = 2_400;
const MAX_VERSIONS_LISTED: u32 = 100;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_memories (
            workspace_id TEXT NOT NULL,
            agent_id TEXT NOT NULL,
            key TEXT NOT NULL,
            value TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY (workspace_id, agent_id, key)
        );
        CREATE TABLE IF NOT EXISTS studio_skill_versions (
            skill_id TEXT NOT NULL,
            version INTEGER NOT NULL CHECK(version >= 1),
            snapshot TEXT NOT NULL,
            author TEXT NOT NULL,
            note TEXT,
            created_ms INTEGER NOT NULL,
            PRIMARY KEY (skill_id, version)
        );
        PRAGMA user_version=54;",
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentMemory {
    pub workspace_id: String,
    pub agent_id: String,
    pub key: String,
    pub value: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SkillVersion {
    pub skill_id: String,
    pub version: i64,
    pub author: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at: i64,
    pub snapshot: Value,
}

/// Appends the supplied skill state within the caller's write transaction.
/// A failed insert must roll back the state change as well.
pub(crate) fn insert_skill_version(
    tx: &Transaction<'_>,
    skill: &StudioSkill,
    author: &str,
    note: Option<&str>,
    now: i64,
) -> Result<i64> {
    let skill_id = &skill.id;
    let author: String = author.chars().take(120).collect();
    let note = note
        .map(str::trim)
        .filter(|text| !text.is_empty() && !contains_secret_material(text))
        .map(|text| text.chars().take(240).collect::<String>());
    let snapshot = serde_json::to_string(skill)
        .map_err(|_| Error::Storage("skill snapshot could not be encoded".into()))?;
    let version: i64 = tx.query_row(
        "SELECT COALESCE(MAX(version),0)+1 FROM studio_skill_versions WHERE skill_id=?1",
        [skill_id],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO studio_skill_versions(skill_id,version,snapshot,author,note,created_ms)
         VALUES (?1,?2,?3,?4,?5,?6)",
        params![skill_id, version, snapshot, author, note, now],
    )?;
    Ok(version)
}

fn scope(workspace_id: &str, agent_id: &str) -> Result<()> {
    if valid_id(workspace_id) && valid_id(agent_id) {
        Ok(())
    } else {
        Err(Error::Invalid("invalid agent memory scope".into()))
    }
}

fn valid_key(key: &str) -> Result<()> {
    if valid_text(key, MAX_KEY, false) && !contains_secret_material(key) {
        Ok(())
    } else {
        Err(Error::Invalid(
            "memory key must contain 1 to 120 bytes".into(),
        ))
    }
}

fn read_memory(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentMemory> {
    Ok(AgentMemory {
        workspace_id: row.get(0)?,
        agent_id: row.get(1)?,
        key: row.get(2)?,
        value: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

const MEMORY_SELECT: &str =
    "SELECT workspace_id,agent_id,key,value,created_ms,updated_ms FROM agent_memories";

impl SqliteStore {
    pub fn agent_memory_write(
        &mut self,
        workspace_id: &str,
        agent_id: &str,
        key: &str,
        value: &str,
        now: i64,
    ) -> Result<AgentMemory> {
        scope(workspace_id, agent_id)?;
        valid_key(key)?;
        if !valid_text(value, MAX_VALUE, true) || contains_secret_material(value) {
            return Err(Error::Invalid(
                "memory value must be 1 to 4000 bytes without secret material".into(),
            ));
        }
        let tx = self.write()?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_memories WHERE workspace_id=?1 AND agent_id=?2 AND key=?3)",
            params![workspace_id, agent_id, key],
            |row| row.get(0),
        )?;
        if !exists {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM agent_memories WHERE workspace_id=?1 AND agent_id=?2",
                params![workspace_id, agent_id],
                |row| row.get(0),
            )?;
            if count >= MAX_MEMORIES_PER_AGENT {
                return Err(Error::Capacity);
            }
        }
        tx.execute(
            "INSERT INTO agent_memories(workspace_id,agent_id,key,value,created_ms,updated_ms)
             VALUES (?1,?2,?3,?4,?5,?5)
             ON CONFLICT(workspace_id,agent_id,key) DO UPDATE SET value=excluded.value,updated_ms=excluded.updated_ms",
            params![workspace_id, agent_id, key, value, now],
        )?;
        tx.commit()?;
        self.agent_memory_read(workspace_id, agent_id, key)?
            .ok_or(Error::NotFound)
    }

    pub fn agent_memory_read(
        &self,
        workspace_id: &str,
        agent_id: &str,
        key: &str,
    ) -> Result<Option<AgentMemory>> {
        scope(workspace_id, agent_id)?;
        Ok(self
            .connection
            .query_row(
                &format!("{MEMORY_SELECT} WHERE workspace_id=?1 AND agent_id=?2 AND key=?3"),
                params![workspace_id, agent_id, key],
                read_memory,
            )
            .optional()?)
    }

    /// Lists an agent's memories (newest first); `query` filters key and value.
    pub fn agent_memory_search(
        &self,
        workspace_id: &str,
        agent_id: Option<&str>,
        query: Option<&str>,
        limit: u32,
    ) -> Result<Vec<AgentMemory>> {
        if !valid_id(workspace_id) || agent_id.is_some_and(|id| !valid_id(id)) {
            return Err(Error::Invalid("invalid agent memory scope".into()));
        }
        let needle = query
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| {
                let escaped = text
                    .to_lowercase()
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                format!("%{escaped}%")
            });
        let mut statement = self.connection.prepare(&format!(
            "{MEMORY_SELECT} WHERE workspace_id=?1 AND (?2 IS NULL OR agent_id=?2)
             AND (?3 IS NULL OR lower(key) LIKE ?3 ESCAPE '\\' OR lower(value) LIKE ?3 ESCAPE '\\')
             ORDER BY updated_ms DESC, key LIMIT ?4"
        ))?;
        let rows = statement.query_map(
            params![workspace_id, agent_id, needle, limit.clamp(1, 200)],
            read_memory,
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn agent_memory_delete(
        &mut self,
        workspace_id: &str,
        agent_id: &str,
        key: &str,
    ) -> Result<bool> {
        scope(workspace_id, agent_id)?;
        Ok(self.connection.execute(
            "DELETE FROM agent_memories WHERE workspace_id=?1 AND agent_id=?2 AND key=?3",
            params![workspace_id, agent_id, key],
        )? == 1)
    }

    /// The bounded slice of memories injected into the agent's context.
    pub fn agent_memory_context(
        &self,
        workspace_id: &str,
        agent_id: &str,
    ) -> Result<Vec<(String, String)>> {
        let mut budget = CONTEXT_CHARS;
        let mut context = Vec::new();
        for memory in
            self.agent_memory_search(workspace_id, Some(agent_id), None, CONTEXT_ENTRIES as u32)?
        {
            let value: String = memory.value.chars().take(400).collect();
            let cost = memory.key.len() + value.len();
            if cost > budget {
                break;
            }
            budget -= cost;
            context.push((memory.key, value));
        }
        Ok(context)
    }

    /// Records the skill's current state as its next version.
    pub fn snapshot_skill_version(
        &mut self,
        skill_id: &str,
        author: &str,
        note: Option<&str>,
        now: i64,
    ) -> Result<SkillVersion> {
        let tx = self.write()?;
        let skill = crate::skill_registry::read_skill_on(&tx, skill_id)?;
        let version = insert_skill_version(&tx, &skill, author, note, now)?;
        let recorded = skill_version_on(&tx, skill_id, version)?;
        tx.commit()?;
        Ok(recorded)
    }

    pub fn skill_version(&self, skill_id: &str, version: i64) -> Result<SkillVersion> {
        skill_version_on(&self.connection, skill_id, version)
    }

    pub fn list_skill_versions(&self, skill_id: &str) -> Result<Vec<SkillVersion>> {
        if !valid_id(skill_id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        let mut statement = self.connection.prepare(
            "SELECT skill_id,version,author,note,created_ms,snapshot FROM studio_skill_versions
             WHERE skill_id=?1 ORDER BY version DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![skill_id, MAX_VERSIONS_LISTED], read_version)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Restores a skill to `version` and records the restore as a new version.
    pub fn rollback_skill(
        &mut self,
        skill_id: &str,
        version: i64,
        author: &str,
        now: i64,
    ) -> Result<(StudioSkill, SkillVersion)> {
        let tx = self.write()?;
        let target = skill_version_on(&tx, skill_id, version)?;
        let snapshot: StudioSkill = serde_json::from_value(target.snapshot)
            .map_err(|_| Error::Storage("stored skill snapshot is invalid".into()))?;
        // The target, content update and recorded version share one write.
        // Activation is preserved in SQL, never restored from a snapshot.
        let skill = crate::skill_registry::update_skill_on(
            &tx,
            skill_id,
            SkillUpdate {
                name: snapshot.name,
                description: snapshot.description,
                prompt_template: snapshot.prompt_template,
                tags: snapshot.tags,
                preferred_model_class: snapshot.preferred_model_class,
                allowed_tool_ids: snapshot.allowed_tool_ids,
                enabled: false,
            },
            true,
            now,
        )?;
        let note = format!("rollback to v{version}");
        let recorded_version = insert_skill_version(&tx, &skill, author, Some(&note), now)?;
        let recorded = skill_version_on(&tx, skill_id, recorded_version)?;
        tx.commit()?;
        Ok((skill, recorded))
    }

    /// `skill_create` / `skill_update` for the agent tool loop.
    pub fn agent_skill_save(
        &mut self,
        arguments: &Map<String, Value>,
        create: bool,
        author: &str,
        now: i64,
    ) -> Result<Value> {
        let text = |name: &str| {
            arguments
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let id = text("id").ok_or_else(|| Error::Invalid("missing skill id".into()))?;
        let tx = self.write()?;
        let existing = if create {
            None
        } else {
            Some(crate::skill_registry::read_skill_on(&tx, &id)?)
        };
        let pick = |name: &str, current: Option<&str>| {
            text(name)
                .or_else(|| current.map(str::to_owned))
                .ok_or_else(|| Error::Invalid(format!("missing skill field `{name}`")))
        };
        let name = pick("name", existing.as_ref().map(|skill| skill.name.as_str()))?;
        let prompt_template = pick(
            "prompt_template",
            existing
                .as_ref()
                .map(|skill| skill.prompt_template.as_str()),
        )?;
        let description = text("description")
            .or_else(|| existing.as_ref().map(|skill| skill.description.clone()))
            .unwrap_or_default();
        if [&name, &prompt_template, &description]
            .iter()
            .any(|field| contains_secret_material(field))
        {
            return Err(Error::Invalid(
                "skills cannot contain secret material".into(),
            ));
        }
        let tags = match arguments.get("tags") {
            Some(Value::Array(tags)) => tags
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => existing
                .as_ref()
                .map(|skill| skill.tags.clone())
                .unwrap_or_default(),
        };
        let skill = match existing {
            None => crate::skill_registry::create_skill_on(
                &tx,
                SkillDraft {
                    id: id.clone(),
                    name,
                    description,
                    prompt_template,
                    tags,
                    preferred_model_class: Default::default(),
                    allowed_tool_ids: Vec::new(),
                    enabled: true,
                },
                now,
            )?,
            Some(current) => crate::skill_registry::update_skill_on(
                &tx,
                &id,
                SkillUpdate {
                    name,
                    description,
                    prompt_template,
                    tags,
                    preferred_model_class: current.preferred_model_class,
                    allowed_tool_ids: current.allowed_tool_ids,
                    enabled: current.enabled,
                },
                true,
                now,
            )?,
        };
        let version = insert_skill_version(&tx, &skill, author, text("note").as_deref(), now)?;
        tx.commit()?;
        Ok(json!({ "id": skill.id, "name": skill.name, "version": version }))
    }
}

fn skill_version_on(
    connection: &rusqlite::Connection,
    skill_id: &str,
    version: i64,
) -> Result<SkillVersion> {
    connection
        .query_row(
            "SELECT skill_id,version,author,note,created_ms,snapshot FROM studio_skill_versions
             WHERE skill_id=?1 AND version=?2",
            params![skill_id, version],
            read_version,
        )
        .optional()?
        .ok_or(Error::NotFound)
}

fn read_version(row: &rusqlite::Row<'_>) -> rusqlite::Result<SkillVersion> {
    let snapshot: String = row.get(5)?;
    Ok(SkillVersion {
        skill_id: row.get(0)?,
        version: row.get(1)?,
        author: row.get(2)?,
        note: row.get(3)?,
        created_at: row.get(4)?,
        snapshot: serde_json::from_str(&snapshot).unwrap_or(Value::Null),
    })
}
