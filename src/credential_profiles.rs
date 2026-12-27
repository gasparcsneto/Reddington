//! Workspace credential profiles that persist env-var names only.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, secret_configured};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::{DEFAULT_WORKSPACE, resolve_workspace_id};
use crate::workflow_http::enforce_host_policy;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA_VERSION: i64 = 48;
const _: () = assert!(SCHEMA_VERSION > crate::studio_dlq::SCHEMA_VERSION);

const MAX_NAME: usize = 80;
const MAX_HEADER: usize = 64;
const MAX_PREFIX: usize = 32;
const MAX_NOTES: usize = 400;
const MAX_URL: usize = 512;
const MAX_LIST: usize = 200;
const SECRET_KEYS: &[&str] = &[
    "api_key",
    "apiKey",
    "token",
    "password",
    "secret",
    "authorization",
    "bearer",
    "credential",
    "value",
    "raw_secret",
    "api_key_value",
];

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS credential_profiles (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('bearer_token','api_key_header','basic_auth','webhook_secret','custom_headers')),
    header_name TEXT NOT NULL,
    prefix TEXT NOT NULL,
    env_var_name TEXT NOT NULL,
    secondary_env_var_name TEXT,
    base_url TEXT,
    notes TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS credential_profiles_workspace
    ON credential_profiles(workspace_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS chat_sessions (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    title TEXT NOT NULL,
    mode TEXT NOT NULL CHECK(mode IN ('workflow','direct_model')),
    workflow_id TEXT,
    provider_id TEXT,
    model_id TEXT,
    pinned INTEGER NOT NULL CHECK(pinned IN (0,1)),
    parent_session_id TEXT,
    forked_from_message_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS chat_sessions_workspace
    ON chat_sessions(workspace_id, pinned DESC, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS chat_messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK(role IN ('user','assistant','system')),
    content TEXT NOT NULL,
    provider_id TEXT,
    model_id TEXT,
    run_id INTEGER,
    trace_nodes_json TEXT NOT NULL DEFAULT '[]',
    attachments_json TEXT NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS chat_messages_session
    ON chat_messages(session_id, created_at, id);
PRAGMA user_version=48;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    BearerToken,
    ApiKeyHeader,
    BasicAuth,
    WebhookSecret,
    CustomHeaders,
}

impl CredentialKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BearerToken => "bearer_token",
            Self::ApiKeyHeader => "api_key_header",
            Self::BasicAuth => "basic_auth",
            Self::WebhookSecret => "webhook_secret",
            Self::CustomHeaders => "custom_headers",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "bearer_token" => Ok(Self::BearerToken),
            "api_key_header" => Ok(Self::ApiKeyHeader),
            "basic_auth" => Ok(Self::BasicAuth),
            "webhook_secret" => Ok(Self::WebhookSecret),
            "custom_headers" => Ok(Self::CustomHeaders),
            _ => Err(Error::Invalid("invalid credential profile kind".into())),
        }
    }

    fn default_header(self) -> &'static str {
        match self {
            Self::BearerToken | Self::BasicAuth => "Authorization",
            Self::ApiKeyHeader => "X-API-Key",
            Self::WebhookSecret => "X-Webhook-Secret",
            Self::CustomHeaders => "X-Custom-Auth",
        }
    }

    fn default_prefix(self) -> &'static str {
        match self {
            Self::BearerToken => "Bearer ",
            Self::BasicAuth => "Basic ",
            _ => "",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CredentialProfile {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub kind: String,
    pub header_name: String,
    pub prefix: String,
    pub env_var_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_env_var_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub notes: String,
    pub env_present: bool,
    pub secondary_env_present: bool,
    pub usage_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialDraft {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub header_name: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    pub env_var_name: String,
    #[serde(default)]
    pub secondary_env_var_name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub header_name: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub env_var_name: Option<String>,
    #[serde(default)]
    pub secondary_env_var_name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CredentialAuthSpec {
    pub kind: String,
    pub header_name: String,
    pub prefix: String,
    pub env_var_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_env_var_name: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CredentialTestReport {
    pub ok: bool,
    pub check_scope: &'static str,
    pub remote_verified: bool,
    pub env_present: bool,
    pub secondary_env_present: bool,
    pub ready: bool,
    pub header_preview: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url_status: Option<String>,
    pub message: String,
}

pub fn valid_credential_env_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (2..=64).contains(&bytes.len())
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || *byte == b'_')
}

pub fn reject_raw_secret_fields(value: &Value) -> Result<()> {
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    for key in object.keys() {
        let lowered = key.to_ascii_lowercase();
        if SECRET_KEYS
            .iter()
            .any(|item| item.eq_ignore_ascii_case(key) || lowered == item.to_ascii_lowercase())
        {
            return Err(Error::Invalid(
                "credential profiles store environment variable names only".into(),
            ));
        }
    }
    for (key, item) in object {
        if key == "prefix" || key == "header_name" || key == "kind" || key == "name" {
            continue;
        }
        if let Some(text) = item.as_str()
            && (text.contains("sk-")
                || text.to_ascii_lowercase().contains("api_key=")
                || text.to_ascii_lowercase().contains("authorization:"))
        {
            return Err(Error::Invalid(
                "credential profiles cannot include raw secret material".into(),
            ));
        }
    }
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn new_id(tx: &Transaction<'_>) -> Result<String> {
    let hex: String = tx.query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
    Ok(format!("cred-{hex}"))
}

fn validate_header_name(name: &str) -> Result<()> {
    if !valid_text(name, MAX_HEADER, false)
        || !name
            .bytes()
            // Some APIs name their header with underscores (`api_access_token`).
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(Error::Invalid("invalid credential header_name".into()));
    }
    Ok(())
}

fn validate_env(name: &str, field: &str) -> Result<()> {
    if !valid_credential_env_name(name) {
        return Err(Error::Invalid(format!(
            "{field} must match ^[A-Z][A-Z0-9_]{{1,63}}$"
        )));
    }
    if contains_secret_material(name) {
        return Err(Error::Invalid(format!(
            "{field} cannot contain raw secret material"
        )));
    }
    Ok(())
}

fn validate_base_url(url: &str) -> Result<()> {
    if !valid_text(url, MAX_URL, false) || contains_secret_material(url) {
        return Err(Error::Invalid(
            "credential base_url is empty, too large, or contains secret material".into(),
        ));
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(Error::Invalid(
            "credential base_url must use http or https".into(),
        ));
    }
    if url.contains('@') {
        return Err(Error::Invalid(
            "credential base_url must not include credentials".into(),
        ));
    }
    Ok(())
}

fn read_profile(row: &Row<'_>) -> rusqlite::Result<CredentialProfile> {
    let env_var_name: String = row.get(6)?;
    let secondary: Option<String> = row.get(7)?;
    Ok(CredentialProfile {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        kind: row.get(3)?,
        header_name: row.get(4)?,
        prefix: row.get(5)?,
        env_present: secret_configured(Some(&env_var_name)),
        secondary_env_present: secondary
            .as_deref()
            .map(|name| secret_configured(Some(name)))
            .unwrap_or(true),
        env_var_name,
        secondary_env_var_name: secondary,
        base_url: row.get(8)?,
        notes: row.get(9)?,
        usage_count: 0,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn load_profile(store: &SqliteStore, id: &str) -> Result<CredentialProfile> {
    if !valid_id(id) {
        return Err(Error::Invalid("invalid credential profile id".into()));
    }
    store
        .connection
        .query_row(
            "SELECT id, workspace_id, name, kind, header_name, prefix, env_var_name,
                    secondary_env_var_name, base_url, notes, created_at, updated_at
             FROM credential_profiles WHERE id=?1",
            [id],
            read_profile,
        )
        .optional()?
        .ok_or(Error::NotFound)
}

fn usage_count(store: &SqliteStore, workspace_id: &str, profile_id: &str) -> Result<i64> {
    let mut statement = store.connection.prepare(
        "SELECT r.document FROM revisions r
         JOIN workflows w ON w.id = r.workflow_id AND w.revision = r.revision
         WHERE COALESCE(w.workspace_id, 'default') = ?1",
    )?;
    let rows = statement.query_map([workspace_id], |row| row.get::<_, String>(0))?;
    let needle = format!("\"credential_profile_id\":\"{profile_id}\"");
    let needle_spaced = format!("\"credential_profile_id\": \"{profile_id}\"");
    let mut count = 0;
    for row in rows {
        let document = row?;
        if document.contains(&needle) || document.contains(&needle_spaced) {
            count += 1;
        }
    }
    Ok(count)
}

fn with_usage(store: &SqliteStore, mut profile: CredentialProfile) -> Result<CredentialProfile> {
    profile.usage_count = usage_count(store, &profile.workspace_id, &profile.id)?;
    Ok(profile)
}

impl SqliteStore {
    pub fn list_credential_profiles(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<CredentialProfile>> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(
            "SELECT id, workspace_id, name, kind, header_name, prefix, env_var_name,
                    secondary_env_var_name, base_url, notes, created_at, updated_at
             FROM credential_profiles WHERE workspace_id=?1
             ORDER BY updated_at DESC, id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![workspace_id, MAX_LIST as i64], read_profile)?;
        let mut profiles = Vec::new();
        for row in rows {
            profiles.push(with_usage(self, row?)?);
        }
        Ok(profiles)
    }

    pub fn credential_profile(&self, id: &str) -> Result<CredentialProfile> {
        with_usage(self, load_profile(self, id)?)
    }

    pub fn create_credential_profile(
        &mut self,
        draft: CredentialDraft,
    ) -> Result<CredentialProfile> {
        let workspace_id = resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let kind = CredentialKind::parse(draft.kind.trim())?;
        if !valid_text(&draft.name, MAX_NAME, false) || contains_secret_material(&draft.name) {
            return Err(Error::Invalid("invalid credential profile name".into()));
        }
        validate_env(&draft.env_var_name, "env_var_name")?;
        if kind == CredentialKind::BasicAuth {
            let secondary = draft.secondary_env_var_name.as_deref().ok_or_else(|| {
                Error::Invalid("basic_auth requires secondary_env_var_name".into())
            })?;
            validate_env(secondary, "secondary_env_var_name")?;
        } else if let Some(secondary) = draft.secondary_env_var_name.as_deref() {
            validate_env(secondary, "secondary_env_var_name")?;
        }
        let header_name = draft
            .header_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| kind.default_header())
            .to_owned();
        validate_header_name(&header_name)?;
        if let Some(id) = draft.id.as_deref()
            && self.find_oauth_connection(id)?.is_some()
        {
            return Err(Error::Conflict(
                "an OAuth connection already uses this id".into(),
            ));
        }
        let prefix = draft
            .prefix
            .clone()
            .unwrap_or_else(|| kind.default_prefix().to_owned());
        if prefix.len() > MAX_PREFIX
            || prefix.contains("sk-")
            || prefix.to_ascii_lowercase().contains("api_key=")
        {
            return Err(Error::Invalid("invalid credential prefix".into()));
        }
        if let Some(url) = draft.base_url.as_deref() {
            validate_base_url(url)?;
        }
        let notes = draft.notes.unwrap_or_default();
        if notes.len() > MAX_NOTES || contains_secret_material(&notes) {
            return Err(Error::Invalid("invalid credential notes".into()));
        }
        let now = now_ms();
        let tx = self.write()?;
        let id = match draft
            .id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(id) if valid_id(id) => id.to_owned(),
            Some(_) => return Err(Error::Invalid("invalid credential profile id".into())),
            None => new_id(&tx)?,
        };
        tx.execute(
            "INSERT INTO credential_profiles(
                id, workspace_id, name, kind, header_name, prefix, env_var_name,
                secondary_env_var_name, base_url, notes, created_at, updated_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)",
            params![
                id,
                workspace_id,
                draft.name.trim(),
                kind.as_str(),
                header_name,
                prefix,
                draft.env_var_name,
                draft.secondary_env_var_name,
                draft.base_url,
                notes,
                now
            ],
        )
        .map_err(|error| {
            if error.to_string().contains("UNIQUE") {
                Error::Conflict("credential profile id already exists".into())
            } else {
                Error::Storage(error.to_string())
            }
        })?;
        tx.commit()?;
        let profile = self.credential_profile(&id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &profile.workspace_id,
                entity_type: "credential",
                entity_id: &profile.id,
                entity_name: &profile.name,
                action: "create",
                summary: "Created credential profile",
                metadata: serde_json::json!({
                    "kind": profile.kind,
                    "env_var_name": profile.env_var_name,
                }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(profile)
    }

    pub fn update_credential_profile(
        &mut self,
        id: &str,
        update: CredentialUpdate,
    ) -> Result<CredentialProfile> {
        let current = load_profile(self, id)?;
        let kind = match update.kind.as_deref() {
            Some(value) => CredentialKind::parse(value.trim())?,
            None => CredentialKind::parse(&current.kind)?,
        };
        let name = update
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&current.name);
        if !valid_text(name, MAX_NAME, false) || contains_secret_material(name) {
            return Err(Error::Invalid("invalid credential profile name".into()));
        }
        let env_var_name = update
            .env_var_name
            .as_deref()
            .unwrap_or(&current.env_var_name);
        validate_env(env_var_name, "env_var_name")?;
        let secondary = update
            .secondary_env_var_name
            .clone()
            .or(current.secondary_env_var_name.clone());
        if kind == CredentialKind::BasicAuth {
            let secondary_name = secondary.as_deref().ok_or_else(|| {
                Error::Invalid("basic_auth requires secondary_env_var_name".into())
            })?;
            validate_env(secondary_name, "secondary_env_var_name")?;
        } else if let Some(secondary_name) = secondary.as_deref() {
            validate_env(secondary_name, "secondary_env_var_name")?;
        }
        let header_name = update
            .header_name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(&current.header_name);
        validate_header_name(header_name)?;
        let prefix = update.prefix.clone().unwrap_or(current.prefix.clone());
        if prefix.len() > MAX_PREFIX
            || prefix.contains("sk-")
            || prefix.to_ascii_lowercase().contains("api_key=")
        {
            return Err(Error::Invalid("invalid credential prefix".into()));
        }
        let base_url = match update.base_url {
            Some(value) if value.trim().is_empty() => None,
            Some(value) => {
                validate_base_url(value.trim())?;
                Some(value.trim().to_owned())
            }
            None => current.base_url.clone(),
        };
        let notes = update.notes.clone().unwrap_or(current.notes.clone());
        if notes.len() > MAX_NOTES || contains_secret_material(&notes) {
            return Err(Error::Invalid("invalid credential notes".into()));
        }
        let now = now_ms().max(current.updated_at);
        self.connection.execute(
            "UPDATE credential_profiles SET name=?2, kind=?3, header_name=?4, prefix=?5,
                    env_var_name=?6, secondary_env_var_name=?7, base_url=?8, notes=?9, updated_at=?10
             WHERE id=?1",
            params![
                id,
                name,
                kind.as_str(),
                header_name,
                prefix,
                env_var_name,
                secondary,
                base_url,
                notes,
                now
            ],
        )?;
        let profile = self.credential_profile(id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &profile.workspace_id,
                entity_type: "credential",
                entity_id: &profile.id,
                entity_name: &profile.name,
                action: "update",
                summary: "Updated credential profile",
                metadata: serde_json::json!({
                    "kind": profile.kind,
                    "env_var_name": profile.env_var_name,
                }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(profile)
    }

    pub fn delete_credential_profile(&mut self, id: &str) -> Result<()> {
        let profile = load_profile(self, id)?;
        self.connection
            .execute("DELETE FROM credential_profiles WHERE id=?1", [id])?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &profile.workspace_id,
                entity_type: "credential",
                entity_id: &profile.id,
                entity_name: &profile.name,
                action: "delete",
                summary: "Deleted credential profile",
                metadata: serde_json::json!({
                    "kind": profile.kind,
                    "env_var_name": profile.env_var_name,
                }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(())
    }

    pub fn test_credential_profile(&self, id: &str) -> Result<CredentialTestReport> {
        let profile = load_profile(self, id)?;
        let env_present = secret_configured(Some(&profile.env_var_name));
        let secondary_env_present = profile
            .secondary_env_var_name
            .as_deref()
            .map(|name| secret_configured(Some(name)))
            .unwrap_or(true);
        Ok(credential_configuration_report(
            &profile,
            env_present,
            secondary_env_present,
        ))
    }

    pub fn credential_env_template(&self, workspace_id: Option<&str>) -> Result<String> {
        let profiles = self.list_credential_profiles(workspace_id)?;
        let mut names = Vec::new();
        for profile in profiles {
            if !names.contains(&profile.env_var_name) {
                names.push(profile.env_var_name);
            }
            if let Some(secondary) = profile.secondary_env_var_name
                && !names.contains(&secondary)
            {
                names.push(secondary);
            }
        }
        names.sort();
        let mut snippet =
            String::from("# Credential profile environment names only. Leave values empty.\n");
        for name in names {
            snippet.push_str(&name);
            snippet.push_str("=\n");
        }
        Ok(snippet)
    }

    pub fn credential_auth_spec(
        &self,
        workspace_id: &str,
        profile_id: &str,
    ) -> Result<CredentialAuthSpec> {
        if let Some(oauth) = self.find_oauth_connection(profile_id)? {
            // An OAuth2 connection is used like a bearer profile whose secret
            // is the in-memory access token.
            if oauth.workspace_id != workspace_id && oauth.workspace_id != DEFAULT_WORKSPACE {
                return Err(Error::Invalid(
                    "credential profile belongs to another workspace".into(),
                ));
            }
            return Ok(CredentialAuthSpec {
                kind: "bearer_token".into(),
                header_name: "Authorization".into(),
                prefix: "Bearer ".into(),
                env_var_name: crate::oauth_connections::token_env_name(&oauth.id),
                secondary_env_var_name: None,
            });
        }
        let profile = load_profile(self, profile_id)?;
        if profile.workspace_id != workspace_id && profile.workspace_id != DEFAULT_WORKSPACE {
            return Err(Error::Invalid(
                "credential profile belongs to another workspace".into(),
            ));
        }
        Ok(CredentialAuthSpec {
            kind: profile.kind,
            header_name: profile.header_name,
            prefix: profile.prefix,
            env_var_name: profile.env_var_name,
            secondary_env_var_name: profile.secondary_env_var_name,
        })
    }

    pub fn credential_auth_for_workflow(
        &self,
        workflow_id: &str,
        profile_id: &str,
    ) -> Result<CredentialAuthSpec> {
        let workspace_id = self
            .workflow_workspace_id(workflow_id)
            .unwrap_or_else(|_| DEFAULT_WORKSPACE.to_owned());
        self.credential_auth_spec(&workspace_id, profile_id)
    }
}

pub fn validate_optional_profile_id(profile_id: Option<&str>) -> Result<()> {
    if let Some(id) = profile_id
        && !valid_id(id)
    {
        return Err(Error::Invalid("invalid credential_profile_id".into()));
    }
    Ok(())
}

fn credential_configuration_report(
    profile: &CredentialProfile,
    env_present: bool,
    secondary_env_present: bool,
) -> CredentialTestReport {
    let ready = env_present && secondary_env_present;
    let masked = if profile.kind == "basic_auth" {
        "Basic ••••".to_owned()
    } else if profile.prefix.is_empty() {
        "••••".to_owned()
    } else {
        format!("{}••••", profile.prefix)
    };
    let mut header_preview = serde_json::Map::new();
    header_preview.insert(profile.header_name.clone(), json!(masked));
    let mut base_url_status = None;
    if let Some(url) = profile.base_url.as_deref() {
        base_url_status = Some(match enforce_host_policy(url, false) {
            Ok(()) => "ready".into(),
            Err(_) => "ssrf_blocked".into(),
        });
    }
    CredentialTestReport {
        ok: ready,
        check_scope: "configuration_only",
        remote_verified: false,
        env_present,
        secondary_env_present,
        ready,
        header_preview: Value::Object(header_preview),
        message: if !ready {
            "One or more referenced environment variables are missing. No remote authentication was attempted.".into()
        } else if base_url_status.as_deref() == Some("ssrf_blocked") {
            "Environment variables are set, but the base URL is blocked by the host policy. No remote authentication was attempted.".into()
        } else {
            "Referenced environment variables are set. No remote authentication was attempted."
                .into()
        },
        base_url_status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_report_never_claims_remote_authentication() {
        let profile = CredentialProfile {
            id: "test".into(),
            workspace_id: "default".into(),
            name: "Example".into(),
            kind: "bearer_token".into(),
            header_name: "Authorization".into(),
            prefix: "Bearer ".into(),
            env_var_name: "EXAMPLE_ENV".into(),
            secondary_env_var_name: None,
            base_url: Some("http://127.0.0.1:9".into()),
            notes: String::new(),
            env_present: true,
            secondary_env_present: true,
            usage_count: 0,
            created_at: 0,
            updated_at: 0,
        };
        let blocked = credential_configuration_report(&profile, true, true);
        assert_eq!(blocked.check_scope, "configuration_only");
        assert!(!blocked.remote_verified);
        assert_eq!(blocked.base_url_status.as_deref(), Some("ssrf_blocked"));
        assert!(blocked.message.contains("blocked"));
        assert!(blocked.ready); // legacy meaning: env names resolve
        let missing = credential_configuration_report(&profile, false, true);
        assert!(!missing.ready);
        assert!(!missing.remote_verified);
        assert!(missing.message.contains("missing"));
    }
}
