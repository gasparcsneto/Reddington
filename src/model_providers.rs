//! Unified registry for local, cloud, standard, and abliterated model providers.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 26;
pub(crate) const IR_VERSION: u32 = 7;
pub const MAX_PROVIDERS: i64 = 64;
pub const MODEL_LEASE_MS: i64 = 60_000;
const MAX_NAME: usize = 120;
const MAX_MODEL_ID: usize = 160;
const MAX_URL: usize = 512;
const MAX_ENV: usize = 64;
const MAX_PROMPT: usize = 4_096;
const BUILTIN_ID: &str = "llama-local";

pub(crate) const SCHEMA: &str = "
CREATE TABLE model_providers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('llama_local','openai_compatible','acp')),
    classification TEXT NOT NULL CHECK(classification IN ('standard','abliterated')),
    locality TEXT NOT NULL CHECK(locality IN ('local','cloud')),
    model_id TEXT NOT NULL,
    base_url TEXT,
    context_window INTEGER CHECK(context_window IS NULL OR (typeof(context_window)='integer' AND context_window BETWEEN 1 AND 10000000)),
    api_key_env TEXT,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    builtin INTEGER NOT NULL CHECK(builtin IN (0,1)),
    harness TEXT,
    revision INTEGER NOT NULL CHECK(revision > 0),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms >= created_ms)
);
CREATE TABLE model_provider_events (
    sequence INTEGER PRIMARY KEY,
    provider_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('created','updated','removed','seeded')),
    actor TEXT NOT NULL,
    time_ms INTEGER NOT NULL
);
PRAGMA user_version=26;
";

const SEED: &str = "
INSERT OR IGNORE INTO model_providers(
    id,name,kind,classification,locality,model_id,base_url,context_window,api_key_env,
    enabled,builtin,harness,revision,created_ms,updated_ms
) VALUES (
    'llama-local','Local llama.cpp','llama_local','standard','local','local',NULL,NULL,NULL,
    1,1,NULL,1,0,0
);
INSERT INTO model_provider_events(provider_id,kind,actor,time_ms)
SELECT 'llama-local','seeded','system',0
WHERE NOT EXISTS(
    SELECT 1 FROM model_provider_events WHERE provider_id='llama-local' AND kind='seeded'
);
";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    LlamaLocal,
    OpenaiCompatible,
    Acp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Classification {
    Standard,
    Abliterated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locality {
    Local,
    Cloud,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderDraft {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub classification: Classification,
    pub locality: Locality,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default)]
    pub input_cost_per_1m: f64,
    #[serde(default)]
    pub output_cost_per_1m: f64,
}

fn enabled_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderUpdate {
    pub expected_revision: i64,
    pub name: String,
    pub kind: ProviderKind,
    pub classification: Classification,
    pub locality: Locality,
    pub model_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(default)]
    pub input_cost_per_1m: f64,
    #[serde(default)]
    pub output_cost_per_1m: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub classification: Classification,
    pub locality: Locality,
    pub model_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    pub secret_required: bool,
    pub secret_configured: bool,
    pub enabled: bool,
    pub builtin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    pub revision: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default)]
    pub input_cost_per_1m: f64,
    #[serde(default)]
    pub output_cost_per_1m: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderCheck {
    pub id: String,
    pub ok: bool,
    pub enabled: bool,
    pub secret_required: bool,
    pub secret_configured: bool,
    pub issues: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelBinding {
    pub provider_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_field: Option<String>,
}

impl ProviderKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::LlamaLocal => "llama_local",
            Self::OpenaiCompatible => "openai_compatible",
            Self::Acp => "acp",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "llama_local" => Ok(Self::LlamaLocal),
            "openai_compatible" => Ok(Self::OpenaiCompatible),
            "acp" => Ok(Self::Acp),
            _ => Err(Error::Storage("stored provider kind is invalid".into())),
        }
    }
}

impl Classification {
    fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Abliterated => "abliterated",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "standard" => Ok(Self::Standard),
            "abliterated" => Ok(Self::Abliterated),
            _ => Err(Error::Storage(
                "stored provider classification is invalid".into(),
            )),
        }
    }
}

