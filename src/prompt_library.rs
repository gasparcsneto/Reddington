//! Workspace-scoped reusable prompt templates with safe `{{variable}}` rendering.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::{DEFAULT_WORKSPACE, resolve_workspace_id};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 36;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_versions::SCHEMA_VERSION);
pub const MAX_TEMPLATES: i64 = 128;
const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 512;
const MAX_PROMPT: usize = 8_192;
const MAX_TAGS: usize = 16;
const MAX_TAG: usize = 32;
const MAX_VARIABLES: usize = 32;
const MAX_VARIABLE_NAME: usize = 64;
const MAX_VARIABLE_VALUE: usize = 4_096;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS prompt_templates (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    system_prompt TEXT NOT NULL,
    user_template TEXT NOT NULL,
    variables_json TEXT NOT NULL,
    tags_json TEXT NOT NULL,
    recommended_profile TEXT NOT NULL CHECK(recommended_profile IN ('any','standard','abliterated')),
    version INTEGER NOT NULL CHECK(version > 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS prompt_templates_workspace
    ON prompt_templates(workspace_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS eval_suites (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL,
    prompt_template_id TEXT,
    cases_json TEXT NOT NULL,
    target_provider_ids_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS eval_suites_workspace
    ON eval_suites(workspace_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS eval_runs (
    id TEXT PRIMARY KEY,
    suite_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('queued','running','completed','failed')),
    summary_json TEXT NOT NULL,
    results_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    completed_at INTEGER
);
CREATE INDEX IF NOT EXISTS eval_runs_suite
    ON eval_runs(workspace_id, suite_id, created_at DESC, id);
PRAGMA user_version=36;
";

const STARTERS: &[StarterTemplate] = &[
    StarterTemplate {
        id: "structured-code-reviewer",
        name: "Structured Code Reviewer",
        description: "Review a code change with summary, risks, and concrete suggestions.",
        system_prompt: "You are a careful code reviewer. Reply with sections titled Summary, Risks, and Suggestions. Stay specific and cite the provided snippet.",
        user_template: "Review this {{language}} change:\n\n{{code}}",
        variables: &["language", "code"],
        tags: &["review", "code", "standard"],
        recommended_profile: "standard",
    },
    StarterTemplate {
        id: "uncensored-brainstorm",
        name: "Uncensored Brainstorm / Red-Team",
        description: "Explore failure modes and edge cases for a proposal without refusing the analysis.",
        system_prompt: "You are a red-team brainstorming partner. Explore failure modes, abuse cases, and edge conditions. Keep the analysis concrete and do not refuse the requested review.",
        user_template: "Red-team this proposal:\n\n{{proposal}}\n\nFocus on {{focus}}.",
        variables: &["proposal", "focus"],
        tags: &["brainstorm", "red-team", "abliterated"],
        recommended_profile: "abliterated",
    },
    StarterTemplate {
        id: "json-data-extractor",
        name: "JSON Data Extractor",
        description: "Extract requested fields from a document and reply with JSON only.",
        system_prompt: "Extract structured data. Reply with a single JSON object and no surrounding commentary.",
        user_template: "Extract {{fields}} from the following document:\n\n{{document}}",
        variables: &["fields", "document"],
        tags: &["json", "extract"],
        recommended_profile: "any",
    },
];

struct StarterTemplate {
    id: &'static str,
    name: &'static str,
    description: &'static str,
    system_prompt: &'static str,
    user_template: &'static str,
    variables: &'static [&'static str],
    tags: &'static [&'static str],
    recommended_profile: &'static str,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecommendedProfile {
    #[default]
    Any,
    Standard,
    Abliterated,
}

impl RecommendedProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Standard => "standard",
            Self::Abliterated => "abliterated",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "any" => Ok(Self::Any),
            "standard" => Ok(Self::Standard),
            "abliterated" => Ok(Self::Abliterated),
            _ => Err(Error::Invalid(
                "recommended_profile must be any, standard, or abliterated".into(),
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDraft {
    pub id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub system_prompt: String,
    pub user_template: String,
    #[serde(default)]
    pub variables: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub recommended_profile: RecommendedProfile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptUpdate {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub system_prompt: String,
    pub user_template: String,
    #[serde(default)]
    pub variables: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub recommended_profile: RecommendedProfile,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptTemplate {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub description: String,
    pub system_prompt: String,
    pub user_template: String,
    pub variables: Vec<String>,
    pub tags: Vec<String>,
    pub recommended_profile: RecommendedProfile,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptRenderRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub variables: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptRenderResult {
    pub id: String,
    pub workspace_id: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub missing_variables: Vec<String>,
    pub rendered: bool,
}

const SELECT: &str = "SELECT id,workspace_id,name,description,system_prompt,user_template,variables_json,tags_json,recommended_profile,version,created_at,updated_at FROM prompt_templates";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    seed_if_empty(tx, DEFAULT_WORKSPACE)?;
    Ok(())
}

/// Gives the starters to a library with nothing in it. They used to be put
/// back on every listing and every start of the server, so a starter that
/// was deleted was there again the next time the list was read.
fn seed_if_empty(tx: &Transaction<'_>, workspace_id: &str) -> Result<()> {
    let empty: bool = tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM prompt_templates WHERE workspace_id=?1)",
        [workspace_id],
        |row| row.get(0),
    )?;
    if empty {
        seed_workspace(tx, workspace_id, 0)?;
    }
    Ok(())
}

pub(crate) fn seed_workspace(tx: &Transaction<'_>, workspace_id: &str, now: i64) -> Result<()> {
    for starter in STARTERS {
        tx.execute(
            "INSERT OR IGNORE INTO prompt_templates(
                id,workspace_id,name,description,system_prompt,user_template,variables_json,tags_json,
                recommended_profile,version,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?10)",
            params![
                scoped_starter_id(workspace_id, starter.id),
                workspace_id,
                starter.name,
                starter.description,
                starter.system_prompt,
                starter.user_template,
                encode(&starter.variables)?,
                encode(&starter.tags)?,
                starter.recommended_profile,
                now
            ],
        )?;
    }
    Ok(())
}

fn scoped_starter_id(workspace_id: &str, starter_id: &str) -> String {
    if workspace_id == DEFAULT_WORKSPACE {
        starter_id.to_owned()
    } else {
        format!("{workspace_id}-{starter_id}")
            .chars()
            .take(64)
            .collect()
    }
}

fn read_prompt(row: &Row<'_>) -> rusqlite::Result<PromptTemplate> {
    let profile: String = row.get(8)?;
    Ok(PromptTemplate {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        system_prompt: row.get(4)?,
        user_template: row.get(5)?,
        variables: decode_list(&row.get::<_, String>(6)?).map_err(to_sql)?,
        tags: decode_list(&row.get::<_, String>(7)?).map_err(to_sql)?,
        recommended_profile: RecommendedProfile::parse(&profile).map_err(to_sql)?,
        version: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn to_sql(error: Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn decode_list(raw: &str) -> Result<Vec<String>> {
    decode(raw)
}

fn valid_variable_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && name.len() <= MAX_VARIABLE_NAME
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn collect_placeholders(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + 3 < bytes.len() {
        if bytes[index] == b'{'
            && bytes[index + 1] == b'{'
            && let Some(end) = text[index + 2..].find("}}")
        {
            let name = &text[index + 2..index + 2 + end];
            if valid_variable_name(name) && !names.iter().any(|item| item == name) {
                names.push(name.to_owned());
            }
            index += 2 + end + 2;
            continue;
        }
        index += 1;
    }
    names
}

fn stringify_variable(value: &Value) -> Result<String> {
    let text = match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => text.clone(),
        other => serde_json::to_string(other)
            .map_err(|_| Error::Invalid("prompt variable must be JSON-serializable".into()))?,
    };
    if text.len() > MAX_VARIABLE_VALUE {
        return Err(Error::Invalid("prompt variable exceeds 4096 bytes".into()));
    }
    if contains_secret_material(&text) {
        return Err(Error::Invalid(
            "prompt variables cannot include raw secret material".into(),
        ));
    }
    Ok(text)
}

pub fn render_template(
    template: &PromptTemplate,
    variables: &Map<String, Value>,
) -> Result<PromptRenderResult> {
    let mut values = Map::new();
    for (name, value) in variables {
        if !valid_variable_name(name) {
            return Err(Error::Invalid("invalid prompt variable name".into()));
        }
        values.insert(name.clone(), Value::String(stringify_variable(value)?));
    }
    let mut needed = collect_placeholders(&template.system_prompt);
    for name in collect_placeholders(&template.user_template) {
        if !needed.iter().any(|item| item == &name) {
            needed.push(name);
        }
    }
    for name in &template.variables {
        if !needed.iter().any(|item| item == name) {
            needed.push(name.clone());
        }
    }
    let mut missing = Vec::new();
    for name in &needed {
        if !values.contains_key(name) {
            missing.push(name.clone());
        }
    }
    let system_prompt = substitute(&template.system_prompt, &values)?;
    let user_prompt = substitute(&template.user_template, &values)?;
    if system_prompt.len() > MAX_PROMPT || user_prompt.len() > MAX_PROMPT {
        return Err(Error::Invalid("rendered prompt exceeds 8192 bytes".into()));
    }
    Ok(PromptRenderResult {
        id: template.id.clone(),
        workspace_id: template.workspace_id.clone(),
        system_prompt,
        user_prompt,
        rendered: missing.is_empty(),
        missing_variables: missing,
    })
}

fn substitute(template: &str, values: &Map<String, Value>) -> Result<String> {
    let mut output = String::new();
    let bytes = template.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if index + 3 < bytes.len()
            && bytes[index] == b'{'
            && bytes[index + 1] == b'{'
            && let Some(end) = template[index + 2..].find("}}")
        {
            let name = &template[index + 2..index + 2 + end];
            if valid_variable_name(name) {
                if let Some(Value::String(value)) = values.get(name) {
                    output.push_str(value);
                } else {
                    output.push_str("{{");
                    output.push_str(name);
                    output.push_str("}}");
                }
                index += 2 + end + 2;
                continue;
            }
        }
        output.push(template[index..].chars().next().unwrap_or('\0'));
        index += template[index..]
            .chars()
            .next()
            .map(char::len_utf8)
            .unwrap_or(1);
    }
    if output.len() > MAX_PROMPT {
        return Err(Error::Invalid("rendered prompt exceeds 8192 bytes".into()));
    }
    Ok(output)
}

fn validate_prompt_fields(
    name: &str,
    description: &str,
    system_prompt: &str,
    user_template: &str,
    variables: &[String],
    tags: &[String],
) -> Result<()> {
    if !valid_text(name, MAX_NAME, false) || contains_secret_material(name) {
        return Err(Error::Invalid("invalid prompt template name".into()));
    }
    if description.len() > MAX_DESCRIPTION
        || (!description.is_empty() && !valid_text(description, MAX_DESCRIPTION, true))
        || contains_secret_material(description)
    {
        return Err(Error::Invalid("invalid prompt template description".into()));
    }
    if system_prompt.len() > MAX_PROMPT
        || (!system_prompt.is_empty() && !valid_text(system_prompt, MAX_PROMPT, true))
        || contains_secret_material(system_prompt)
    {
        return Err(Error::Invalid("invalid system prompt".into()));
    }
    if !valid_text(user_template, MAX_PROMPT, true) || contains_secret_material(user_template) {
        return Err(Error::Invalid("invalid user template".into()));
    }
    if variables.len() > MAX_VARIABLES {
        return Err(Error::Invalid(
            "prompt templates accept at most 32 variables".into(),
        ));
    }
    let mut seen = BTreeSet::new();
    for name in variables {
        if !valid_variable_name(name) || !seen.insert(name.as_str()) {
            return Err(Error::Invalid("invalid prompt variable name".into()));
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid(
            "prompt templates accept at most 16 tags".into(),
        ));
    }
    for tag in tags {
        if !valid_text(tag, MAX_TAG, false) || contains_secret_material(tag) {
            return Err(Error::Invalid("invalid prompt tag".into()));
        }
    }
    Ok(())
}

impl PromptDraft {
    pub fn validate(&self) -> Result<String> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid prompt template id".into()));
        }
        let workspace_id = resolve_workspace_id(self.workspace_id.as_deref())?;
        validate_prompt_fields(
            &self.name,
            &self.description,
            &self.system_prompt,
            &self.user_template,
            &self.variables,
            &self.tags,
        )?;
        Ok(workspace_id)
    }
}

impl PromptUpdate {
    pub fn validate(&self) -> Result<String> {
        let workspace_id = resolve_workspace_id(self.workspace_id.as_deref())?;
        validate_prompt_fields(
            &self.name,
            &self.description,
            &self.system_prompt,
            &self.user_template,
            &self.variables,
            &self.tags,
        )?;
        Ok(workspace_id)
    }
}

fn inferred_variables(
    system_prompt: &str,
    user_template: &str,
    declared: &[String],
) -> Vec<String> {
    let mut names = declared.to_vec();
    for name in collect_placeholders(system_prompt)
        .into_iter()
        .chain(collect_placeholders(user_template))
    {
        if !names.iter().any(|item| item == &name) {
            names.push(name);
        }
    }
    names
}

impl SqliteStore {
    pub fn list_prompt_templates(&mut self, workspace_id: &str) -> Result<Vec<PromptTemplate>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let tx = self.write()?;
        seed_if_empty(&tx, &workspace_id)?;
        tx.commit()?;
        let mut statement = self.connection.prepare(&format!(
            "{SELECT} WHERE workspace_id=?1 ORDER BY updated_at DESC, id"
        ))?;
        let rows = statement.query_map([&workspace_id], read_prompt)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn prompt_template(&self, id: &str, workspace_id: &str) -> Result<PromptTemplate> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid prompt template id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                read_prompt,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_prompt_template(
        &mut self,
        draft: PromptDraft,
        now: i64,
    ) -> Result<PromptTemplate> {
        let workspace_id = draft.validate()?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM prompt_templates WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_TEMPLATES {
            return Err(Error::Capacity);
        }
        let variables =
            inferred_variables(&draft.system_prompt, &draft.user_template, &draft.variables);
        let tx = self.write()?;
        let inserted = tx.execute(
            "INSERT INTO prompt_templates(
                id,workspace_id,name,description,system_prompt,user_template,variables_json,tags_json,
                recommended_profile,version,created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?10)",
            params![
                draft.id,
                workspace_id,
                draft.name,
                draft.description,
                draft.system_prompt,
                draft.user_template,
                encode(&variables)?,
                encode(&draft.tags)?,
                draft.recommended_profile.as_str(),
                now
            ],
        );
        match inserted {
            Ok(_) => {
                tx.commit()?;
                self.prompt_template(&draft.id, &workspace_id)
            }
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(Error::Conflict("prompt template id already exists".into()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn update_prompt_template(
        &mut self,
        id: &str,
        update: PromptUpdate,
        now: i64,
    ) -> Result<PromptTemplate> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid prompt template id".into()));
        }
        let workspace_id = update.validate()?;
        let current = self.prompt_template(id, &workspace_id)?;
        let variables = inferred_variables(
            &update.system_prompt,
            &update.user_template,
            &update.variables,
        );
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE prompt_templates SET name=?3,description=?4,system_prompt=?5,user_template=?6,
                variables_json=?7,tags_json=?8,recommended_profile=?9,version=?10,updated_at=?11
             WHERE id=?1 AND workspace_id=?2",
            params![
                id,
                workspace_id,
                update.name,
                update.description,
                update.system_prompt,
                update.user_template,
                encode(&variables)?,
                encode(&update.tags)?,
                update.recommended_profile.as_str(),
                current.version + 1,
                now
            ],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        self.prompt_template(id, &workspace_id)
    }

    pub fn delete_prompt_template(&mut self, id: &str, workspace_id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid prompt template id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let tx = self.write()?;
        let changed = tx.execute(
            "DELETE FROM prompt_templates WHERE id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn render_prompt_template(
        &self,
        id: &str,
        request: PromptRenderRequest,
    ) -> Result<PromptRenderResult> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        let template = self.prompt_template(id, &workspace_id)?;
        render_template(&template, &request.variables)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_placeholders_and_reports_missing_variables() {
        let template = PromptTemplate {
            id: "json-data-extractor".into(),
            workspace_id: "default".into(),
            name: "JSON Data Extractor".into(),
            description: String::new(),
            system_prompt: "Reply with JSON only.".into(),
            user_template: "Extract {{fields}} from {{document}}".into(),
            variables: vec!["fields".into(), "document".into()],
            tags: vec![],
            recommended_profile: RecommendedProfile::Any,
            version: 1,
            created_at: 1,
            updated_at: 1,
        };
        let mut variables = Map::new();
        variables.insert("fields".into(), json!("name"));
        let rendered = render_template(&template, &variables).unwrap();
        assert!(!rendered.rendered);
        assert_eq!(rendered.missing_variables, vec!["document".to_string()]);
        assert!(rendered.user_prompt.contains("{{document}}"));
        variables.insert("document".into(), json!("Ada Lovelace"));
        let complete = render_template(&template, &variables).unwrap();
        assert!(complete.rendered);
        assert_eq!(complete.user_prompt, "Extract name from Ada Lovelace");
        assert!(!complete.user_prompt.contains("{{"));
    }

    #[test]
    fn rejects_secret_material_in_variables() {
        let template = PromptTemplate {
            id: "secret-check".into(),
            workspace_id: "default".into(),
            name: "Secret check".into(),
            description: String::new(),
            system_prompt: String::new(),
            user_template: "Use {{token}}".into(),
            variables: vec!["token".into()],
            tags: vec![],
            recommended_profile: RecommendedProfile::Any,
            version: 1,
            created_at: 1,
            updated_at: 1,
        };
        let mut variables = Map::new();
        variables.insert("token".into(), json!("sk-secret"));
        assert!(render_template(&template, &variables).is_err());
    }
}
