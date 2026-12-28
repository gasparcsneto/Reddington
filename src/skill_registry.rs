//! Persistent Studio skills that bind reusable instructions to agent and LLM nodes.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: i64 = 31;
pub const MAX_SKILLS: i64 = 256;
const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 512;
const MAX_TEMPLATE: usize = 8_192;
const MAX_TAGS: usize = 16;
const MAX_TAG: usize = 32;
const MAX_TOOLS: usize = 32;

pub(crate) const SCHEMA: &str = "
CREATE TABLE studio_skills (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    prompt_template TEXT NOT NULL,
    tags TEXT NOT NULL,
    preferred_model_class TEXT NOT NULL CHECK(preferred_model_class IN ('standard','abliterated','any')),
    allowed_tool_ids TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    updated_ms INTEGER NOT NULL
);
CREATE INDEX studio_skills_updated ON studio_skills(updated_ms DESC, id);
CREATE TABLE mcp_connectors (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    transport TEXT NOT NULL CHECK(transport IN ('http','stdio','builtin')),
    endpoint TEXT,
    command TEXT,
    api_key_env TEXT,
    tags TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    health_status TEXT NOT NULL CHECK(health_status IN ('unknown','healthy','unhealthy','disabled')),
    last_check_ms INTEGER,
    updated_ms INTEGER NOT NULL
);
CREATE INDEX mcp_connectors_updated ON mcp_connectors(updated_ms DESC, id);
CREATE TABLE workflow_switch_traces (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    branch TEXT NOT NULL,
    matched_rule INTEGER,
    rules TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id)
);
CREATE TABLE workflow_subworkflow_traces (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    depth INTEGER NOT NULL CHECK(depth >= 1),
    permission_mode TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('planned','succeeded','failed')),
    steps TEXT NOT NULL,
    output TEXT,
    created_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id)
);
ALTER TABLE steps ADD COLUMN chosen_branch TEXT;
CREATE TABLE workflow_inputs_v31 (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    port TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal>=0 AND ordinal<8),
    source_id TEXT NOT NULL,
    source_port TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','produced','skipped')),
    decision TEXT,
    CHECK((state='skipped')=(decision IS NOT NULL)),
    PRIMARY KEY(run_id,node_id,port),
    UNIQUE(run_id,node_id,ordinal),
    FOREIGN KEY(run_id,node_id) REFERENCES steps(run_id,node_id),
    FOREIGN KEY(run_id,source_id) REFERENCES steps(run_id,node_id),
    FOREIGN KEY(run_id,decision) REFERENCES steps(run_id,node_id)
);
INSERT INTO workflow_inputs_v31 SELECT * FROM workflow_inputs;
DROP TABLE workflow_inputs;
ALTER TABLE workflow_inputs_v31 RENAME TO workflow_inputs;
CREATE INDEX workflow_inputs_source ON workflow_inputs(run_id,source_id,node_id,ordinal);
PRAGMA user_version=31;
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreferredModelClass {
    Standard,
    Abliterated,
    #[default]
    Any,
}

impl PreferredModelClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Abliterated => "abliterated",
            Self::Any => "any",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "standard" => Ok(Self::Standard),
            "abliterated" => Ok(Self::Abliterated),
            "any" => Ok(Self::Any),
            _ => Err(Error::Storage("stored skill model class is invalid".into())),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDraft {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub prompt_template: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub preferred_model_class: PreferredModelClass,
    #[serde(default)]
    pub allowed_tool_ids: Vec<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillUpdate {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub prompt_template: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub preferred_model_class: PreferredModelClass,
    #[serde(default)]
    pub allowed_tool_ids: Vec<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioSkill {
    pub id: String,
    pub name: String,
    pub description: String,
    pub prompt_template: String,
    pub tags: Vec<String>,
    pub preferred_model_class: PreferredModelClass,
    pub allowed_tool_ids: Vec<String>,
    pub enabled: bool,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SkillQuery {
    pub q: Option<String>,
    pub enabled: Option<bool>,
}

fn encode_list(values: &[String]) -> Result<String> {
    serde_json::to_string(values).map_err(|_| Error::Invalid("invalid list encoding".into()))
}

fn decode_list(raw: &str) -> Result<Vec<String>> {
    serde_json::from_str(raw).map_err(|_| Error::Storage("stored list is invalid".into()))
}

fn validate_tags(tags: &[String]) -> Result<()> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid("skills accept at most 16 tags".into()));
    }
    for tag in tags {
        if !valid_text(tag, MAX_TAG, false) || contains_secret_material(tag) {
            return Err(Error::Invalid("invalid skill tag".into()));
        }
    }
    Ok(())
}