impl Locality {
    fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "local" => Ok(Self::Local),
            "cloud" => Ok(Self::Cloud),
            _ => Err(Error::Storage("stored provider locality is invalid".into())),
        }
    }
}

pub fn secret_configured(api_key_env: Option<&str>) -> bool {
    match api_key_env {
        None => true,
        // The token of an OAuth2 connection is held in memory under a
        // variable's name, not in the environment.
        Some(name) if name.starts_with(crate::oauth_connections::TOKEN_ENV_PREFIX) => {
            crate::oauth_connections::token_known(name)
        }
        Some(name) => std::env::var_os(name).is_some_and(|value| !value.is_empty()),
    }
}

pub fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b'A'..=b'Z' | b'_'))
        && name.len() <= MAX_ENV
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn valid_model_id(value: &str) -> bool {
    valid_text(value, MAX_MODEL_ID, false)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'"' && byte != b'\\')
}

fn loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

pub fn validate_base_url(url: &str, locality: Locality, kind: ProviderKind) -> Result<()> {
    if url.len() > MAX_URL || url.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(Error::Invalid("invalid provider base URL".into()));
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| Error::Invalid("provider base URL must use http or https".into()))?;
    if rest.is_empty() || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return Err(Error::Invalid(
            "provider base URL must not include credentials, query, or fragment".into(),
        ));
    }
    let host = rest.split('/').next().unwrap_or("");
    let hostname = host
        .rsplit_once(':')
        .filter(|(name, port)| {
            !name.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) && !port.is_empty()
        })
        .map(|(name, _)| name)
        .unwrap_or(host);
    if hostname.is_empty() {
        return Err(Error::Invalid("provider base URL host is required".into()));
    }
    if url.starts_with("http://") && locality == Locality::Cloud {
        return Err(Error::Invalid(
            "cloud providers must use an https base URL".into(),
        ));
    }
    if kind == ProviderKind::LlamaLocal && !loopback_host(hostname) {
        return Err(Error::Invalid(
            "local llama.cpp endpoints must use a loopback host".into(),
        ));
    }
    if locality == Locality::Local
        && kind == ProviderKind::OpenaiCompatible
        && url.starts_with("http://")
        && !loopback_host(hostname)
        && hostname != "host.docker.internal"
        && hostname != "ollama"
    {
        return Err(Error::Invalid(
            "local HTTP model endpoints must use a loopback host".into(),
        ));
    }
    Ok(())
}

impl ProviderDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid provider id".into()));
        }
        validate_fields(
            &self.name,
            self.kind,
            self.classification,
            self.locality,
            &self.model_id,
            self.base_url.as_deref(),
            self.context_window,
            self.api_key_env.as_deref(),
            self.harness.as_deref(),
        )?;
        validate_costs(self.input_cost_per_1m, self.output_cost_per_1m)
    }
}

impl ProviderUpdate {
    pub fn validate(&self) -> Result<()> {
        if self.expected_revision < 1 {
            return Err(Error::Invalid("expected_revision is required".into()));
        }
        validate_fields(
            &self.name,
            self.kind,
            self.classification,
            self.locality,
            &self.model_id,
            self.base_url.as_deref(),
            self.context_window,
            self.api_key_env.as_deref(),
            self.harness.as_deref(),
        )?;
        validate_costs(self.input_cost_per_1m, self.output_cost_per_1m)
    }
}

fn validate_costs(input_cost_per_1m: f64, output_cost_per_1m: f64) -> Result<()> {
    if !input_cost_per_1m.is_finite()
        || !output_cost_per_1m.is_finite()
        || input_cost_per_1m < 0.0
        || output_cost_per_1m < 0.0
    {
        return Err(Error::Invalid(
            "provider token costs must be non-negative USD amounts".into(),
        ));
    }
    Ok(())
}

