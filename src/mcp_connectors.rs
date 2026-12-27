//! Persistent MCP connector registry with env-only secrets and health checks.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, secret_configured, valid_env_name};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub const MAX_CONNECTORS: i64 = 128;
const MAX_NAME: usize = 120;
const MAX_ENDPOINT: usize = 512;
const MAX_COMMAND: usize = 256;
const MAX_TAGS: usize = 16;
const MAX_TAG: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorTransport {
    Http,
    Stdio,
    Builtin,
}

impl ConnectorTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Stdio => "stdio",
            Self::Builtin => "builtin",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "http" => Ok(Self::Http),
            "stdio" => Ok(Self::Stdio),
            "builtin" => Ok(Self::Builtin),
            _ => Err(Error::Storage("stored MCP transport is invalid".into())),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthStatus {
    #[default]
    Unknown,
    Healthy,
    Unhealthy,
    Disabled,
}

impl HealthStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Healthy => "healthy",
            Self::Unhealthy => "unhealthy",
            Self::Disabled => "disabled",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "unknown" => Ok(Self::Unknown),
            "healthy" => Ok(Self::Healthy),
            "unhealthy" => Ok(Self::Unhealthy),
            "disabled" => Ok(Self::Disabled),
            _ => Err(Error::Storage("stored MCP health status is invalid".into())),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorDraft {
    pub id: String,
    pub name: String,
    pub transport: ConnectorTransport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "enabled_default")]
    pub enabled: bool,
}

fn enabled_default() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorUpdate {
    pub name: String,
    pub transport: ConnectorTransport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct McpConnector {
    pub id: String,
    pub name: String,
    pub transport: ConnectorTransport,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    pub secret_required: bool,
    pub secret_configured: bool,
    pub tags: Vec<String>,
    pub enabled: bool,
    pub health_status: HealthStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_check_ms: Option<i64>,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConnectorCheck {
    pub id: String,
    pub ok: bool,
    pub enabled: bool,
    pub transport: ConnectorTransport,
    pub health_status: HealthStatus,
    pub secret_required: bool,
    pub secret_configured: bool,
    pub issues: Vec<String>,
    pub last_check_ms: i64,
    /// Whether the check asked the server itself. False when the
    /// configuration already rules the connector out, and for a built-in one.
    pub contacted: bool,
    /// How many tools the server listed, when it answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<usize>,
}

/// What asking a connector's server for its tools gave: how many it listed,
/// or why it did not answer.
pub type Reached = std::result::Result<usize, String>;

/// Whether a connector is configured well enough to be worth contacting.
pub fn contactable(connector: &McpConnector) -> bool {
    connector.transport != ConnectorTransport::Builtin && evaluate_health(connector).2
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct ConnectorQuery {
    pub q: Option<String>,
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpToolBinding {
    pub connector_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// Static tool arguments; string values may use `{{input.x}}` / `{{vars.X}}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<serde_json::Map<String, serde_json::Value>>,
    /// Payload path of an object merged under `arguments`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Fail the step when the tool reports `isError` instead of recording it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fail_on_error: bool,
}

impl McpToolBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.connector_id) {
            return Err(Error::Invalid("invalid MCP connector id".into()));
        }
        if self
            .tool_name
            .as_deref()
            .is_some_and(|name| !valid_id(name) && !valid_text(name, 64, false))
        {
            return Err(Error::Invalid("invalid MCP tool name".into()));
        }
        if let Some(arguments) = &self.arguments {
            let encoded = serde_json::to_string(arguments)
                .map_err(|_| Error::Invalid("invalid MCP arguments".into()))?;
            if encoded.len() > 16_384 || contains_secret_material(&encoded) {
                return Err(Error::Invalid(
                    "MCP arguments are too large or contain secret material".into(),
                ));
            }
        }
        if self
            .arguments_path
            .as_ref()
            .is_some_and(|path| !crate::model::valid_payload_path(path))
        {
            return Err(Error::Invalid("invalid MCP arguments_path".into()));
        }
        if self
            .timeout_ms
            .is_some_and(|timeout| !(100..=120_000).contains(&timeout))
        {
            return Err(Error::Invalid(
                "MCP timeout_ms must be between 100 and 120000".into(),
            ));
        }
        Ok(())
    }
}

fn encode_list(values: &[String]) -> Result<String> {
    serde_json::to_string(values).map_err(|_| Error::Invalid("invalid list encoding".into()))
}

fn decode_list(raw: &str) -> Result<Vec<String>> {
    serde_json::from_str(raw).map_err(|_| Error::Storage("stored list is invalid".into()))
}

fn validate_tags(tags: &[String]) -> Result<()> {
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid("connectors accept at most 16 tags".into()));
    }
    for tag in tags {
        if !valid_text(tag, MAX_TAG, false) || contains_secret_material(tag) {
            return Err(Error::Invalid("invalid connector tag".into()));
        }
    }
    Ok(())
}

