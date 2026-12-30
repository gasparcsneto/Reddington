//! Persistent heterogeneous agent profiles, routing, and delegation traces.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::model_providers::{
    Classification, Locality, ModelProvider, ProviderKind, contains_secret_material,
};
use crate::permission::{PermissionMode, action_class, effective_mode, is_plan, requires_approval};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 28;
pub(crate) const IR_VERSION: u32 = 8;
pub const MAX_PROFILES: i64 = 64;
pub const MAX_DEPTH: u32 = 8;
pub const DEFAULT_DEPTH: u32 = 3;
pub const DEFAULT_TIMEOUT_MS: i64 = 40_000;
const MAX_NAME: usize = 120;
const MAX_INSTRUCTIONS: usize = 4_096;
const MAX_SKILLS: usize = 16;
pub(crate) const MAX_TOOLS: usize = 16;
const MAX_SUMMARY: usize = 2_048;
/// What an agent answers is kept whole up to here, like a router's reply.
const MAX_REPLY: usize = 8_192;

pub(crate) const SCHEMA: &str = "
CREATE TABLE agent_profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    harness TEXT NOT NULL,
    provider_id TEXT,
    fallback_provider_id TEXT,
    routing_classification TEXT CHECK(routing_classification IS NULL OR routing_classification IN ('standard','abliterated')),
    routing_locality TEXT CHECK(routing_locality IS NULL OR routing_locality IN ('local','cloud')),
    skill_ids TEXT NOT NULL,
    system_instructions TEXT,
    permission_mode TEXT NOT NULL CHECK(permission_mode IN ('manual','auto','plan','full_access')),
    max_delegation_depth INTEGER NOT NULL CHECK(max_delegation_depth BETWEEN 1 AND 8),
    timeout_ms INTEGER NOT NULL CHECK(timeout_ms BETWEEN 1000 AND 120000),
    allowed_skills TEXT NOT NULL,
    allowed_tools TEXT NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    builtin INTEGER NOT NULL CHECK(builtin IN (0,1)),
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms >= created_ms)
);
CREATE TABLE agent_profile_events (
    sequence INTEGER PRIMARY KEY,
    profile_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('created','updated','removed','seeded')),
    actor TEXT NOT NULL,
    time_ms INTEGER NOT NULL
);
CREATE TABLE agent_delegation_traces (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id INTEGER NOT NULL REFERENCES runs(id),
    node_id TEXT NOT NULL,
    agent_id TEXT,
    agent_name TEXT,
    harness TEXT,
    provider_id TEXT,
    fallback_provider_id TEXT,
    model_id TEXT,
    classification TEXT,
    locality TEXT,
    permission_mode TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('planned','awaiting_approval','running','succeeded','failed','blocked')),
    depth INTEGER NOT NULL CHECK(depth >= 1),
    duration_ms INTEGER,
    summary TEXT,
    output TEXT,
    created_ms INTEGER NOT NULL,
    finished_ms INTEGER,
    UNIQUE(run_id, node_id)
);
CREATE INDEX agent_delegation_traces_run ON agent_delegation_traces(run_id, node_id);
PRAGMA user_version=28;
";

const SEED: &str = "
INSERT OR IGNORE INTO agent_profiles(
    id,name,harness,provider_id,fallback_provider_id,routing_classification,routing_locality,
    skill_ids,system_instructions,permission_mode,max_delegation_depth,timeout_ms,
    allowed_skills,allowed_tools,enabled,builtin,revision,created_ms,updated_ms
) VALUES
(
    'local-writer','Local writer','local_llama','llama-local',NULL,'standard','local',
    '[]','Write a concise, useful reply from the workflow input.','auto',3,40000,
    '[]','[]',1,1,1,0,0
),
(
    'local-reviewer','Local reviewer','openai_compatible','llama-local','llama-local','standard','local',
    '[]','Review the previous agent output and return a short critique.','auto',3,40000,
    '[]','[]',1,1,1,0,0
);
INSERT INTO agent_profile_events(profile_id,kind,actor,time_ms)
SELECT id,'seeded','system',0 FROM agent_profiles
WHERE builtin=1 AND NOT EXISTS(
    SELECT 1 FROM agent_profile_events WHERE profile_id=agent_profiles.id AND kind='seeded'
);
";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_classification: Option<Classification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_locality: Option<Locality>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_ids: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_tools: Option<Vec<String>>,
    /// Upper bound of tool calls in one agent step (1–16, default 6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_iterations: Option<u32>,
    /// Where the file and shell tools work: `shared` (one folder for all
    /// agents) or `run` (a sandbox of this run's own). Unset follows the instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
}