impl ModelBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.provider_id) {
            return Err(Error::Invalid("invalid model provider id".into()));
        }
        if self
            .model_id
            .as_deref()
            .is_some_and(|value| !valid_model_id(value))
        {
            return Err(Error::Invalid("invalid model id override".into()));
        }
        if self
            .skill_id
            .as_deref()
            .is_some_and(|value| !valid_id(value))
        {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        match (&self.prompt, &self.prompt_path) {
            (Some(prompt), None) if valid_text(prompt, MAX_PROMPT, true) => {}
            (None, Some(path)) if crate::model::valid_payload_path(path) => {}
            (Some(prompt), Some(path))
                if valid_text(prompt, MAX_PROMPT, true)
                    && crate::model::valid_payload_path(path) => {}
            _ => {
                return Err(Error::Invalid(
                    "LLM nodes require a prompt, a prompt path, or both".into(),
                ));
            }
        }
        if self
            .output_field
            .as_deref()
            .is_some_and(|value| !valid_id(value))
        {
            return Err(Error::Invalid("invalid model output field".into()));
        }
        Ok(())
    }

    pub fn output_key(&self) -> &str {
        self.output_field.as_deref().unwrap_or("reply")
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_fields(
    name: &str,
    kind: ProviderKind,
    classification: Classification,
    locality: Locality,
    model_id: &str,
    base_url: Option<&str>,
    context_window: Option<u32>,
    api_key_env: Option<&str>,
    harness: Option<&str>,
) -> Result<()> {
    if !valid_text(name, MAX_NAME, false) {
        return Err(Error::Invalid("invalid provider name".into()));
    }
    if contains_secret_material(name) || contains_secret_material(model_id) {
        return Err(Error::Invalid(
            "provider fields must not contain raw secret material".into(),
        ));
    }
    if !valid_model_id(model_id) {
        return Err(Error::Invalid("invalid model id".into()));
    }
    if context_window.is_some_and(|value| !(1..=10_000_000).contains(&value)) {
        return Err(Error::Invalid(
            "context window must be an integer from 1 to 10000000".into(),
        ));
    }
    if let Some(env) = api_key_env
        && !valid_env_name(env)
    {
        return Err(Error::Invalid(
            "api_key_env must be an uppercase environment variable name".into(),
        ));
    }
    if harness.is_some_and(|value| !valid_id(value)) {
        return Err(Error::Invalid("invalid ACP harness id".into()));
    }
    match kind {
        ProviderKind::LlamaLocal => {
            if locality != Locality::Local {
                return Err(Error::Invalid(
                    "llama.cpp providers must be classified as local".into(),
                ));
            }
            let _ = classification;
            if api_key_env.is_some() {
                return Err(Error::Invalid(
                    "llama.cpp providers do not take an API key reference".into(),
                ));
            }
            if harness.is_some() {
                return Err(Error::Invalid(
                    "llama.cpp providers do not take ACP harness metadata".into(),
                ));
            }
            if let Some(url) = base_url {
                if contains_secret_material(url) {
                    return Err(Error::Invalid(
                        "provider fields must not contain raw secret material".into(),
                    ));
                }
                validate_base_url(url, locality, kind)?;
            }
        }
        ProviderKind::OpenaiCompatible => {
            let url = base_url.ok_or_else(|| {
                Error::Invalid("OpenAI-compatible providers require a base URL".into())
            })?;
            if contains_secret_material(url) {
                return Err(Error::Invalid(
                    "provider fields must not contain raw secret material".into(),
                ));
            }
            validate_base_url(url, locality, kind)?;
            if locality == Locality::Cloud && api_key_env.is_none() {
                return Err(Error::Invalid(
                    "cloud OpenAI-compatible providers require api_key_env".into(),
                ));
            }
            if harness.is_some() {
                return Err(Error::Invalid(
                    "OpenAI-compatible providers do not take ACP harness metadata".into(),
                ));
            }
        }
        ProviderKind::Acp => {
            if let Some(url) = base_url {
                validate_base_url(url, locality, kind)?;
            }
        }
    }
    Ok(())
}

fn read_provider(row: &Row<'_>) -> rusqlite::Result<ModelProvider> {
    let api_key_env: Option<String> = row.get(8)?;
    Ok(ModelProvider {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: ProviderKind::parse(&row.get::<_, String>(2)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, error.into())
        })?,
        classification: Classification::parse(&row.get::<_, String>(3)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, error.into())
        })?,
        locality: Locality::parse(&row.get::<_, String>(4)?).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, error.into())
        })?,
        model_id: row.get(5)?,
        base_url: row.get(6)?,
        context_window: row.get(7)?,
        secret_required: api_key_env.is_some(),
        secret_configured: secret_configured(api_key_env.as_deref()),
        api_key_env,
        enabled: row.get::<_, i64>(9)? == 1,
        builtin: row.get::<_, i64>(10)? == 1,
        harness: row.get(11)?,
        revision: row.get(12)?,
        created_ms: row.get(13)?,
        updated_ms: row.get(14)?,
        input_cost_per_1m: row.get::<_, f64>(15).unwrap_or(0.0),
        output_cost_per_1m: row.get::<_, f64>(16).unwrap_or(0.0),
    })
}