fn validate_http_endpoint(url: &str) -> Result<()> {
    if url.len() > MAX_ENDPOINT || url.bytes().any(|byte| byte.is_ascii_whitespace()) {
        return Err(Error::Invalid("invalid MCP HTTP endpoint".into()));
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| Error::Invalid("MCP HTTP endpoint must use http or https".into()))?;
    if rest.is_empty() || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return Err(Error::Invalid(
            "MCP HTTP endpoint cannot include credentials, query, or fragment".into(),
        ));
    }
    if contains_secret_material(url) {
        return Err(Error::Invalid(
            "MCP endpoint cannot include secret material".into(),
        ));
    }
    Ok(())
}

fn validate_command(command: &str) -> Result<()> {
    if !valid_text(command, MAX_COMMAND, false) || contains_secret_material(command) {
        return Err(Error::Invalid("invalid MCP stdio command".into()));
    }
    if command.contains('\n') || command.contains('\0') {
        return Err(Error::Invalid("invalid MCP stdio command".into()));
    }
    Ok(())
}

fn validate_transport_fields(
    transport: ConnectorTransport,
    endpoint: Option<&str>,
    command: Option<&str>,
    api_key_env: Option<&str>,
) -> Result<()> {
    if let Some(name) = api_key_env
        && !valid_env_name(name)
    {
        return Err(Error::Invalid(
            "api_key_env must be an environment variable name".into(),
        ));
    }
    match transport {
        ConnectorTransport::Http => {
            let endpoint = endpoint
                .ok_or_else(|| Error::Invalid("HTTP MCP connectors require an endpoint".into()))?;
            validate_http_endpoint(endpoint)?;
            if command.is_some() {
                return Err(Error::Invalid(
                    "HTTP MCP connectors cannot include a stdio command".into(),
                ));
            }
        }
        ConnectorTransport::Stdio => {
            let command = command
                .ok_or_else(|| Error::Invalid("stdio MCP connectors require a command".into()))?;
            validate_command(command)?;
            if endpoint.is_some() {
                return Err(Error::Invalid(
                    "stdio MCP connectors cannot include an HTTP endpoint".into(),
                ));
            }
        }
        ConnectorTransport::Builtin => {
            if endpoint.is_some() || command.is_some() {
                return Err(Error::Invalid(
                    "builtin MCP connectors cannot include endpoint or command".into(),
                ));
            }
        }
    }
    Ok(())
}

impl ConnectorDraft {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid MCP connector id".into()));
        }
        ConnectorUpdate {
            name: self.name.clone(),
            transport: self.transport,
            endpoint: self.endpoint.clone(),
            command: self.command.clone(),
            api_key_env: self.api_key_env.clone(),
            tags: self.tags.clone(),
            enabled: self.enabled,
        }
        .validate()
    }
}

impl ConnectorUpdate {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.name, MAX_NAME, false) || contains_secret_material(&self.name) {
            return Err(Error::Invalid(
                "connector name must contain 1 to 120 bytes".into(),
            ));
        }
        validate_tags(&self.tags)?;
        validate_transport_fields(
            self.transport,
            self.endpoint.as_deref(),
            self.command.as_deref(),
            self.api_key_env.as_deref(),
        )
    }
}