fn validate_ids(ids: &[String], label: &str) -> Result<()> {
    if ids.len() > MAX_TOOLS {
        return Err(Error::Invalid(format!(
            "{label} accepts at most {MAX_TOOLS} ids"
        )));
    }
    for id in ids {
        if !valid_id(id) {
            return Err(Error::Invalid(format!("invalid {label} id")));
        }
    }
    Ok(())
}

impl SkillDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        SkillUpdate {
            name: self.name.clone(),
            description: self.description.clone(),
            prompt_template: self.prompt_template.clone(),
            tags: self.tags.clone(),
            preferred_model_class: self.preferred_model_class,
            allowed_tool_ids: self.allowed_tool_ids.clone(),
            enabled: self.enabled,
        }
        .validate()
    }
}

impl SkillUpdate {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.name, MAX_NAME, false) {
            return Err(Error::Invalid(
                "skill name must contain 1 to 120 bytes".into(),
            ));
        }
        if self.description.len() > MAX_DESCRIPTION
            || (!self.description.is_empty()
                && !valid_text(&self.description, MAX_DESCRIPTION, true))
        {
            return Err(Error::Invalid("invalid skill description".into()));
        }
        if !valid_text(&self.prompt_template, MAX_TEMPLATE, true) {
            return Err(Error::Invalid(
                "skill prompt template must contain 1 to 8192 bytes".into(),
            ));
        }
        if contains_secret_material(&self.name)
            || contains_secret_material(&self.description)
            || contains_secret_material(&self.prompt_template)
        {
            return Err(Error::Invalid(
                "skill fields cannot include secret material".into(),
            ));
        }
        validate_tags(&self.tags)?;
        validate_ids(&self.allowed_tool_ids, "allowed tool")?;
        Ok(())
    }
}

fn read_skill(row: &Row<'_>) -> rusqlite::Result<StudioSkill> {
    let class: String = row.get(5)?;
    let tags: String = row.get(4)?;
    let tools: String = row.get(6)?;
    Ok(StudioSkill {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        prompt_template: row.get(3)?,
        tags: decode_list(&tags).map_err(|_| rusqlite::Error::InvalidQuery)?,
        preferred_model_class: PreferredModelClass::parse(&class)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        allowed_tool_ids: decode_list(&tools).map_err(|_| rusqlite::Error::InvalidQuery)?,
        enabled: row.get::<_, i64>(7)? == 1,
        updated_at: row.get(8)?,
    })
}

const SELECT: &str = "SELECT id,name,description,prompt_template,tags,preferred_model_class,allowed_tool_ids,enabled,updated_ms FROM studio_skills";

pub(crate) fn read_skill_on(connection: &rusqlite::Connection, id: &str) -> Result<StudioSkill> {
    if !valid_id(id) {
        return Err(Error::Invalid("invalid skill id".into()));
    }
    connection
        .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_skill)
        .optional()?
        .ok_or(Error::NotFound)
}