const SELECT: &str = "SELECT id,name,kind,classification,locality,model_id,base_url,context_window,
            api_key_env,enabled,builtin,harness,revision,created_ms,updated_ms,
            COALESCE(input_cost_per_1m, 0), COALESCE(output_cost_per_1m, 0)
     FROM model_providers";

fn load(connection: &Connection, id: &str) -> Result<ModelProvider> {
    connection
        .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_provider)
        .optional()?
        .ok_or(Error::NotFound)
}

fn record(connection: &Connection, id: &str, kind: &str, actor: &str, now: i64) -> Result<()> {
    connection.execute(
        "INSERT INTO model_provider_events(provider_id,kind,actor,time_ms) VALUES(?1,?2,?3,?4)",
        params![id, kind, actor, now],
    )?;
    Ok(())
}

pub(crate) fn seed(connection: &Connection) -> Result<()> {
    connection.execute_batch(SEED)?;
    Ok(())
}

impl SqliteStore {
    pub fn list_model_providers(&self) -> Result<Vec<ModelProvider>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY builtin DESC, id"))?;
        let rows = statement.query_map([], read_provider)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn model_provider(&self, id: &str) -> Result<ModelProvider> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid provider id".into()));
        }
        load(&self.connection, id)
    }

    pub fn create_model_provider(
        &mut self,
        draft: ProviderDraft,
        actor: &str,
        now: i64,
    ) -> Result<ModelProvider> {
        draft.validate()?;
        if !valid_id(actor) {
            return Err(Error::Forbidden);
        }
        let tx = self.write()?;
        let count: i64 =
            tx.query_row("SELECT COUNT(*) FROM model_providers", [], |row| row.get(0))?;
        if count >= MAX_PROVIDERS {
            return Err(Error::Capacity);
        }
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM model_providers WHERE id=?1)",
            [&draft.id],
            |row| row.get(0),
        )?;
        if exists {
            return Err(Error::Conflict("provider id already exists".into()));
        }
        tx.execute(
            "INSERT INTO model_providers(
                id,name,kind,classification,locality,model_id,base_url,context_window,api_key_env,
                enabled,builtin,harness,revision,created_ms,updated_ms,input_cost_per_1m,output_cost_per_1m
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,1,?12,?12,?13,?14)",
            params![
                draft.id,
                draft.name,
                draft.kind.as_str(),
                draft.classification.as_str(),
                draft.locality.as_str(),
                draft.model_id,
                draft.base_url,
                draft.context_window,
                draft.api_key_env,
                i64::from(draft.enabled),
                draft.harness,
                now,
                draft.input_cost_per_1m,
                draft.output_cost_per_1m
            ],
        )?;
        record(&tx, &draft.id, "created", actor, now)?;
        let provider = load(&tx, &draft.id)?;
        tx.commit()?;
        Ok(provider)
    }

    pub fn update_model_provider(
        &mut self,
        id: &str,
        update: ProviderUpdate,
        actor: &str,
        now: i64,
    ) -> Result<ModelProvider> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid provider id".into()));
        }
        update.validate()?;
        if !valid_id(actor) {
            return Err(Error::Forbidden);
        }
        let tx = self.write()?;
        let current = load(&tx, id)?;
        if current.revision != update.expected_revision {
            return Err(Error::Conflict("provider revision has changed".into()));
        }
        if current.builtin
            && (update.kind != ProviderKind::LlamaLocal
                || update.locality != Locality::Local
                || id != BUILTIN_ID)
        {
            return Err(Error::Invalid(
                "the built-in llama.cpp provider kind cannot change".into(),
            ));
        }
        tx.execute(
            "UPDATE model_providers SET name=?2,kind=?3,classification=?4,locality=?5,model_id=?6,
                    base_url=?7,context_window=?8,api_key_env=?9,enabled=?10,harness=?11,
                    revision=revision+1,updated_ms=?12,input_cost_per_1m=?13,output_cost_per_1m=?14
             WHERE id=?1",
            params![
                id,
                update.name,
                update.kind.as_str(),
                update.classification.as_str(),
                update.locality.as_str(),
                update.model_id,
                update.base_url,
                update.context_window,
                update.api_key_env,
                i64::from(update.enabled),
                update.harness,
                now,
                update.input_cost_per_1m,
                update.output_cost_per_1m
            ],
        )?;
        record(&tx, id, "updated", actor, now)?;
        let provider = load(&tx, id)?;
        tx.commit()?;
        Ok(provider)
    }

    pub fn delete_model_provider(&mut self, id: &str, actor: &str, now: i64) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid provider id".into()));
        }
        if !valid_id(actor) {
            return Err(Error::Forbidden);
        }
        let tx = self.write()?;
        let current = load(&tx, id)?;
        if current.builtin {
            return Err(Error::Invalid(
                "the built-in llama.cpp provider cannot be removed".into(),
            ));
        }
        tx.execute("DELETE FROM model_providers WHERE id=?1", [id])?;
        record(&tx, id, "removed", actor, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn check_model_provider(&self, id: &str) -> Result<ProviderCheck> {
        let provider = self.model_provider(id)?;
        let mut issues = Vec::new();
        if !provider.enabled {
            issues.push("provider is disabled".into());
        }
        if provider.secret_required && !provider.secret_configured {
            issues.push(format!(
                "referenced secret {} is not configured",
                provider.api_key_env.as_deref().unwrap_or("api_key_env")
            ));
        }
        if provider.kind == ProviderKind::OpenaiCompatible && provider.base_url.is_none() {
            issues.push("OpenAI-compatible providers require a base URL".into());
        }
        if provider.kind == ProviderKind::Acp {
            // A harness serves chat threads only, and only one the operator defined.
            match provider
                .harness
                .as_deref()
                .and_then(crate::harness::definition)
            {
                Some(definition) if definition.available() => {}
                Some(_) => {
                    issues.push("the harness's program is not installed on this server".into())
                }
                None => issues.push(format!(
                    "ACP harness is not defined on this server ({})",
                    crate::harness::FILE_ENV
                )),
            }
        }
        Ok(ProviderCheck {
            id: provider.id,
            ok: issues.is_empty(),
            enabled: provider.enabled,
            secret_required: provider.secret_required,
            secret_configured: provider.secret_configured,
            issues,
        })
    }

    pub fn published_skill_markdown(&self, skill_id: &str) -> Result<Option<String>> {
        if !valid_id(skill_id) {
            return Err(Error::Invalid("invalid skill id".into()));
        }
        let published = self
            .connection
            .query_row(
                "SELECT revision.markdown FROM skill_publications AS publication
                 JOIN skill_revisions AS revision
                   ON revision.skill_id=publication.skill_id
                  AND revision.revision=publication.revision
                  AND revision.package_sha256=publication.package_sha256
                 WHERE publication.skill_id=?1
                 ORDER BY publication.revision DESC LIMIT 1",
                [skill_id],
                |row| row.get(0),
            )
            .optional()?;
        if published.is_some() {
            return Ok(published);
        }
        self.studio_skill_template(skill_id)
    }

    pub(crate) fn validate_workflow_models(&self, workflow: &crate::model::Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow.nodes.iter().any(|node| {
                node.kind == crate::model::NodeKind::Llm
                    || node.kind == crate::model::NodeKind::Agent
                    || node.model.is_some()
            }) {
                return Err(Error::Invalid(
                    "LLM nodes require workflow schema_version 7".into(),
                ));
            }
            return Ok(());
        }
        let mut seen = BTreeSet::new();
        for node in &workflow.nodes {
            let Some(binding) = &node.model else {
                continue;
            };
            binding.validate()?;
            if !seen.insert(node.id.as_str()) {
                return Err(Error::Invalid("duplicate LLM node".into()));
            }
            let provider = self.model_provider(&binding.provider_id)?;
            if !provider.enabled {
                return Err(Error::Invalid(format!(
                    "model provider {} is disabled",
                    provider.id
                )));
            }
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Invalid(
                    "ACP providers cannot be bound to workflow LLM nodes yet".into(),
                ));
            }
            if let Some(skill_id) = &binding.skill_id
                && self.published_skill_markdown(skill_id)?.is_none()
            {
                return Err(Error::Invalid(format!(
                    "published skill {skill_id} is required"
                )));
            }
        }
        Ok(())
    }
}