fn read_connector(row: &Row<'_>) -> rusqlite::Result<McpConnector> {
    let transport: String = row.get(2)?;
    let tags: String = row.get(6)?;
    let health: String = row.get(8)?;
    let api_key_env: Option<String> = row.get(5)?;
    Ok(McpConnector {
        id: row.get(0)?,
        name: row.get(1)?,
        transport: ConnectorTransport::parse(&transport)
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        endpoint: row.get(3)?,
        command: row.get(4)?,
        secret_required: api_key_env.is_some(),
        secret_configured: secret_configured(api_key_env.as_deref()),
        api_key_env,
        tags: decode_list(&tags).map_err(|_| rusqlite::Error::InvalidQuery)?,
        enabled: row.get::<_, i64>(7)? == 1,
        health_status: HealthStatus::parse(&health).map_err(|_| rusqlite::Error::InvalidQuery)?,
        last_check_ms: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

const SELECT: &str = "SELECT id,name,transport,endpoint,command,api_key_env,tags,enabled,health_status,last_check_ms,updated_ms FROM mcp_connectors";

fn evaluate_health(connector: &McpConnector) -> (HealthStatus, Vec<String>, bool) {
    let mut issues = Vec::new();
    if !connector.enabled {
        issues.push("connector is disabled".into());
        return (HealthStatus::Disabled, issues, false);
    }
    if connector.secret_required && !connector.secret_configured {
        issues.push("referenced secret is not configured".into());
    }
    match connector.transport {
        ConnectorTransport::Http => {
            if connector.endpoint.as_deref().is_none_or(str::is_empty) {
                issues.push("HTTP endpoint is missing".into());
            }
        }
        ConnectorTransport::Stdio => {
            if connector.command.as_deref().is_none_or(str::is_empty) {
                issues.push("stdio command is missing".into());
            }
        }
        ConnectorTransport::Builtin => {}
    }
    let ok = issues.is_empty();
    (
        if ok {
            HealthStatus::Healthy
        } else {
            HealthStatus::Unhealthy
        },
        issues,
        ok,
    )
}

impl SqliteStore {
    pub fn list_mcp_connectors(&self, query: &ConnectorQuery) -> Result<Vec<McpConnector>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY updated_ms DESC, id"))?;
        let rows = statement.query_map([], read_connector)?;
        let mut connectors = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        if let Some(enabled) = query.enabled {
            connectors.retain(|connector| connector.enabled == enabled);
        }
        if let Some(text) = query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let needle = text.to_ascii_lowercase();
            connectors.retain(|connector| {
                connector.id.to_ascii_lowercase().contains(&needle)
                    || connector.name.to_ascii_lowercase().contains(&needle)
                    || connector.transport.as_str().contains(&needle)
                    || connector
                        .tags
                        .iter()
                        .any(|tag| tag.to_ascii_lowercase().contains(&needle))
            });
        }
        Ok(connectors)
    }

    pub fn mcp_connector(&self, id: &str) -> Result<McpConnector> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid MCP connector id".into()));
        }
        self.connection
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_connector)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_mcp_connector(
        &mut self,
        draft: ConnectorDraft,
        now: i64,
    ) -> Result<McpConnector> {
        draft.validate()?;
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM mcp_connectors", [], |row| row.get(0))?;
        if count >= MAX_CONNECTORS {
            return Err(Error::Capacity);
        }
        let health = if draft.enabled {
            HealthStatus::Unknown
        } else {
            HealthStatus::Disabled
        };
        let tx = self.write()?;
        let inserted = tx.execute(
            "INSERT INTO mcp_connectors(id,name,transport,endpoint,command,api_key_env,tags,enabled,health_status,last_check_ms,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,NULL,?10)",
            params![
                draft.id,
                draft.name,
                draft.transport.as_str(),
                draft.endpoint,
                draft.command,
                draft.api_key_env,
                encode_list(&draft.tags)?,
                i64::from(draft.enabled),
                health.as_str(),
                now
            ],
        );
        match inserted {
            Ok(_) => {
                tx.commit()?;
                self.mcp_connector(&draft.id)
            }
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(Error::Conflict("MCP connector id already exists".into()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn update_mcp_connector(
        &mut self,
        id: &str,
        update: ConnectorUpdate,
        now: i64,
    ) -> Result<McpConnector> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid MCP connector id".into()));
        }
        update.validate()?;
        let health = if update.enabled {
            HealthStatus::Unknown
        } else {
            HealthStatus::Disabled
        };
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE mcp_connectors SET name=?2,transport=?3,endpoint=?4,command=?5,api_key_env=?6,tags=?7,enabled=?8,health_status=?9,updated_ms=?10 WHERE id=?1",
            params![
                id,
                update.name,
                update.transport.as_str(),
                update.endpoint,
                update.command,
                update.api_key_env,
                encode_list(&update.tags)?,
                i64::from(update.enabled),
                health.as_str(),
                now
            ],
        )?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        self.mcp_connector(id)
    }

    pub fn delete_mcp_connector(&mut self, id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid MCP connector id".into()));
        }
        let changed = self
            .connection
            .execute("DELETE FROM mcp_connectors WHERE id=?1", [id])?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// Records a check. `reached` is what contacting the server gave, when
    /// the configuration allowed trying: a connector is healthy only if its
    /// server answered, not because its form is filled in.
    pub fn check_mcp_connector(
        &mut self,
        id: &str,
        reached: Option<Reached>,
        now: i64,
    ) -> Result<ConnectorCheck> {
        let connector = self.mcp_connector(id)?;
        let (mut status, mut issues, mut ok) = evaluate_health(&connector);
        let contacted = reached.is_some() && ok;
        let mut tools = None;
        match reached.filter(|_| ok) {
            Some(Ok(count)) => tools = Some(count),
            Some(Err(reason)) => {
                issues.push(format!("the server did not answer: {reason}"));
                status = HealthStatus::Unhealthy;
                ok = false;
            }
            None if ok && connector.transport == ConnectorTransport::Builtin => {
                issues.push("built-in catalog entry: there is no server to contact".into());
            }
            None if ok => {
                // Configured, and nobody asked the server: that is not known to be healthy.
                status = HealthStatus::Unknown;
                ok = false;
                issues.push("the server was not contacted".into());
            }
            None => {}
        }
        self.connection.execute(
            "UPDATE mcp_connectors SET health_status=?2,last_check_ms=?3,updated_ms=?3 WHERE id=?1",
            params![id, status.as_str(), now],
        )?;
        Ok(ConnectorCheck {
            id: connector.id,
            ok,
            enabled: connector.enabled,
            transport: connector.transport,
            health_status: status,
            secret_required: connector.secret_required,
            secret_configured: connector.secret_configured,
            issues,
            last_check_ms: now,
            contacted,
            tools,
        })
    }
}