pub(crate) fn create_skill_on(
    tx: &rusqlite::Transaction<'_>,
    draft: SkillDraft,
    now: i64,
) -> Result<StudioSkill> {
    draft.validate()?;
    let count: i64 =
        tx.query_row("SELECT COUNT(*) FROM studio_skills", [], |row| row.get(0))?;
    if count >= MAX_SKILLS {
        return Err(Error::Capacity);
    }
    let inserted = tx.execute(
        "INSERT INTO studio_skills(id,name,description,prompt_template,tags,preferred_model_class,allowed_tool_ids,enabled,updated_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            draft.id,
            draft.name,
            draft.description,
            draft.prompt_template,
            encode_list(&draft.tags)?,
            draft.preferred_model_class.as_str(),
            encode_list(&draft.allowed_tool_ids)?,
            i64::from(draft.enabled),
            now
        ],
    );
    match inserted {
        Ok(_) => read_skill_on(tx, &draft.id),
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            Err(Error::Conflict("skill id already exists".into()))
        }
        Err(error) => Err(error.into()),
    }
}

/// Changes skill content on an existing write transaction. A rollback or
/// recorded edit preserves activation at write time, including other workers.
pub(crate) fn update_skill_on(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    update: SkillUpdate,
    preserve_enabled: bool,
    now: i64,
) -> Result<StudioSkill> {
    if !valid_id(id) {
        return Err(Error::Invalid("invalid skill id".into()));
    }
    update.validate()?;
    let changed = tx.execute(
        "UPDATE studio_skills SET name=?2,description=?3,prompt_template=?4,tags=?5,preferred_model_class=?6,allowed_tool_ids=?7,enabled=CASE WHEN ?10 THEN enabled ELSE ?8 END,updated_ms=?9 WHERE id=?1",
        params![
            id,
            update.name,
            update.description,
            update.prompt_template,
            encode_list(&update.tags)?,
            update.preferred_model_class.as_str(),
            encode_list(&update.allowed_tool_ids)?,
            i64::from(update.enabled),
            now,
            preserve_enabled
        ],
    )?;
    if changed != 1 {
        return Err(Error::NotFound);
    }
    Ok(tx.query_row(&format!("{SELECT} WHERE id=?1"), [id], read_skill)?)
}