impl AgentBinding {
    pub fn validate(&self) -> Result<()> {
        if self.profile_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(Error::Invalid("invalid agent profile id".into()));
        }
        if let Some(harness) = &self.harness {
            validate_harness(harness)?;
        }
        if self.provider_id.as_deref().is_some_and(|id| !valid_id(id)) {
            return Err(Error::Invalid("invalid agent provider id".into()));
        }
        if self
            .fallback_provider_id
            .as_deref()
            .is_some_and(|id| !valid_id(id))
        {
            return Err(Error::Invalid("invalid fallback provider id".into()));
        }
        validate_id_list(self.skill_ids.as_deref(), "skill")?;
        validate_id_list(self.allowed_skills.as_deref(), "allowed skill")?;
        validate_id_list(self.allowed_tools.as_deref(), "allowed tool")?;
        if self
            .max_tool_iterations
            .is_some_and(|turns| !(1..=crate::agent_tools::MAX_ITERATIONS).contains(&turns))
        {
            return Err(Error::Invalid(
                "max_tool_iterations must be between 1 and 16".into(),
            ));
        }
        if self
            .sandbox
            .as_deref()
            .is_some_and(|scope| crate::sandbox::Scope::parse(scope).is_none())
        {
            return Err(Error::Invalid(
                "agent sandbox must be `shared` or `run`".into(),
            ));
        }
        if let Some(text) = &self.system_instructions
            && !valid_text(text, MAX_INSTRUCTIONS, true)
        {
            return Err(Error::Invalid("invalid agent system instructions".into()));
        }
        if let Some(prompt) = &self.prompt
            && !valid_text(prompt, MAX_INSTRUCTIONS, true)
        {
            return Err(Error::Invalid("invalid agent prompt".into()));
        }
        if let Some(path) = &self.prompt_path
            && !crate::model::valid_payload_path(path)
        {
            return Err(Error::Invalid("invalid agent prompt path".into()));
        }
        if let Some(field) = &self.output_field
            && !valid_id(field)
        {
            return Err(Error::Invalid("invalid agent output field".into()));
        }
        if let Some(depth) = self.max_depth
            && !(1..=MAX_DEPTH).contains(&depth)
        {
            return Err(Error::Invalid(
                "max delegation depth must be from 1 to 8".into(),
            ));
        }
        if let Some(timeout) = self.timeout_ms
            && !(1_000..=120_000).contains(&timeout)
        {
            return Err(Error::Invalid(
                "agent timeout must be from 1000 to 120000 ms".into(),
            ));
        }
        if self.profile_id.is_none() && self.provider_id.is_none() && self.harness.is_none() {
            return Err(Error::Invalid(
                "agent nodes require a profile, harness, or provider".into(),
            ));
        }
        let encoded = serde_json::to_string(self).unwrap_or_default();
        if contains_secret_material(&encoded) {
            return Err(Error::Invalid(
                "agent bindings cannot include secret material".into(),
            ));
        }
        Ok(())
    }

    pub fn output_key(&self) -> &str {
        self.output_field.as_deref().unwrap_or("reply")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProfileDraft {
    pub id: String,
    pub name: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_classification: Option<Classification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_locality: Option<Locality>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instructions: Option<String>,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    #[serde(default = "default_depth")]
    pub max_delegation_depth: u32,
    #[serde(default = "default_timeout")]
    pub timeout_ms: i64,
    #[serde(default)]
    pub allowed_skills: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn default_depth() -> u32 {
    DEFAULT_DEPTH
}

fn default_timeout() -> i64 {
    DEFAULT_TIMEOUT_MS
}

fn enabled_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProfileUpdate {
    pub expected_revision: i64,
    pub name: String,
    pub harness: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_classification: Option<Classification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_locality: Option<Locality>,
    #[serde(default)]
    pub skill_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_instructions: Option<String>,
    pub permission_mode: PermissionMode,
    pub max_delegation_depth: u32,
    pub timeout_ms: i64,
    #[serde(default)]
    pub allowed_skills: Vec<String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentProfile {
    pub id: String,
    pub name: String,
    pub harness: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_classification: Option<Classification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_locality: Option<Locality>,
    pub skill_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_instructions: Option<String>,
    pub permission_mode: PermissionMode,
    pub max_delegation_depth: u32,
    pub timeout_ms: i64,
    pub allowed_skills: Vec<String>,
    pub allowed_tools: Vec<String>,
    pub enabled: bool,
    pub builtin: bool,
    pub revision: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ResolvedRoute {
    pub agent_id: Option<String>,
    pub agent_name: String,
    pub harness: String,
    pub provider_id: String,
    pub model_id: String,
    pub classification: Classification,
    pub locality: Locality,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_model_id: Option<String>,
    pub skill_ids: Vec<String>,
    pub permission_mode: PermissionMode,
    pub max_depth: u32,
    pub timeout_ms: i64,
    pub requires_approval: bool,
    pub dry_run: bool,
}

/// Read-only profile routing check; the profile's existing JSON fields stay
/// at the top level of the response for clients of the old resolve endpoint.
#[derive(Clone, Debug, Serialize)]
pub struct AgentProfileResolution {
    #[serde(flatten)]
    pub profile: AgentProfile,
    pub resolution: ProfileRouteResolution,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProfileRouteResolution {
    pub state: &'static str,
    pub check_scope: &'static str,
    pub remote_verified: bool,
    pub route: Option<ResolvedRoute>,
    pub primary: Option<ProfileProviderConfiguration>,
    pub fallback: Option<ProfileProviderConfiguration>,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProfileProviderConfiguration {
    pub provider_id: String,
    pub configured: bool,
    pub issues: Vec<&'static str>,
}

fn profile_provider_configuration(provider: &ModelProvider) -> ProfileProviderConfiguration {
    let mut issues = Vec::new();
    if !provider.enabled {
        issues.push("provider is disabled");
    }
    if provider.kind == ProviderKind::Acp {
        issues.push("ACP serves direct chat harness sessions, not workflow agents");
    } else if !can_dispatch(provider) {
        issues.push("provider has no configured model endpoint");
    }
    if provider.secret_required && !provider.secret_configured {
        issues.push("referenced secret is not configured");
    }
    ProfileProviderConfiguration {
        provider_id: provider.id.clone(),
        configured: issues.is_empty(),
        issues,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DelegationTrace {
    pub id: i64,
    pub run_id: i64,
    pub node_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub classification: Option<Classification>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locality: Option<Locality>,
    pub permission_mode: PermissionMode,
    pub status: String,
    pub depth: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
    pub created_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct AgentDispatch {
    pub route: ResolvedRoute,
    pub provider: ModelProvider,
    pub fallback: Option<ModelProvider>,
    pub prompt: String,
    pub timeout_ms: i64,
    pub images: Vec<String>,
    /// Tool protocol and agent memories, set when the step runs a tool loop.
    pub system_prompt: Option<String>,
}

pub fn validate_harness(harness: &str) -> Result<()> {
    if matches!(harness, "hermes_acp" | "openai_compatible" | "local_llama") || valid_id(harness) {
        Ok(())
    } else {
        Err(Error::Invalid(
            "harness must be hermes_acp, openai_compatible, local_llama, or a provider id".into(),
        ))
    }
}

fn validate_id_list(values: Option<&[String]>, label: &str) -> Result<()> {
    let Some(values) = values else {
        return Ok(());
    };
    if values.len() > MAX_SKILLS || values.iter().any(|id| !valid_id(id)) {
        return Err(Error::Invalid(format!("invalid {label} list")));
    }
    if values.iter().collect::<BTreeSet<_>>().len() != values.len() {
        return Err(Error::Invalid(format!("duplicate {label} id")));
    }
    Ok(())
}

fn encode_list(values: &[String]) -> Result<String> {
    serde_json::to_string(values).map_err(|_| Error::Invalid("invalid identifier list".into()))
}

fn decode_list(value: &str) -> Result<Vec<String>> {
    serde_json::from_str(value)
        .map_err(|_| Error::Storage("stored identifier list is invalid".into()))
}

fn parse_classification(value: Option<String>) -> Result<Option<Classification>> {
    match value.as_deref() {
        None => Ok(None),
        Some("standard") => Ok(Some(Classification::Standard)),
        Some("abliterated") => Ok(Some(Classification::Abliterated)),
        Some(_) => Err(Error::Storage(
            "stored routing classification is invalid".into(),
        )),
    }
}

fn parse_locality(value: Option<String>) -> Result<Option<Locality>> {
    match value.as_deref() {
        None => Ok(None),
        Some("local") => Ok(Some(Locality::Local)),
        Some("cloud") => Ok(Some(Locality::Cloud)),
        Some(_) => Err(Error::Storage("stored routing locality is invalid".into())),
    }
}

fn classification_str(value: Option<Classification>) -> Option<&'static str> {
    value.map(|item| match item {
        Classification::Standard => "standard",
        Classification::Abliterated => "abliterated",
    })
}

fn locality_str(value: Option<Locality>) -> Option<&'static str> {
    value.map(|item| match item {
        Locality::Local => "local",
        Locality::Cloud => "cloud",
    })
}

struct ProfileFields<'a> {
    name: &'a str,
    harness: &'a str,
    provider_id: Option<&'a str>,
    fallback_provider_id: Option<&'a str>,
    skill_ids: &'a [String],
    system_instructions: Option<&'a str>,
    max_delegation_depth: u32,
    timeout_ms: i64,
    allowed_skills: &'a [String],
    allowed_tools: &'a [String],
}

fn validate_profile_fields(fields: ProfileFields<'_>) -> Result<()> {
    let ProfileFields {
        name,
        harness,
        provider_id,
        fallback_provider_id,
        skill_ids,
        system_instructions,
        max_delegation_depth,
        timeout_ms,
        allowed_skills,
        allowed_tools,
    } = fields;
    if !valid_text(name, MAX_NAME, false) {
        return Err(Error::Invalid("invalid agent profile name".into()));
    }
    validate_harness(harness)?;
    if provider_id.is_some_and(|id| !valid_id(id)) {
        return Err(Error::Invalid("invalid agent provider id".into()));
    }
    if fallback_provider_id.is_some_and(|id| !valid_id(id)) {
        return Err(Error::Invalid("invalid fallback provider id".into()));
    }
    validate_id_list(Some(skill_ids), "skill")?;
    validate_id_list(Some(allowed_skills), "allowed skill")?;
    if allowed_tools.len() > MAX_TOOLS || allowed_tools.iter().any(|id| !valid_id(id)) {
        return Err(Error::Invalid("invalid allowed tool list".into()));
    }
    if let Some(text) = system_instructions
        && !valid_text(text, MAX_INSTRUCTIONS, true)
    {
        return Err(Error::Invalid("invalid agent system instructions".into()));
    }
    if !(1..=MAX_DEPTH).contains(&max_delegation_depth) {
        return Err(Error::Invalid(
            "max delegation depth must be from 1 to 8".into(),
        ));
    }
    if !(1_000..=120_000).contains(&timeout_ms) {
        return Err(Error::Invalid(
            "agent timeout must be from 1000 to 120000 ms".into(),
        ));
    }
    Ok(())
}

impl AgentProfileDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid agent profile id".into()));
        }
        validate_profile_fields(ProfileFields {
            name: &self.name,
            harness: &self.harness,
            provider_id: self.provider_id.as_deref(),
            fallback_provider_id: self.fallback_provider_id.as_deref(),
            skill_ids: &self.skill_ids,
            system_instructions: self.system_instructions.as_deref(),
            max_delegation_depth: self.max_delegation_depth,
            timeout_ms: self.timeout_ms,
            allowed_skills: &self.allowed_skills,
            allowed_tools: &self.allowed_tools,
        })
    }
}

impl AgentProfileUpdate {
    pub fn validate(&self) -> Result<()> {
        if self.expected_revision < 1 {
            return Err(Error::Invalid("expected_revision is required".into()));
        }
        validate_profile_fields(ProfileFields {
            name: &self.name,
            harness: &self.harness,
            provider_id: self.provider_id.as_deref(),
            fallback_provider_id: self.fallback_provider_id.as_deref(),
            skill_ids: &self.skill_ids,
            system_instructions: self.system_instructions.as_deref(),
            max_delegation_depth: self.max_delegation_depth,
            timeout_ms: self.timeout_ms,
            allowed_skills: &self.allowed_skills,
            allowed_tools: &self.allowed_tools,
        })
    }
}

const SELECT: &str = "SELECT id,name,harness,provider_id,fallback_provider_id,routing_classification,routing_locality,skill_ids,system_instructions,permission_mode,max_delegation_depth,timeout_ms,allowed_skills,allowed_tools,enabled,builtin,revision,created_ms,updated_ms FROM agent_profiles";

fn read_profile(row: &Row<'_>) -> rusqlite::Result<AgentProfile> {
    let permission: String = row.get(9)?;
    Ok(AgentProfile {
        id: row.get(0)?,
        name: row.get(1)?,
        harness: row.get(2)?,
        provider_id: row.get(3)?,
        fallback_provider_id: row.get(4)?,
        routing_classification: parse_classification(row.get(5)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        routing_locality: parse_locality(row.get(6)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
        skill_ids: decode_list(&row.get::<_, String>(7)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        system_instructions: row.get(8)?,
        permission_mode: PermissionMode::parse(&permission)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        max_delegation_depth: row.get::<_, i64>(10)? as u32,
        timeout_ms: row.get(11)?,
        allowed_skills: decode_list(&row.get::<_, String>(12)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        allowed_tools: decode_list(&row.get::<_, String>(13)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        enabled: row.get::<_, i64>(14)? == 1,
        builtin: row.get::<_, i64>(15)? == 1,
        revision: row.get(16)?,
        created_ms: row.get(17)?,
        updated_ms: row.get(18)?,
    })
}

pub(crate) fn seed(connection: &Connection) -> Result<()> {
    connection.execute_batch(SEED)?;
    Ok(())
}

fn provider_matches_harness(provider: &ModelProvider, harness: &str) -> bool {
    match harness {
        "local_llama" => provider.kind == ProviderKind::LlamaLocal,
        "openai_compatible" => provider.kind == ProviderKind::OpenaiCompatible,
        "hermes_acp" => provider.kind == ProviderKind::Acp,
        id => provider.id == id,
    }
}

fn provider_matches_route(
    provider: &ModelProvider,
    classification: Option<Classification>,
    locality: Option<Locality>,
) -> bool {
    classification.is_none_or(|wanted| provider.classification == wanted)
        && locality.is_none_or(|wanted| provider.locality == wanted)
}

fn pick_provider<'a>(
    providers: &'a [ModelProvider],
    explicit: Option<&str>,
    harness: &str,
    classification: Option<Classification>,
    locality: Option<Locality>,
) -> Option<&'a ModelProvider> {
    if let Some(id) = explicit {
        return providers
            .iter()
            .find(|provider| provider.id == id && provider.enabled);
    }
    providers.iter().find(|provider| {
        provider.enabled
            && provider_matches_harness(provider, harness)
            && provider_matches_route(provider, classification, locality)
    })
}

pub fn redact_text(value: &str) -> String {
    if contains_secret_material(value) {
        "[redacted]".into()
    } else {
        value.chars().take(MAX_SUMMARY).collect()
    }
}

fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => {
            let mut cleaned = serde_json::Map::new();
            for (key, item) in map {
                if key.to_ascii_lowercase().contains("api_key")
                    || key.to_ascii_lowercase().contains("secret")
                    || key.eq_ignore_ascii_case("authorization")
                {
                    cleaned.insert(key.clone(), Value::String("[redacted]".into()));
                } else {
                    cleaned.insert(key.clone(), redact_value(item));
                }
            }
            Value::Object(cleaned)
        }
        other => other.clone(),
    }
}

fn ancestor_agent_ids(workflow: &Workflow, node_id: &str) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = node_id.to_owned();
    let mut seen = BTreeSet::new();
    while seen.insert(current.clone()) {
        let Some(edge) = workflow.edges.iter().find(|edge| edge.to == current) else {
            break;
        };
        current = edge.from.clone();
        if let Some(node) = workflow.node(&current)
            && node.kind == NodeKind::Agent
        {
            chain.push(agent_identity(node));
        }
    }
    chain
}

fn agent_identity(node: &Node) -> String {
    node.agent
        .as_ref()
        .and_then(|binding| binding.profile_id.clone())
        .or_else(|| node.agent_id.clone())
        .unwrap_or_else(|| node.id.clone())
}

pub fn guard_delegation(workflow: &Workflow, node: &Node, max_depth: u32) -> Result<u32> {
    let ancestors = ancestor_agent_ids(workflow, &node.id);
    let depth = u32::try_from(ancestors.len() + 1).unwrap_or(u32::MAX);
    if depth > max_depth {
        return Err(Error::Invalid(format!(
            "agent delegation depth {depth} exceeds max {max_depth}"
        )));
    }
    let identity = agent_identity(node);
    if ancestors.iter().any(|id| id == &identity) {
        return Err(Error::Invalid(
            "agent delegation cycle detected in this workflow path".into(),
        ));
    }
    Ok(depth)
}

impl SqliteStore {
    pub fn list_agent_profiles(&self) -> Result<Vec<AgentProfile>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY builtin DESC, id"))?;
        let rows = statement.query_map([], read_profile)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn agent_profile(&self, id: &str) -> Result<AgentProfile> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid agent profile id".into()));
        }
        self.connection
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_profile)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_agent_profile(
        &mut self,
        draft: AgentProfileDraft,
        actor: &str,
        now: i64,
    ) -> Result<AgentProfile> {
        draft.validate()?;
        if !valid_id(actor) {
            return Err(Error::Invalid("invalid actor".into()));
        }
        self.validate_profile_providers(
            draft.provider_id.as_deref(),
            draft.fallback_provider_id.as_deref(),
        )?;
        let tx = self.write()?;
        let count: i64 =
            tx.query_row("SELECT COUNT(*) FROM agent_profiles", [], |row| row.get(0))?;
        if count >= MAX_PROFILES {
            return Err(Error::Capacity);
        }
        tx.execute(
            "INSERT INTO agent_profiles(
                id,name,harness,provider_id,fallback_provider_id,routing_classification,routing_locality,
                skill_ids,system_instructions,permission_mode,max_delegation_depth,timeout_ms,
                allowed_skills,allowed_tools,enabled,builtin,revision,created_ms,updated_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,0,1,?16,?16)",
            params![
                draft.id,
                draft.name,
                draft.harness,
                draft.provider_id,
                draft.fallback_provider_id,
                classification_str(draft.routing_classification),
                locality_str(draft.routing_locality),
                encode_list(&draft.skill_ids)?,
                draft.system_instructions,
                draft.permission_mode.as_str(),
                i64::from(draft.max_delegation_depth),
                draft.timeout_ms,
                encode_list(&draft.allowed_skills)?,
                encode_list(&draft.allowed_tools)?,
                i64::from(draft.enabled),
                now
            ],
        )
        .map_err(|error| match error {
            rusqlite::Error::SqliteFailure(code, _)
                if code.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Error::Conflict("agent profile already exists".into())
            }
            other => other.into(),
        })?;
        tx.execute(
            "INSERT INTO agent_profile_events(profile_id,kind,actor,time_ms) VALUES(?1,'created',?2,?3)",
            params![draft.id, actor, now],
        )?;
        tx.commit()?;
        self.agent_profile(&draft.id)
    }

    pub fn update_agent_profile(
        &mut self,
        id: &str,
        update: AgentProfileUpdate,
        actor: &str,
        now: i64,
    ) -> Result<AgentProfile> {
        update.validate()?;
        if !valid_id(id) || !valid_id(actor) {
            return Err(Error::Invalid("invalid agent profile update".into()));
        }
        self.validate_profile_providers(
            update.provider_id.as_deref(),
            update.fallback_provider_id.as_deref(),
        )?;
        let tx = self.write()?;
        let current: i64 = tx
            .query_row(
                "SELECT revision FROM agent_profiles WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if current != update.expected_revision {
            return Err(Error::Conflict("agent profile revision has changed".into()));
        }
        tx.execute(
            "UPDATE agent_profiles SET
                name=?2,harness=?3,provider_id=?4,fallback_provider_id=?5,routing_classification=?6,
                routing_locality=?7,skill_ids=?8,system_instructions=?9,permission_mode=?10,
                max_delegation_depth=?11,timeout_ms=?12,allowed_skills=?13,allowed_tools=?14,
                enabled=?15,revision=revision+1,updated_ms=?16
             WHERE id=?1",
            params![
                id,
                update.name,
                update.harness,
                update.provider_id,
                update.fallback_provider_id,
                classification_str(update.routing_classification),
                locality_str(update.routing_locality),
                encode_list(&update.skill_ids)?,
                update.system_instructions,
                update.permission_mode.as_str(),
                i64::from(update.max_delegation_depth),
                update.timeout_ms,
                encode_list(&update.allowed_skills)?,
                encode_list(&update.allowed_tools)?,
                i64::from(update.enabled),
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO agent_profile_events(profile_id,kind,actor,time_ms) VALUES(?1,'updated',?2,?3)",
            params![id, actor, now],
        )?;
        tx.commit()?;
        self.agent_profile(id)
    }

    pub fn delete_agent_profile(&mut self, id: &str, actor: &str, now: i64) -> Result<()> {
        if !valid_id(id) || !valid_id(actor) {
            return Err(Error::Invalid("invalid agent profile id".into()));
        }
        let profile = self.agent_profile(id)?;
        if profile.builtin {
            return Err(Error::Invalid(
                "builtin agent profiles cannot be removed".into(),
            ));
        }
        let tx = self.write()?;
        tx.execute("DELETE FROM agent_profiles WHERE id=?1", [id])?;
        tx.execute(
            "INSERT INTO agent_profile_events(profile_id,kind,actor,time_ms) VALUES(?1,'removed',?2,?3)",
            params![id, actor, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn validate_profile_providers(
        &self,
        provider_id: Option<&str>,
        fallback_provider_id: Option<&str>,
    ) -> Result<()> {
        if let Some(id) = provider_id {
            self.model_provider(id)?;
        }
        if let Some(id) = fallback_provider_id {
            self.model_provider(id)?;
        }
        Ok(())
    }

    /// Resolve the profile's defaults using the same routing path as a
    /// workflow agent. This synthetic graph is never published or executed.
    pub fn resolve_profile_defaults(&self, id: &str) -> Result<AgentProfileResolution> {
        let profile = self.agent_profile(id)?;
        let graph: Workflow = serde_json::from_value(json!({
            "schema_version": crate::model::MAX_SCHEMA,
            "id": "profile-route-preview",
            "name": "Profile route preview",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "agent", "kind": "agent", "agent": {"profile_id": id, "prompt": "Route preview"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "agent", "to_port": "main"}]
        }))
        .map_err(|_| Error::Storage("invalid profile route preview".into()))?;
        let node = graph.node("agent").ok_or(Error::NotFound)?;
        let mut resolution = ProfileRouteResolution {
            state: "unresolved",
            check_scope: "profile_defaults_configuration_only",
            remote_verified: false,
            route: None,
            primary: None,
            fallback: None,
            reason: None,
        };
        match self.resolve_agent_route(&graph, node) {
            Ok(mut route) => {
                route.dry_run = true;
                let primary = self.model_provider(&route.provider_id)?;
                resolution.primary = Some(profile_provider_configuration(&primary));
                if let Some(id) = route.fallback_provider_id.as_deref() {
                    let fallback = self.model_provider(id)?;
                    resolution.fallback = Some(profile_provider_configuration(&fallback));
                }
                resolution.state = "resolved";
                resolution.route = Some(route);
            }
            Err(Error::Invalid(reason)) | Err(Error::Conflict(reason)) => {
                resolution.reason = Some(redact_text(&reason));
            }
            Err(error) => return Err(error),
        }
        Ok(AgentProfileResolution {
            profile,
            resolution,
        })
    }

    pub fn resolve_agent_route(&self, workflow: &Workflow, node: &Node) -> Result<ResolvedRoute> {
        if node.kind != NodeKind::Agent {
            return Err(Error::Invalid("expected an agent node".into()));
        }
        let binding = node
            .agent
            .as_ref()
            .ok_or_else(|| Error::Invalid("agent nodes require an agent binding".into()))?;
        binding.validate()?;
        let profile = match binding.profile_id.as_deref().or(node.agent_id.as_deref()) {
            Some(id) => Some(self.agent_profile(id)?),
            None => None,
        };
        if profile.as_ref().is_some_and(|item| !item.enabled) {
            return Err(Error::Invalid("agent profile is disabled".into()));
        }
        let harness = binding
            .harness
            .clone()
            .or_else(|| profile.as_ref().map(|item| item.harness.clone()))
            .unwrap_or_else(|| "local_llama".into());
        validate_harness(&harness)?;
        let classification = binding.routing_classification.or_else(|| {
            profile
                .as_ref()
                .and_then(|item| item.routing_classification)
        });
        let locality = binding
            .routing_locality
            .or_else(|| profile.as_ref().and_then(|item| item.routing_locality));
        let explicit = binding
            .provider_id
            .clone()
            .or_else(|| profile.as_ref().and_then(|item| item.provider_id.clone()));
        let fallback_id = binding.fallback_provider_id.clone().or_else(|| {
            profile
                .as_ref()
                .and_then(|item| item.fallback_provider_id.clone())
        });
        let providers = self.list_model_providers()?;
        let primary = pick_provider(
            &providers,
            explicit.as_deref(),
            &harness,
            classification,
            locality,
        )
        .or_else(|| {
            fallback_id.as_deref().and_then(|id| {
                providers
                    .iter()
                    .find(|provider| provider.id == id && provider.enabled)
            })
        })
        .ok_or_else(|| {
            Error::Invalid("no enabled provider matches the agent routing preference".into())
        })?;
        let fallback = fallback_id.as_deref().and_then(|id| {
            providers
                .iter()
                .find(|provider| provider.id == id && provider.enabled)
        });
        let mut skill_ids = binding
            .skill_ids
            .clone()
            .or_else(|| profile.as_ref().map(|item| item.skill_ids.clone()))
            .unwrap_or_default();
        let allowed = binding
            .allowed_skills
            .clone()
            .or_else(|| profile.as_ref().map(|item| item.allowed_skills.clone()))
            .unwrap_or_default();
        if !allowed.is_empty() {
            skill_ids.retain(|skill| allowed.iter().any(|item| item == skill));
            if binding
                .skill_ids
                .as_ref()
                .or(profile.as_ref().map(|item| &item.skill_ids))
                .is_some_and(|skills| skills.iter().any(|skill| !allowed.contains(skill)))
            {
                return Err(Error::Invalid(
                    "agent skill is not in the allowed skill list".into(),
                ));
            }
        }
        for skill in &skill_ids {
            if self.published_skill_markdown(skill)?.is_none() {
                return Err(Error::Invalid(format!(
                    "published skill {skill} is required"
                )));
            }
        }
        let max_depth = binding
            .max_depth
            .or_else(|| profile.as_ref().map(|item| item.max_delegation_depth))
            .unwrap_or(DEFAULT_DEPTH);
        guard_delegation(workflow, node, max_depth)?;
        let mode = if node.permission_mode.is_some() || workflow.permission_mode.is_some() {
            effective_mode(workflow, node)
        } else {
            profile
                .as_ref()
                .map(|item| item.permission_mode)
                .unwrap_or_else(|| effective_mode(workflow, node))
        };
        let class = action_class(node.kind);
        Ok(ResolvedRoute {
            agent_id: profile
                .as_ref()
                .map(|item| item.id.clone())
                .or_else(|| binding.profile_id.clone().or_else(|| node.agent_id.clone())),
            agent_name: profile
                .as_ref()
                .map(|item| item.name.clone())
                .unwrap_or_else(|| node.id.clone()),
            harness,
            provider_id: primary.id.clone(),
            model_id: primary.model_id.clone(),
            classification: primary.classification,
            locality: primary.locality,
            fallback_provider_id: fallback.map(|item| item.id.clone()),
            fallback_model_id: fallback
                .filter(|item| item.id != primary.id)
                .map(|item| item.model_id.clone()),
            skill_ids,
            permission_mode: mode,
            max_depth,
            timeout_ms: binding
                .timeout_ms
                .or_else(|| profile.as_ref().map(|item| item.timeout_ms))
                .unwrap_or(DEFAULT_TIMEOUT_MS),
            requires_approval: requires_approval(mode, class)
                || (is_plan(mode) && class != crate::permission::ActionClass::Safe),
            dry_run: is_plan(mode) || is_plan(effective_mode(workflow, node)),
        })
    }

    pub(crate) fn validate_workflow_agents(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Agent || node.agent.is_some())
            {
                return Err(Error::Invalid(
                    "agent nodes require workflow schema_version 8".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Agent {
                continue;
            }
            self.resolve_agent_route(workflow, node)?;
        }
        Ok(())
    }

    pub fn prepare_agent_dispatch(
        &self,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
    ) -> Result<AgentDispatch> {
        self.prepare_agent_dispatch_with(
            workflow,
            node,
            input,
            &|text| self.interpolate_workflow_text(&workflow.id, text, input),
            None,
        )
    }

    pub fn prepare_agent_dispatch_for_run(
        &self,
        run_id: i64,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
    ) -> Result<AgentDispatch> {
        self.prepare_agent_dispatch_with(
            workflow,
            node,
            input,
            &|text| self.interpolate_run_text(run_id, text, input),
            None,
        )
    }

    pub(crate) fn prepare_agent_dispatch_with(
        &self,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
        render: &impl Fn(&str) -> Result<String>,
        prepared_prompt: Option<&str>,
    ) -> Result<AgentDispatch> {
        let route = self.resolve_agent_route(workflow, node)?;
        if is_plan(route.permission_mode) || is_plan(effective_mode(workflow, node)) {
            return Err(Error::Forbidden);
        }
        let provider = self.model_provider(&route.provider_id)?;
        if provider.secret_required && !provider.secret_configured {
            if let Some(fallback_id) = &route.fallback_provider_id {
                let fallback = self.model_provider(fallback_id)?;
                if fallback.secret_required && !fallback.secret_configured {
                    return Err(Error::Invalid(
                        "referenced provider secret is not configured".into(),
                    ));
                }
            } else {
                return Err(Error::Invalid(
                    "referenced provider secret is not configured".into(),
                ));
            }
        }
        let fallback = match &route.fallback_provider_id {
            Some(id) => Some(self.model_provider(id)?),
            None => None,
        };
        let prompt = assemble_agent_prompt(self, node, input, &route, render, prepared_prompt)?;
        let (extra, images) = crate::workflow_media::multimodal_context(self, input);
        let prompt = crate::workflow_media::append_multimodal_text(prompt, &extra);
        Ok(AgentDispatch {
            timeout_ms: route.timeout_ms,
            route,
            provider,
            fallback,
            prompt,
            images,
            system_prompt: None,
        })
    }

    pub fn apply_agent_reply(
        &self,
        node: &Node,
        mut input: Payload,
        route: &ResolvedRoute,
        reply: &str,
        used_fallback: bool,
    ) -> Result<Payload> {
        let field = node
            .agent
            .as_ref()
            .map(AgentBinding::output_key)
            .unwrap_or("reply");
        input.insert(
            field.to_owned(),
            Value::String(crate::workflow_resilience::redact_reply(reply, MAX_REPLY)),
        );
        input.insert(
            "agent_id".into(),
            Value::String(route.agent_id.clone().unwrap_or_else(|| node.id.clone())),
        );
        input.insert("agent_name".into(), Value::String(route.agent_name.clone()));
        input.insert("harness".into(), Value::String(route.harness.clone()));
        input.insert(
            "model_provider".into(),
            Value::String(if used_fallback {
                route
                    .fallback_provider_id
                    .clone()
                    .unwrap_or_else(|| route.provider_id.clone())
            } else {
                route.provider_id.clone()
            }),
        );
        input.insert("used_fallback".into(), Value::Bool(used_fallback));
        crate::model::validate_payload(&input)?;
        Ok(input)
    }

    pub fn local_agent_reply(route: &ResolvedRoute, input: &Payload) -> String {
        let preview = input
            .get("prompt")
            .or_else(|| input.get("text"))
            .or_else(|| input.get("reply"))
            .and_then(Value::as_str)
            .unwrap_or("workflow input");
        redact_text(&format!(
            "{} ({}) routed to {} / {} [{} {}]: {}",
            route.agent_name,
            route.harness,
            route.provider_id,
            route.model_id,
            classification_str(Some(route.classification)).unwrap_or("standard"),
            locality_str(Some(route.locality)).unwrap_or("local"),
            preview
        ))
    }

    pub fn record_delegation_trace(&mut self, update: TraceWrite<'_>) -> Result<DelegationTrace> {
        let tx = self.write()?;
        write_trace(&tx, &update)?;
        tx.commit()?;
        self.delegation_trace(update.run_id, update.node_id)
    }

    pub fn delegation_traces(&self, run_id: i64) -> Result<Vec<DelegationTrace>> {
        let mut statement = self.connection.prepare(
            "SELECT id,run_id,node_id,agent_id,agent_name,harness,provider_id,fallback_provider_id,
                    model_id,classification,locality,permission_mode,status,depth,duration_ms,summary,
                    output,created_ms,finished_ms
             FROM agent_delegation_traces WHERE run_id=?1 ORDER BY id",
        )?;
        let rows = statement.query_map([run_id], read_trace)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delegation_trace(&self, run_id: i64, node_id: &str) -> Result<DelegationTrace> {
        self.connection
            .query_row(
                "SELECT id,run_id,node_id,agent_id,agent_name,harness,provider_id,fallback_provider_id,
                        model_id,classification,locality,permission_mode,status,depth,duration_ms,summary,
                        output,created_ms,finished_ms
                 FROM agent_delegation_traces WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id],
                read_trace,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn refresh_delegation_traces(&self, run_id: i64, now: i64) -> Result<()> {
        let (workflow_id, revision_number): (String, i64) = self.connection.query_row(
            "SELECT workflow_id, revision FROM runs WHERE id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let workflow =
            crate::ports::WorkflowStore::revision(self, &workflow_id, Some(revision_number))?
                .workflow;
        let tx = self.connection.unchecked_transaction()?;
        record_run_traces(self, &tx, &workflow, run_id, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn plan_agent_node(
        &self,
        workflow_id: &str,
        node_id: &str,
        revision: Option<i64>,
    ) -> Result<ResolvedRoute> {
        let revision = crate::ports::WorkflowStore::revision(self, workflow_id, revision)?;
        let node = revision.workflow.node(node_id).ok_or(Error::NotFound)?;
        let mut route = self.resolve_agent_route(&revision.workflow, node)?;
        route.dry_run = true;
        Ok(route)
    }
}

fn assemble_agent_prompt(
    store: &SqliteStore,
    node: &Node,
    input: &Payload,
    route: &ResolvedRoute,
    render: &impl Fn(&str) -> Result<String>,
    prepared_prompt: Option<&str>,
) -> Result<String> {
    let binding = node
        .agent
        .as_ref()
        .ok_or_else(|| Error::Invalid("agent nodes require an agent binding".into()))?;
    // Mark configured text as templates; data and an already prepared
    // comparison prompt must remain literal.
    let mut parts: Vec<(String, bool)> = Vec::new();
    if let Some(profile_id) = &route.agent_id
        && let Ok(profile) = store.agent_profile(profile_id)
        && let Some(instructions) = profile.system_instructions
    {
        parts.push((instructions, true));
    }
    if let Some(instructions) = &binding.system_instructions {
        parts.push((instructions.clone(), true));
    }
    for skill in &route.skill_ids {
        if let Some(markdown) = store.published_skill_markdown(skill)? {
            parts.push((format!("Skill instructions:\n{markdown}"), true));
        }
    }
    if let Some(prompt) = prepared_prompt {
        parts.push((prompt.to_owned(), false));
    } else if let Some(prompt) = &binding.prompt {
        parts.push((prompt.clone(), true));
    }
    if let Some(path) = &binding.prompt_path {
        let value = crate::model::payload_at_path(input, path)
            .ok_or_else(|| Error::Invalid("prompt path is missing from the step input".into()))?;
        parts.push((
            match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
            false,
        ));
    } else if let Some(text) = input.get("prompt").and_then(Value::as_str) {
        parts.push((text.to_owned(), false));
    }
    if parts.is_empty() {
        parts.push(("Respond using the workflow input.".into(), false));
        parts.push((Value::Object(input.clone()).to_string(), false));
    }
    let original = parts
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    if original.trim().is_empty() || original.len() > 8_192 {
        return Err(Error::Invalid(
            "assembled agent prompt is empty or too large".into(),
        ));
    }
    if contains_secret_material(&original) {
        return Err(Error::Invalid(
            "assembled agent prompt cannot include secret material".into(),
        ));
    }
    let rendered = parts
        .into_iter()
        .map(
            |(text, is_template)| {
                if is_template { render(&text) } else { Ok(text) }
            },
        )
        .collect::<Result<Vec<_>>>()?;
    let prompt = rendered.join("\n\n");
    if prompt.len() > crate::workspace_vars::MAX_TEMPLATE || contains_secret_material(&prompt) {
        return Err(Error::Invalid(
            "rendered agent prompt exceeds the bound or contains secret material".into(),
        ));
    }
    Ok(prompt)
}

#[derive(Clone, Copy)]
pub struct TraceWrite<'a> {
    pub run_id: i64,
    pub node_id: &'a str,
    pub route: &'a ResolvedRoute,
    pub status: &'a str,
    pub depth: u32,
    pub duration_ms: Option<i64>,
    pub summary: Option<&'a str>,
    pub output: Option<&'a Payload>,
    pub now: i64,
}

pub(crate) fn write_trace(tx: &Transaction<'_>, update: &TraceWrite<'_>) -> Result<()> {
    let TraceWrite {
        run_id,
        node_id,
        route,
        status,
        depth,
        duration_ms,
        summary,
        output,
        now,
    } = *update;
    let summary = summary.map(redact_text);
    let encoded_output = match output {
        Some(payload) => {
            let value = redact_value(&Value::Object(payload.clone()));
            Some(
                serde_json::to_string(&value)
                    .map_err(|_| Error::Invalid("invalid trace output".into()))?,
            )
        }
        None => None,
    };
    if summary.as_deref().is_some_and(contains_secret_material)
        || encoded_output
            .as_deref()
            .is_some_and(contains_secret_material)
    {
        return Err(Error::Invalid(
            "delegation traces cannot include secret material".into(),
        ));
    }
    let finished = matches!(status, "planned" | "succeeded" | "failed" | "blocked").then_some(now);
    tx.execute(
        "INSERT INTO agent_delegation_traces(
            run_id,node_id,agent_id,agent_name,harness,provider_id,fallback_provider_id,model_id,
            classification,locality,permission_mode,status,depth,duration_ms,summary,output,created_ms,finished_ms
         ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
         ON CONFLICT(run_id,node_id) DO UPDATE SET
            agent_id=excluded.agent_id, agent_name=excluded.agent_name, harness=excluded.harness,
            provider_id=excluded.provider_id, fallback_provider_id=excluded.fallback_provider_id,
            model_id=excluded.model_id, classification=excluded.classification, locality=excluded.locality,
            permission_mode=excluded.permission_mode, status=excluded.status, depth=excluded.depth,
            duration_ms=COALESCE(excluded.duration_ms, agent_delegation_traces.duration_ms),
            summary=COALESCE(excluded.summary, agent_delegation_traces.summary),
            output=COALESCE(excluded.output, agent_delegation_traces.output),
            finished_ms=CASE WHEN excluded.finished_ms IS NULL THEN NULL
                ELSE COALESCE(agent_delegation_traces.finished_ms, excluded.finished_ms) END",
        params![
            run_id,
            node_id,
            route.agent_id,
            route.agent_name,
            route.harness,
            route.provider_id,
            route.fallback_provider_id,
            route.model_id,
            classification_str(Some(route.classification)),
            locality_str(Some(route.locality)),
            route.permission_mode.as_str(),
            status,
            i64::from(depth),
            duration_ms,
            summary,
            encoded_output,
            now,
            finished
        ],
    )?;
    Ok(())
}

fn read_trace(row: &Row<'_>) -> rusqlite::Result<DelegationTrace> {
    let permission: String = row.get(11)?;
    let output: Option<String> = row.get(16)?;
    Ok(DelegationTrace {
        id: row.get(0)?,
        run_id: row.get(1)?,
        node_id: row.get(2)?,
        agent_id: row.get(3)?,
        agent_name: row.get(4)?,
        harness: row.get(5)?,
        provider_id: row.get(6)?,
        fallback_provider_id: row.get(7)?,
        model_id: row.get(8)?,
        classification: parse_classification(row.get(9)?)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        locality: parse_locality(row.get(10)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
        permission_mode: PermissionMode::parse(&permission)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        status: row.get(12)?,
        depth: row.get::<_, i64>(13)? as u32,
        duration_ms: row.get(14)?,
        summary: row.get(15)?,
        output: output.and_then(|value| serde_json::from_str(&value).ok()),
        created_ms: row.get(17)?,
        finished_ms: row.get(18)?,
    })
}

pub(crate) fn record_run_traces(
    store: &SqliteStore,
    tx: &Transaction<'_>,
    workflow: &Workflow,
    run_id: i64,
    now: i64,
) -> Result<()> {
    let restored = crate::workflow_checkpoint_resume::restored(tx, run_id)?;
    for node in workflow
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Agent && !restored.contains(&node.id))
    {
        let Ok(route) = store.resolve_agent_route(workflow, node) else {
            continue;
        };
        let depth = guard_delegation(workflow, node, route.max_depth).unwrap_or(1);
        let state: Option<String> = tx
            .query_row(
                "SELECT state FROM steps WHERE run_id=?1 AND node_id=?2",
                params![run_id, node.id],
                |row| row.get(0),
            )
            .optional()?;
        let status = match state.as_deref() {
            Some("awaiting_approval") => "awaiting_approval",
            Some("succeeded") if is_plan(route.permission_mode) || route.dry_run => "planned",
            Some("succeeded") => "succeeded",
            Some("failed") | Some("dead_letter") => "failed",
            Some("ready") | Some("leased") | Some("running") => "running",
            _ => continue,
        };
        write_trace(
            tx,
            &TraceWrite {
                run_id,
                node_id: &node.id,
                route: &route,
                status,
                depth,
                duration_ms: None,
                summary: None,
                output: None,
                now,
            },
        )?;
    }
    Ok(())
}

pub fn planned_agent_fields(route: &ResolvedRoute) -> BTreeMap<String, Value> {
    let mut fields = BTreeMap::new();
    if let Some(id) = &route.agent_id {
        fields.insert("agent_id".into(), json!(id));
    }
    fields.insert("agent_name".into(), json!(route.agent_name));
    fields.insert("harness".into(), json!(route.harness));
    fields.insert("model_provider".into(), json!(route.provider_id));
    fields.insert("model_id".into(), json!(route.model_id));
    fields.insert(
        "classification".into(),
        json!(classification_str(Some(route.classification))),
    );
    fields.insert("locality".into(), json!(locality_str(Some(route.locality))));
    if let Some(fallback) = &route.fallback_provider_id {
        fields.insert("fallback_provider".into(), json!(fallback));
    }
    fields.insert("skill_ids".into(), json!(route.skill_ids));
    fields.insert(
        "permission_mode".into(),
        json!(route.permission_mode.as_str()),
    );
    fields.insert("requires_approval".into(), json!(route.requires_approval));
    fields
}

pub fn dispatch_request(
    dispatch: &AgentDispatch,
    fallback: bool,
) -> crate::workflow_model::DispatchRequest {
    let provider = if fallback {
        dispatch
            .fallback
            .clone()
            .unwrap_or_else(|| dispatch.provider.clone())
    } else {
        dispatch.provider.clone()
    };
    crate::workflow_model::DispatchRequest {
        system_prompt: dispatch.system_prompt.clone(),
        model_id: provider.model_id.clone(),
        provider,
        prompt: dispatch.prompt.clone(),
        skill_markdown: None,
        images: dispatch.images.clone(),
    }
}

pub fn can_dispatch(provider: &ModelProvider) -> bool {
    match provider.kind {
        // The same rule the dispatcher follows: the provider's own address
        // first, then the local runtime's port. Looking at the port alone, an
        // agent on a discovered llama.cpp or Ollama server (which has an
        // address and no port variable) was given a stand-in reply.
        ProviderKind::LlamaLocal => {
            provider.base_url.is_some()
                || std::env::var("REDDINGTON_LLAMA_PORT")
                    .ok()
                    .and_then(|value| value.parse::<u16>().ok())
                    .is_some_and(|port| port > 0)
        }
        ProviderKind::OpenaiCompatible => provider.base_url.is_some(),
        ProviderKind::Acp => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Publication;
    use crate::model_providers::{ProviderDraft, ProviderKind};
    use crate::ports::WorkflowStore;
    use serde_json::json;

    fn store() -> (std::path::PathBuf, SqliteStore) {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("reddington-agents-{nonce}"));
        std::fs::create_dir(&dir).unwrap();
        let store = SqliteStore::open(dir.join("ledger.sqlite")).unwrap();
        (dir, store)
    }

    fn draft(id: &str) -> AgentProfileDraft {
        AgentProfileDraft {
            id: id.into(),
            name: "Cloud reviewer".into(),
            harness: "openai_compatible".into(),
            provider_id: Some("ollama".into()),
            fallback_provider_id: Some("llama-local".into()),
            routing_classification: Some(Classification::Abliterated),
            routing_locality: Some(Locality::Local),
            skill_ids: vec![],
            system_instructions: Some("Review carefully.".into()),
            permission_mode: PermissionMode::Auto,
            max_delegation_depth: 3,
            timeout_ms: 15_000,
            allowed_skills: vec![],
            allowed_tools: vec![],
            enabled: true,
        }
    }

    fn workflow(id: &str, profile: &str, mode: Option<&str>) -> Workflow {
        let mut value = json!({
            "schema_version": 8,
            "id": id,
            "name": "Agents",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "writer", "kind": "agent", "agent_id": profile, "agent": {
                    "profile_id": profile,
                    "prompt": "Write from the input.",
                    "output_field": "reply"
                }}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "writer", "to_port": "main"}]
        });
        if let Some(mode) = mode {
            value["permission_mode"] = json!(mode);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn profile_defaults_resolve_the_same_route_as_an_unoverridden_agent() {
        let (dir, mut store) = store();
        store
            .create_model_provider(
                ProviderDraft {
                    id: "ollama".into(),
                    name: "Local model".into(),
                    kind: ProviderKind::OpenaiCompatible,
                    classification: Classification::Abliterated,
                    locality: Locality::Local,
                    model_id: "stand-in".into(),
                    base_url: Some("http://127.0.0.1:11434/v1".into()),
                    context_window: None,
                    api_key_env: None,
                    enabled: true,
                    harness: None,
                    input_cost_per_1m: 0.0,
                    output_cost_per_1m: 0.0,
                },
                "local-operator",
                1,
            )
            .unwrap();
        store
            .create_agent_profile(draft("p99"), "local-operator", 2)
            .unwrap();
        let graph = workflow("p99-flow", "p99", None);
        let mut expected = store
            .resolve_agent_route(&graph, graph.node("writer").unwrap())
            .unwrap();
        expected.dry_run = true;
        let result = store.resolve_profile_defaults("p99").unwrap();
        assert_eq!(result.profile.id, "p99");
        assert_eq!(result.resolution.route, Some(expected));
        assert!(result.resolution.primary.unwrap().configured);
        assert!(!result.resolution.remote_verified);
        let mut disabled = draft("p99-disabled");
        disabled.enabled = false;
        store
            .create_agent_profile(disabled, "local-operator", 3)
            .unwrap();
        let result = store.resolve_profile_defaults("p99-disabled").unwrap();
        assert_eq!(result.resolution.state, "unresolved");
        assert!(result.resolution.route.is_none());
        assert!(result.resolution.reason.unwrap().contains("disabled"));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn persists_heterogeneous_profiles_without_secrets() {
        let (dir, mut store) = store();
        store
            .create_model_provider(
                ProviderDraft {
                    id: "ollama".into(),
                    name: "Local Ollama".into(),
                    kind: ProviderKind::OpenaiCompatible,
                    classification: Classification::Abliterated,
                    locality: Locality::Local,
                    model_id: "llama3.2".into(),
                    base_url: Some("http://127.0.0.1:11434/v1".into()),
                    context_window: Some(8192),
                    api_key_env: Some("OLLAMA_API_KEY".into()),
                    enabled: true,
                    harness: None,
                    input_cost_per_1m: 0.0,
                    output_cost_per_1m: 0.0,
                },
                "local-operator",
                1,
            )
            .unwrap();
        let created = store
            .create_agent_profile(draft("cloud-reviewer"), "local-operator", 2)
            .unwrap();
        assert_eq!(created.fallback_provider_id.as_deref(), Some("llama-local"));
        assert_eq!(
            created.routing_classification,
            Some(Classification::Abliterated)
        );
        let encoded = serde_json::to_string(&created).unwrap();
        assert!(!encoded.contains("api_key"));
        assert!(!encoded.contains("OLLAMA_API_KEY"));
        assert!(!contains_secret_material(&encoded));
        let listed = store.list_agent_profiles().unwrap();
        assert!(listed.iter().any(|profile| profile.id == "local-writer"));
        assert!(listed.iter().any(|profile| profile.id == "cloud-reviewer"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn routes_to_fallback_when_primary_is_missing_preference() {
        let (dir, mut store) = store();
        store
            .create_model_provider(
                ProviderDraft {
                    id: "ollama".into(),
                    name: "Local Ollama".into(),
                    kind: ProviderKind::OpenaiCompatible,
                    classification: Classification::Standard,
                    locality: Locality::Local,
                    model_id: "llama3.2".into(),
                    base_url: Some("http://127.0.0.1:11434/v1".into()),
                    context_window: None,
                    api_key_env: None,
                    enabled: true,
                    harness: None,
                    input_cost_per_1m: 0.0,
                    output_cost_per_1m: 0.0,
                },
                "local-operator",
                1,
            )
            .unwrap();
        store
            .create_agent_profile(draft("cloud-reviewer"), "local-operator", 2)
            .unwrap();
        let routed = workflow("route", "cloud-reviewer", None);
        routed.validate_manual().unwrap();
        let route = store
            .resolve_agent_route(&routed, routed.node("writer").unwrap())
            .unwrap();
        assert_eq!(route.provider_id, "ollama");
        assert_eq!(route.fallback_provider_id.as_deref(), Some("llama-local"));
        assert_eq!(route.classification, Classification::Standard);

        let mut preference = draft("pref-reviewer");
        preference.provider_id = None;
        preference.routing_classification = Some(Classification::Abliterated);
        store
            .create_agent_profile(preference, "local-operator", 3)
            .unwrap();
        let preferred = workflow("prefer", "pref-reviewer", None);
        let preferred_route = store
            .resolve_agent_route(&preferred, preferred.node("writer").unwrap())
            .unwrap();
        assert_eq!(preferred_route.provider_id, "llama-local");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_cycles_and_excess_depth() {
        let (dir, mut store) = store();
        let mut cyclic = workflow("depth", "local-writer", None);
        cyclic.nodes.push(
            serde_json::from_value(json!({
                "id": "again",
                "kind": "agent",
                "agent": {"profile_id": "local-writer", "prompt": "Again", "max_depth": 1}
            }))
            .unwrap(),
        );
        cyclic.edges.push(
            serde_json::from_value(json!({
                "from": "writer", "from_port": "main", "to": "again", "to_port": "main"
            }))
            .unwrap(),
        );
        cyclic.validate_manual().unwrap();
        let cycle = store.resolve_agent_route(&cyclic, cyclic.node("again").unwrap());
        assert!(matches!(cycle, Err(Error::Invalid(_))));
        store
            .update_agent_profile(
                "local-writer",
                AgentProfileUpdate {
                    expected_revision: 1,
                    name: "Local writer".into(),
                    harness: "local_llama".into(),
                    provider_id: Some("llama-local".into()),
                    fallback_provider_id: None,
                    routing_classification: Some(Classification::Standard),
                    routing_locality: Some(Locality::Local),
                    skill_ids: vec![],
                    system_instructions: Some("Write.".into()),
                    permission_mode: PermissionMode::Auto,
                    max_delegation_depth: 1,
                    timeout_ms: 40_000,
                    allowed_skills: vec![],
                    allowed_tools: vec![],
                    enabled: true,
                },
                "local-operator",
                3,
            )
            .unwrap();
        let mut depth = self::workflow("depth-limit", "local-writer", None);
        depth.nodes[1].agent.as_mut().unwrap().profile_id = Some("local-reviewer".into());
        depth.nodes[1].agent_id = Some("local-reviewer".into());
        depth.nodes.push(
            serde_json::from_value(json!({
                "id": "review",
                "kind": "agent",
                "agent": {"profile_id": "local-writer", "prompt": "Review", "max_depth": 1}
            }))
            .unwrap(),
        );
        depth.edges.push(
            serde_json::from_value(json!({
                "from": "writer", "from_port": "main", "to": "review", "to_port": "main"
            }))
            .unwrap(),
        );
        let limited = store.resolve_agent_route(&depth, depth.node("review").unwrap());
        assert!(matches!(limited, Err(Error::Invalid(_))));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn schema_seven_workflows_remain_valid_without_agent_nodes() {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 7,
            "id": "ask",
            "name": "Ask",
            "nodes": [
                {"id": "start", "kind": "manual"},
                {"id": "model", "kind": "llm", "model": {"provider_id": "llama-local", "prompt": "Hello"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "model", "to_port": "main"}]
        }))
        .unwrap();
        workflow.validate_manual().unwrap();
        let (dir, mut store) = store();
        store
            .publish(Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