/// Whether `text` holds `prefix` where a credential could start: at the start
/// of the text or after a character that is not an ASCII letter or digit, and
/// followed by one. A word that merely contains the prefix (`task-1`,
/// `risk-free`, `Flask-Login`, `network-policy` for `rk-`) is not a credential,
/// and neither is the prefix on its own in a sentence about keys.
pub fn starts_credential(text: &str, prefix: &str) -> bool {
    let bytes = text.as_bytes();
    text.match_indices(prefix).any(|(at, _)| {
        let before = at.checked_sub(1).map(|index| bytes[index]);
        let after = bytes.get(at + prefix.len());
        !before.is_some_and(|byte| byte.is_ascii_alphanumeric())
            && after.is_some_and(u8::is_ascii_alphanumeric)
    })
}

pub fn contains_secret_material(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    lowered.contains("api_key=")
        || lowered.contains("authorization:")
        || starts_credential(value, "sk-")
        || value.contains("Bearer ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_word_that_contains_the_prefix_is_not_a_secret() {
        for plain in [
            "a risk-free task-list",
            "Flask-Login questions",
            "mask-image is a CSS property",
            "disk-usage, desk-side, kiosk-mode, ask-me",
            "keys of that provider start with \"sk-\".",
            "sk-",
            "{\"label\":\"task-1\"}",
        ] {
            assert!(!contains_secret_material(plain), "{plain}");
        }
        let key = format!("sk-{}", "x1Y2".repeat(6));
        for secret in [
            key.clone(),
            format!("the key is {key}."),
            format!("{{\"token\":\"{key}\"}}"),
            format!("key={key}"),
            format!("task-1 then\n{key}"),
            "sk-test".to_owned(),
            "token sk-secret".to_owned(),
            "api_key=abc".to_owned(),
            "Authorization: Basic abc".to_owned(),
            "Bearer abc".to_owned(),
        ] {
            assert!(contains_secret_material(&secret), "{secret}");
        }
        assert!(!starts_credential(
            "network-policy and framework-agnostic",
            "rk-"
        ));
        assert!(starts_credential("use rk-live12345678", "rk-"));
    }

    fn draft() -> ProviderDraft {
        serde_json::from_value(json!({
            "id": "openrouter",
            "name": "OpenRouter",
            "kind": "openai_compatible",
            "classification": "standard",
            "locality": "cloud",
            "model_id": "openai/gpt-4o-mini",
            "base_url": "https://openrouter.ai/api/v1",
            "context_window": 128000,
            "api_key_env": "OPENROUTER_API_KEY",
            "enabled": true
        }))
        .unwrap()
    }

    #[test]
    fn rejects_raw_api_keys_and_accepts_env_references() {
        let mut value = serde_json::to_value(draft()).unwrap();
        value["api_key"] = json!("sk-secret-value");
        assert!(serde_json::from_value::<ProviderDraft>(value).is_err());
        assert!(draft().validate().is_ok());
        let mut local = draft();
        local.id = "ollama".into();
        local.locality = Locality::Local;
        local.classification = Classification::Abliterated;
        local.base_url = Some("http://127.0.0.1:11434/v1".into());
        local.api_key_env = None;
        assert!(local.validate().is_ok());
    }

    #[test]
    fn binding_round_trip_keeps_provider_and_skill() {
        let binding: ModelBinding = serde_json::from_value(json!({
            "provider_id": "ollama",
            "model_id": "llama3.2",
            "skill_id": "outline-notes",
            "prompt": "Summarize the input.",
            "output_field": "reply"
        }))
        .unwrap();
        binding.validate().unwrap();
        let encoded = serde_json::to_value(&binding).unwrap();
        assert_eq!(encoded["provider_id"], "ollama");
        assert!(encoded.get("api_key").is_none());
    }
}