impl SqliteStore {
    pub fn list_studio_skills(&self, query: &SkillQuery) -> Result<Vec<StudioSkill>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY updated_ms DESC, id"))?;
        let rows = statement.query_map([], read_skill)?;
        let mut skills = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some(enabled) = query.enabled {
            skills.retain(|skill| skill.enabled == enabled);
        }
        if let Some(text) = query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let needle = text.to_ascii_lowercase();
            skills.retain(|skill| {
                skill.id.to_ascii_lowercase().contains(&needle)
                    || skill.name.to_ascii_lowercase().contains(&needle)
                    || skill.description.to_ascii_lowercase().contains(&needle)
                    || skill
                        .tags
                        .iter()
                        .any(|tag| tag.to_ascii_lowercase().contains(&needle))
            });
        }
        Ok(skills)
    }

    pub fn studio_skill(&self, id: &str) -> Result<StudioSkill> {
        read_skill_on(&self.connection, id)
    }

    pub fn create_studio_skill(&mut self, draft: SkillDraft, now: i64) -> Result<StudioSkill> {
        self.create_skill_inner(draft, None, now)
    }

    /// A portable import is a new, disabled skill and its first history entry.
    pub fn import_skill_markdown(
        &mut self,
        document: &str,
        author: &str,
        now: i64,
    ) -> Result<StudioSkill> {
        let draft = crate::skill_markdown::parse(document)?;
        self.create_skill_inner(draft, Some((author, Some("imported SKILL.md"))), now)
    }

    fn create_skill_inner(
        &mut self,
        draft: SkillDraft,
        history: Option<(&str, Option<&str>)>,
        now: i64,
    ) -> Result<StudioSkill> {
        draft.validate()?;
        let tx = self.write()?;
        let skill = create_skill_on(&tx, draft, now)?;
        if let Some((author, note)) = history {
            crate::agent_memory::insert_skill_version(&tx, &skill, author, note, now)?;
        }
        tx.commit()?;
        Ok(skill)
    }

    /// A Studio create and its first history row commit together.
    pub fn create_studio_skill_recorded(
        &mut self,
        draft: SkillDraft,
        author: &str,
        now: i64,
    ) -> Result<StudioSkill> {
        self.create_skill_inner(draft, Some((author, None)), now)
    }

    pub fn update_studio_skill(
        &mut self,
        id: &str,
        update: SkillUpdate,
        now: i64,
    ) -> Result<StudioSkill> {
        self.update_skill_inner(id, update, None, false, now)
    }

    /// Editing instructions in the Studio cannot implicitly activate a skill.
    pub fn edit_studio_skill_recorded(
        &mut self,
        id: &str,
        update: SkillUpdate,
        author: &str,
        now: i64,
    ) -> Result<StudioSkill> {
        self.update_skill_inner(id, update, Some((author, Some("edited"))), true, now)
    }

    /// The legacy full PUT explicitly includes activation, unlike an edit.
    pub fn update_studio_skill_recorded(
        &mut self,
        id: &str,
        update: SkillUpdate,
        author: &str,
        now: i64,
    ) -> Result<StudioSkill> {
        self.update_skill_inner(id, update, Some((author, None)), false, now)
    }

    fn update_skill_inner(
        &mut self,
        id: &str,
        update: SkillUpdate,
        history: Option<(&str, Option<&str>)>,
        preserve_enabled: bool,
        now: i64,
    ) -> Result<StudioSkill> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        update.validate()?;
        let tx = self.write()?;
        let skill = update_skill_on(&tx, id, update, preserve_enabled, now)?;
        if let Some((author, note)) = history {
            crate::agent_memory::insert_skill_version(&tx, &skill, author, note, now)?;
        }
        tx.commit()?;
        Ok(skill)
    }

    pub fn set_studio_skill_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        now: i64,
    ) -> Result<StudioSkill> {
        self.set_studio_skill_enabled_recorded(id, enabled, "local", now)
    }

    /// A person's explicit toggle records a version on the same connection
    /// and in the same transaction as the state change. Repeated requests
    /// for the same state do not change the timestamp or create a version.
    pub fn set_studio_skill_enabled_recorded(
        &mut self,
        id: &str,
        enabled: bool,
        author: &str,
        now: i64,
    ) -> Result<StudioSkill> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        let tx = self.write()?;
        let mut skill = tx
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_skill)
            .optional()?
            .ok_or(Error::NotFound)?;
        if skill.enabled == enabled {
            tx.commit()?;
            return Ok(skill);
        }
        tx.execute(
            "UPDATE studio_skills SET enabled=?2,updated_ms=?3 WHERE id=?1",
            params![id, i64::from(enabled), now],
        )?;
        skill.enabled = enabled;
        skill.updated_at = now;
        let note = if enabled { "enabled" } else { "disabled" };
        crate::agent_memory::insert_skill_version(&tx, &skill, author, Some(note), now)?;
        tx.commit()?;
        Ok(skill)
    }

    pub fn delete_studio_skill(&mut self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        let tx = self.write()?;
        let changed = tx.execute("DELETE FROM studio_skills WHERE id=?1", [id])?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        // Its history goes with it: left behind, a new skill given the same
        // id could be rolled back to the deleted one's text.
        tx.execute("DELETE FROM studio_skill_versions WHERE skill_id=?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn studio_skill_template(&self, skill_id: &str) -> Result<Option<String>> {
        if !valid_id(skill_id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        Ok(self
            .connection
            .query_row(
                "SELECT prompt_template FROM studio_skills WHERE id=?1 AND enabled=1",
                [skill_id],
                |row| row.get(0),
            )
            .optional()?)
    }
}
