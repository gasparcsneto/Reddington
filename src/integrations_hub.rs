//! Integrations hub: installable MCP presets, API-spec import (OpenAPI 3,
//! Swagger 2, Postman), declarative plugins, and a best-effort n8n converter.
//! Everything it produces is ordinary node configuration (`mcp_tool`, `http`,
//! `code`), so the canvas, the agents, and the CLI need no new node kinds.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

pub(crate) const SCHEMA_VERSION: i64 = 55;
const _: () = assert!(SCHEMA_VERSION > crate::agent_memory::SCHEMA_VERSION);
pub const MAX_SPEC_BYTES: usize = 1_048_576;
const MAX_OPERATIONS: usize = 400;
const MAX_PACKAGES: i64 = 64;
const MAX_PLUGINS: i64 = 64;
const MAX_MANIFEST_BYTES: usize = 131_072;
const HTTP_METHODS: [&str; 5] = ["get", "post", "put", "patch", "delete"];

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS mcp_connector_tools (
            connector_id TEXT NOT NULL,
            name TEXT NOT NULL,
            description TEXT NOT NULL DEFAULT '',
            input_schema TEXT NOT NULL DEFAULT '{}',
            discovered_ms INTEGER NOT NULL,
            PRIMARY KEY (connector_id, name)
        );
        CREATE TABLE IF NOT EXISTS integration_packages (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            source TEXT NOT NULL,
            base_url TEXT NOT NULL,
            auth TEXT NOT NULL,
            operations TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS integration_plugins (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            version TEXT NOT NULL,
            manifest TEXT NOT NULL,
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            installed_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS oauth_connections (
            id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            template_id TEXT,
            grant_type TEXT NOT NULL CHECK(grant_type IN ('authorization_code','client_credentials','refresh_token')),
            authorize_url TEXT,
            token_url TEXT NOT NULL,
            scopes TEXT NOT NULL DEFAULT '',
            client_id_env TEXT NOT NULL,
            client_secret_env TEXT,
            refresh_token_env TEXT,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        PRAGMA user_version=55;",
    )?;
    Ok(())
}

/// A starting point for an MCP connector. Commands and endpoints are editable
/// templates: confirm them against the vendor's documentation before use.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct McpPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub transport: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<&'static str>,
    pub notes: &'static str,
}

const fn remote(
    id: &'static str,
    name: &'static str,
    category: &'static str,
    endpoint: &'static str,
    env: &'static str,
) -> McpPreset {
    McpPreset {
        id,
        name,
        category,
        transport: "http",
        endpoint: Some(endpoint),
        command: None,
        api_key_env: Some(env),
        notes: "Hosted MCP endpoint template; confirm the URL and token type in the vendor docs.",
    }
}

const fn local(
    id: &'static str,
    name: &'static str,
    category: &'static str,
    command: Option<&'static str>,
    env: Option<&'static str>,
    notes: &'static str,
) -> McpPreset {
    McpPreset {
        id,
        name,
        category,
        transport: "stdio",
        endpoint: None,
        command,
        api_key_env: env,
        notes,
    }
}

const BYO: &str =
    "No single reference server: supply the command or endpoint of the MCP server you use.";

const SLACK: &str = "Runs the reference server with npx. Set SLACK_BOT_TOKEN and SLACK_TEAM_ID on the server, with Node.js and REDDINGTON_MCP_STDIO=1.";
const POSTGRES: &str = "Runs the reference server with npx, giving it the connection string from DATABASE_URL on the server (the command holds the variable's name, never its value). Needs Node.js and REDDINGTON_MCP_STDIO=1.";
const GDRIVE: &str = "The reference server (`npx -y @modelcontextprotocol/server-gdrive`) signs in to Google in a browser on the server first. Do that there, then give the command here.";
const FILESYSTEM: &str = "Give the command with the folder to expose, for example `npx -y @modelcontextprotocol/server-filesystem /srv/shared`; never the folder that holds the Reddington database. Needs Node.js and REDDINGTON_MCP_STDIO=1 on the server.";

pub const MCP_PRESETS: &[McpPreset] = &[
    remote(
        "github",
        "GitHub",
        "dev",
        "https://api.githubcopilot.com/mcp/",
        "GITHUB_PERSONAL_ACCESS_TOKEN",
    ),
    remote(
        "notion",
        "Notion",
        "productivity",
        "https://mcp.notion.com/mcp",
        "NOTION_TOKEN",
    ),
    remote(
        "linear",
        "Linear",
        "dev",
        "https://mcp.linear.app/mcp",
        "LINEAR_API_KEY",
    ),
    remote(
        "jira",
        "Jira (Atlassian)",
        "dev",
        "https://mcp.atlassian.com/v1/mcp",
        "ATLASSIAN_API_TOKEN",
    ),
    remote(
        "stripe",
        "Stripe",
        "payments",
        "https://mcp.stripe.com",
        "STRIPE_SECRET_KEY",
    ),
    remote(
        "hubspot",
        "HubSpot",
        "sales",
        "https://mcp.hubspot.com",
        "HUBSPOT_ACCESS_TOKEN",
    ),
    remote(
        "supabase",
        "Supabase",
        "database",
        "https://mcp.supabase.com/mcp",
        "SUPABASE_ACCESS_TOKEN",
    ),
    local(
        "slack",
        "Slack",
        "messaging",
        // The reference server reads two variables; a connector passes one.
        Some("SLACK_TEAM_ID={env:SLACK_TEAM_ID} npx -y @modelcontextprotocol/server-slack"),
        Some("SLACK_BOT_TOKEN"),
        SLACK,
    ),
    local(
        "google-drive",
        "Google Drive",
        "google",
        // It signs in to Google in a browser on the server before it can
        // answer: there is nothing to start until someone has done that.
        None,
        None,
        GDRIVE,
    ),
    local(
        "postgres",
        "Postgres",
        "database",
        // The reference server takes the connection string as its argument.
        Some("npx -y @modelcontextprotocol/server-postgres {env:DATABASE_URL}"),
        Some("DATABASE_URL"),
        POSTGRES,
    ),
    local(
        "filesystem",
        "Filesystem",
        "local",
        // No default folder: `.` was the server's own folder, which holds the
        // database, so installing the preset as offered handed it to agents.
        None,
        None,
        FILESYSTEM,
    ),
    local(
        "gmail",
        "Gmail",
        "google",
        None,
        Some("GOOGLE_ACCESS_TOKEN"),
        BYO,
    ),
    local(
        "google-sheets",
        "Google Sheets",
        "google",
        None,
        Some("GOOGLE_ACCESS_TOKEN"),
        BYO,
    ),
    local(
        "google-calendar",
        "Google Calendar",
        "google",
        None,
        Some("GOOGLE_ACCESS_TOKEN"),
        BYO,
    ),
    local(
        "trello",
        "Trello",
        "productivity",
        None,
        Some("TRELLO_TOKEN"),
        BYO,
    ),
    local("mysql", "MySQL", "database", None, Some("MYSQL_URL"), BYO),
    local(
        "aws-s3",
        "AWS S3",
        "cloud",
        None,
        Some("AWS_SECRET_ACCESS_KEY"),
        BYO,
    ),
    local(
        "airtable",
        "Airtable",
        "productivity",
        None,
        Some("AIRTABLE_TOKEN"),
        BYO,
    ),
];

/// Authentication and base-URL template for a popular app.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CredentialTemplate {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    /// A credential-profile kind, or `connection_env` for non-HTTP services.
    pub kind: &'static str,
    pub header_name: &'static str,
    pub prefix: &'static str,
    pub env_var_name: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_env_var_name: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oauth: Option<OAuthTemplate>,
    pub notes: &'static str,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct OAuthTemplate {
    pub authorize_url: &'static str,
    pub token_url: &'static str,
    pub scopes: &'static str,
}

const GOOGLE: Option<OAuthTemplate> = Some(OAuthTemplate {
    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    scopes: "",
});

#[allow(clippy::too_many_arguments)]
const fn app(
    id: &'static str,
    name: &'static str,
    category: &'static str,
    kind: &'static str,
    header_name: &'static str,
    prefix: &'static str,
    env_var_name: &'static str,
    base_url: Option<&'static str>,
    notes: &'static str,
) -> CredentialTemplate {
    CredentialTemplate {
        id,
        name,
        category,
        kind,
        header_name,
        prefix,
        env_var_name,
        secondary_env_var_name: None,
        base_url,
        oauth: None,
        notes,
    }
}

const fn with_oauth(
    mut template: CredentialTemplate,
    oauth: Option<OAuthTemplate>,
) -> CredentialTemplate {
    template.oauth = oauth;
    template
}

const fn with_secondary(
    mut template: CredentialTemplate,
    name: &'static str,
) -> CredentialTemplate {
    template.secondary_env_var_name = Some(name);
    template
}

const SELF_HOSTED: &str = "Self-hosted: set the base URL of your instance.";
const VIA_MCP: &str =
    "Not an HTTP API: keep the connection string in this variable and use an MCP server preset.";

pub const CREDENTIAL_TEMPLATES: &[CredentialTemplate] = &[
    with_oauth(
        app(
            "gmail",
            "Gmail",
            "google",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "GOOGLE_ACCESS_TOKEN",
            Some("https://gmail.googleapis.com"),
            "OAuth2 scopes: gmail.*",
        ),
        GOOGLE,
    ),
    with_oauth(
        app(
            "google-drive",
            "Google Drive",
            "google",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "GOOGLE_ACCESS_TOKEN",
            Some("https://www.googleapis.com/drive/v3"),
            "OAuth2 scopes: drive.*",
        ),
        GOOGLE,
    ),
    with_oauth(
        app(
            "google-sheets",
            "Google Sheets",
            "google",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "GOOGLE_ACCESS_TOKEN",
            Some("https://sheets.googleapis.com/v4"),
            "OAuth2 scopes: spreadsheets",
        ),
        GOOGLE,
    ),
    with_oauth(
        app(
            "google-calendar",
            "Google Calendar",
            "google",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "GOOGLE_ACCESS_TOKEN",
            Some("https://www.googleapis.com/calendar/v3"),
            "OAuth2 scopes: calendar.*",
        ),
        GOOGLE,
    ),
    app(
        "whatsapp-evolution",
        "WhatsApp (Evolution API)",
        "messaging",
        "api_key_header",
        "apikey",
        "",
        "EVOLUTION_API_KEY",
        None,
        SELF_HOSTED,
    ),
    app(
        "telegram",
        "Telegram Bot",
        "messaging",
        "webhook_secret",
        "X-Telegram-Bot-Api-Secret-Token",
        "",
        "TELEGRAM_BOT_TOKEN",
        Some("https://api.telegram.org"),
        "The bot token goes in the URL path (/bot<token>/…); keep it in the variable and use a channel gateway or notify node.",
    ),
    with_oauth(
        app(
            "slack",
            "Slack",
            "messaging",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "SLACK_BOT_TOKEN",
            Some("https://slack.com/api"),
            "Bot token (xoxb-…) or OAuth2.",
        ),
        Some(OAuthTemplate {
            authorize_url: "https://slack.com/oauth/v2/authorize",
            token_url: "https://slack.com/api/oauth.v2.access",
            scopes: "chat:write",
        }),
    ),
    app(
        "discord",
        "Discord Bot",
        "messaging",
        "bearer_token",
        "Authorization",
        "Bot ",
        "DISCORD_BOT_TOKEN",
        Some("https://discord.com/api/v10"),
        "Bot tokens use the `Bot ` prefix.",
    ),
    app(
        "chatwoot",
        "Chatwoot",
        "messaging",
        "api_key_header",
        "api_access_token",
        "",
        "CHATWOOT_API_TOKEN",
        None,
        SELF_HOSTED,
    ),
    with_secondary(
        app(
            "twilio",
            "Twilio",
            "messaging",
            "basic_auth",
            "Authorization",
            "Basic ",
            "TWILIO_ACCOUNT_SID",
            Some("https://api.twilio.com/2010-04-01"),
            "Basic auth: account SID and auth token.",
        ),
        "TWILIO_AUTH_TOKEN",
    ),
    app(
        "sendgrid",
        "SendGrid",
        "messaging",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "SENDGRID_API_KEY",
        Some("https://api.sendgrid.com/v3"),
        "",
    ),
    app(
        "notion",
        "Notion",
        "productivity",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "NOTION_TOKEN",
        Some("https://api.notion.com/v1"),
        "Also send a Notion-Version header.",
    ),
    with_oauth(
        app(
            "github",
            "GitHub",
            "dev",
            "bearer_token",
            "Authorization",
            "Bearer ",
            "GITHUB_TOKEN",
            Some("https://api.github.com"),
            "",
        ),
        Some(OAuthTemplate {
            authorize_url: "https://github.com/login/oauth/authorize",
            token_url: "https://github.com/login/oauth/access_token",
            scopes: "repo",
        }),
    ),
    with_secondary(
        app(
            "jira",
            "Jira",
            "dev",
            "basic_auth",
            "Authorization",
            "Basic ",
            "JIRA_EMAIL",
            None,
            "Basic auth: account email and API token. Base URL: https://<site>.atlassian.net/rest/api/3",
        ),
        "JIRA_API_TOKEN",
    ),
    app(
        "clickup",
        "ClickUp",
        "productivity",
        "api_key_header",
        "Authorization",
        "",
        "CLICKUP_API_TOKEN",
        Some("https://api.clickup.com/api/v2"),
        "",
    ),
    app(
        "trello",
        "Trello",
        "productivity",
        "custom_headers",
        "X-Custom-Auth",
        "",
        "TRELLO_API_KEY",
        Some("https://api.trello.com/1"),
        "Trello expects key and token as query parameters.",
    ),
    app(
        "linear",
        "Linear",
        "dev",
        "api_key_header",
        "Authorization",
        "",
        "LINEAR_API_KEY",
        Some("https://api.linear.app/graphql"),
        "",
    ),
    app(
        "todoist",
        "Todoist",
        "productivity",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "TODOIST_API_TOKEN",
        Some("https://api.todoist.com/rest/v2"),
        "",
    ),
    app(
        "airtable",
        "Airtable",
        "productivity",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "AIRTABLE_TOKEN",
        Some("https://api.airtable.com/v0"),
        "",
    ),
    app(
        "postgres",
        "Postgres",
        "database",
        "connection_env",
        "",
        "",
        "DATABASE_URL",
        None,
        VIA_MCP,
    ),
    app(
        "mysql",
        "MySQL",
        "database",
        "connection_env",
        "",
        "",
        "MYSQL_URL",
        None,
        VIA_MCP,
    ),
    app(
        "mongodb",
        "MongoDB",
        "database",
        "connection_env",
        "",
        "",
        "MONGODB_URI",
        None,
        VIA_MCP,
    ),
    app(
        "redis",
        "Redis",
        "database",
        "connection_env",
        "",
        "",
        "REDIS_URL",
        None,
        VIA_MCP,
    ),
    app(
        "supabase",
        "Supabase",
        "database",
        "api_key_header",
        "apikey",
        "",
        "SUPABASE_KEY",
        None,
        "Base URL: https://<project>.supabase.co/rest/v1",
    ),
    app(
        "aws-s3",
        "AWS S3",
        "cloud",
        "connection_env",
        "",
        "",
        "AWS_SECRET_ACCESS_KEY",
        None,
        "Requests need SigV4 signing: use an MCP server preset.",
    ),
    app(
        "stripe",
        "Stripe",
        "payments",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "STRIPE_SECRET_KEY",
        Some("https://api.stripe.com/v1"),
        "",
    ),
    app(
        "hubspot",
        "HubSpot",
        "sales",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "HUBSPOT_ACCESS_TOKEN",
        Some("https://api.hubapi.com"),
        "",
    ),
    app(
        "pipedrive",
        "Pipedrive",
        "sales",
        "api_key_header",
        "x-api-token",
        "",
        "PIPEDRIVE_API_TOKEN",
        Some("https://api.pipedrive.com/v1"),
        "",
    ),
    with_secondary(
        app(
            "woocommerce",
            "WooCommerce",
            "sales",
            "basic_auth",
            "Authorization",
            "Basic ",
            "WOOCOMMERCE_CONSUMER_KEY",
            None,
            "Basic auth: consumer key and secret. Base URL: https://<store>/wp-json/wc/v3",
        ),
        "WOOCOMMERCE_CONSUMER_SECRET",
    ),
    app(
        "elevenlabs",
        "ElevenLabs",
        "media",
        "api_key_header",
        "xi-api-key",
        "",
        "ELEVENLABS_API_KEY",
        Some("https://api.elevenlabs.io/v1"),
        "",
    ),
    app(
        "apify",
        "Apify",
        "media",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "APIFY_TOKEN",
        Some("https://api.apify.com/v2"),
        "",
    ),
    app(
        "openai",
        "OpenAI",
        "ai",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "OPENAI_API_KEY",
        Some("https://api.openai.com/v1"),
        "",
    ),
    app(
        "anthropic",
        "Anthropic",
        "ai",
        "api_key_header",
        "x-api-key",
        "",
        "ANTHROPIC_API_KEY",
        Some("https://api.anthropic.com/v1"),
        "Also send an anthropic-version header.",
    ),
    app(
        "google-gemini",
        "Google Gemini",
        "ai",
        "api_key_header",
        "x-goog-api-key",
        "",
        "GEMINI_API_KEY",
        Some("https://generativelanguage.googleapis.com/v1beta"),
        "",
    ),
    app(
        "openrouter",
        "OpenRouter",
        "ai",
        "bearer_token",
        "Authorization",
        "Bearer ",
        "OPENROUTER_API_KEY",
        Some("https://openrouter.ai/api/v1"),
        "",
    ),
    app(
        "ollama",
        "Ollama (local)",
        "ai",
        "connection_env",
        "",
        "",
        "OLLAMA_HOST",
        Some("http://localhost:11434"),
        "No key needed: register it as a model provider (standard or abliterated).",
    ),
];

pub fn mcp_preset(id: &str) -> Option<&'static McpPreset> {
    MCP_PRESETS.iter().find(|preset| preset.id == id)
}

pub fn credential_template(id: &str) -> Option<&'static CredentialTemplate> {
    CREDENTIAL_TEMPLATES
        .iter()
        .find(|template| template.id == id)
}

/// Lower-case id made of letters, digits and dashes (max 64 bytes).
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() { "item".into() } else { out }
}

// ---------------------------------------------------------------------------
// YAML subset
// ---------------------------------------------------------------------------

fn yaml_scalar(raw: &str) -> Value {
    yaml_scalar_at(raw, 0)
}

/// Flow sequences are read a few levels deep; what is nested further stays text.
fn yaml_scalar_at(raw: &str, depth: usize) -> Value {
    let text = raw.trim();
    if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        return Value::String(text[1..text.len() - 1].to_owned());
    }
    if depth < 8 && text.starts_with('[') && text.ends_with(']') {
        let inner = text[1..text.len() - 1].trim();
        if inner.is_empty() {
            return json!([]);
        }
        return Value::Array(
            inner
                .split(',')
                .map(|item| yaml_scalar_at(item, depth + 1))
                .collect(),
        );
    }
    match text {
        "" | "~" | "null" => Value::Null,
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "{}" => json!({}),
        _ => text
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| text.parse::<f64>().map(Value::from))
            .unwrap_or_else(|_| Value::String(text.to_owned())),
    }
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let bytes = line.as_bytes();
    for (index, byte) in bytes.iter().enumerate() {
        match (quote, *byte) {
            (None, b'"' | b'\'') => quote = Some(*byte),
            (Some(open), close) if open == close => quote = None,
            (None, b'#') if index == 0 || bytes[index - 1] == b' ' => return &line[..index],
            _ => {}
        }
    }
    line
}

/// Splits `key: value` at the first colon that ends a key.
fn split_key(text: &str) -> Option<(&str, &str)> {
    if text.starts_with('"') || text.starts_with('\'') {
        let quote = text.as_bytes()[0] as char;
        let end = text[1..].find(quote)? + 1;
        let rest = text[end + 1..].trim_start();
        return rest
            .strip_prefix(':')
            .map(|value| (&text[1..end], value.trim()));
    }
    let mut search = 0;
    while let Some(found) = text[search..].find(':') {
        let at = search + found;
        let after = &text[at + 1..];
        if after.is_empty() || after.starts_with(' ') {
            return Some((text[..at].trim(), after.trim()));
        }
        search = at + 1;
    }
    None
}

const MAX_YAML_BLOCK_DEPTH: usize = 64;

fn yaml_block_depth(depth: usize) -> Result<()> {
    if depth >= MAX_YAML_BLOCK_DEPTH {
        return Err(Error::Invalid(
            "unsupported YAML: block nesting too deep".into(),
        ));
    }
    Ok(())
}

fn reject_yaml_indirection(text: &str) -> Result<()> {
    if text.starts_with('&') || text.starts_with('*') {
        return Err(Error::Invalid(
            "unsupported YAML: anchors and aliases".into(),
        ));
    }
    Ok(())
}

struct Yaml<'a> {
    lines: Vec<(usize, &'a str)>,
    at: usize,
}

impl Yaml<'_> {
    fn block(&mut self, indent: usize, depth: usize) -> Result<Value> {
        yaml_block_depth(depth)?;
        let Some(&(found, text)) = self.lines.get(self.at) else {
            return Ok(Value::Null);
        };
        if found < indent {
            return Ok(Value::Null);
        }
        if text.starts_with("- ") || text == "-" {
            self.sequence(found, depth)
        } else {
            self.mapping(found, depth)
        }
    }

    fn sequence(&mut self, indent: usize, depth: usize) -> Result<Value> {
        let mut items = Vec::new();
        while let Some(&(found, text)) = self.lines.get(self.at) {
            if found != indent || !(text.starts_with("- ") || text == "-") {
                break;
            }
            let rest = text[1..].trim_start();
            reject_yaml_indirection(rest)?;
            if rest.is_empty() {
                self.at += 1;
                items.push(self.block(indent + 1, depth + 1)?);
            } else if split_key(rest).is_some() && !rest.starts_with('[') {
                // `- key: value` starts an inline mapping indented past the dash.
                let inner = indent + (text.len() - rest.len());
                self.lines[self.at] = (inner, rest);
                items.push(self.mapping(inner, depth + 1)?);
            } else {
                self.at += 1;
                items.push(yaml_scalar(rest));
            }
        }
        Ok(Value::Array(items))
    }

    fn mapping(&mut self, indent: usize, depth: usize) -> Result<Value> {
        // Inline sequence mappings can enter here directly, without block().
        yaml_block_depth(depth)?;
        let mut map = Map::new();
        while let Some(&(found, text)) = self.lines.get(self.at) {
            if found != indent {
                break;
            }
            reject_yaml_indirection(text)?;
            let (key, value) = split_key(text)
                .ok_or_else(|| Error::Invalid("unsupported YAML: expected `key: value`".into()))?;
            reject_yaml_indirection(value)?;
            // A duplicate key must never silently replace an endpoint,
            // server URL, authentication scheme, or other imported value.
            // Do not include the raw key in the error (it may contain secrets).
            if map.contains_key(key) {
                return Err(Error::Invalid(
                    "unsupported YAML: duplicate mapping key".into(),
                ));
            }
            self.at += 1;
            let parsed = if value == "|" || value == ">" || value == "|-" || value == ">-" {
                let mut parts = Vec::new();
                while let Some(&(deeper, line)) = self.lines.get(self.at) {
                    if deeper <= indent {
                        break;
                    }
                    parts.push(line);
                    self.at += 1;
                }
                Value::String(parts.join(if value.starts_with('|') { "\n" } else { " " }))
            } else if value.is_empty() {
                match self.lines.get(self.at) {
                    Some(&(deeper, next))
                        if deeper > indent
                            || (deeper == indent && (next.starts_with("- ") || next == "-")) =>
                    {
                        self.block(deeper, depth + 1)?
                    }
                    _ => Value::Null,
                }
            } else {
                yaml_scalar(value)
            };
            map.insert(key.to_owned(), parsed);
        }
        Ok(Value::Object(map))
    }
}

/// Parses the block-style YAML that API specs are written in. Anchors, tags
/// and nested flow collections are not supported.
pub fn parse_yaml(text: &str) -> Result<Value> {
    if text.contains('\t') && text.lines().any(|line| line.starts_with('\t')) {
        return Err(Error::Invalid("unsupported YAML: tab indentation".into()));
    }
    let lines: Vec<(usize, &str)> = text
        .lines()
        .map(strip_comment)
        .filter(|line| !line.trim().is_empty() && line.trim() != "---")
        .map(|line| (line.len() - line.trim_start().len(), line.trim()))
        .collect();
    let mut parser = Yaml { lines, at: 0 };
    let value = parser.block(0, 0)?;
    if parser.at != parser.lines.len() {
        return Err(Error::Invalid("unsupported YAML structure".into()));
    }
    Ok(value)
}

// Deserialize before any conversion to Value can discard duplicate keys.
const DUPLICATE_JSON_KEY: &str = "duplicate JSON object key";

struct UniqueJson(Value);

impl<'de> Deserialize<'de> for UniqueJson {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct UniqueVisitor;
        impl<'de> Visitor<'de> for UniqueVisitor {
            type Value = UniqueJson;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("JSON with unique object keys")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::from(value)))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::from(value)))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::from(value)))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::from(value)))
            }

            fn visit_str<E: de::Error>(self, value: &str) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::from(value)))
            }

            fn visit_unit<E: de::Error>(self) -> std::result::Result<UniqueJson, E> {
                Ok(UniqueJson(Value::Null))
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<UniqueJson, A::Error> {
                let mut values = Vec::new();
                while let Some(UniqueJson(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(UniqueJson(Value::Array(values)))
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut object: A,
            ) -> std::result::Result<UniqueJson, A::Error> {
                let mut values = Map::new();
                while let Some(key) = object.next_key::<String>()? {
                    if values.contains_key(&key) {
                        return Err(de::Error::custom(DUPLICATE_JSON_KEY));
                    }
                    let UniqueJson(value) = object.next_value()?;
                    values.insert(key, value);
                }
                Ok(UniqueJson(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(UniqueVisitor)
    }
}

/// Parse the original JSON, refusing ambiguous keys even within arrays.
/// Do not echo user-provided names or parser diagnostics.
pub fn parse_unique_json(text: &str) -> Result<Value> {
    serde_json::from_str::<UniqueJson>(text)
        .map(|value| value.0)
        .map_err(|error| {
            Error::Invalid(
                if error.to_string().starts_with(DUPLICATE_JSON_KEY) {
                    DUPLICATE_JSON_KEY
                } else {
                    "invalid JSON document"
                }
                .into(),
            )
        })
}

/// Keep the converter's existing object input and also accept the unparsed
/// export from the Studio, so duplicate keys survive until validation.
pub fn decode_n8n_source(source: &Value) -> Result<std::borrow::Cow<'_, Value>> {
    use std::borrow::Cow;
    match source {
        Value::Object(_) => Ok(Cow::Borrowed(source)),
        Value::String(text) => {
            let decoded = parse_unique_json(text)?;
            if !decoded.is_object() {
                return Err(Error::Invalid("n8n export must be a JSON object".into()));
            }
            Ok(Cow::Owned(decoded))
        }
        _ => Err(Error::Invalid("n8n export must be a JSON object".into())),
    }
}

/// Decodes a spec given as JSON text, YAML text, or an already parsed object.
pub fn decode_spec(spec: &Value) -> Result<Value> {
    match spec {
        Value::Object(_) => Ok(spec.clone()),
        Value::String(text) if text.len() <= MAX_SPEC_BYTES => {
            if text.trim_start().starts_with('{') {
                parse_unique_json(text)
            } else {
                parse_yaml(text)
            }
        }
        _ => Err(Error::Invalid(
            "spec must be a JSON object or JSON/YAML text up to 1 MiB".into(),
        )),
    }
}

// ---------------------------------------------------------------------------
// Spec import
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ImportedPackage {
    pub id: String,
    pub name: String,
    /// `openapi3`, `swagger2`, or `postman`.
    pub source: String,
    pub base_url: String,
    pub auth: Value,
    pub operations: Vec<Value>,
    pub skipped: Vec<String>,
}

fn template_path(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        match rest[start..].find('}') {
            Some(end) => {
                let name = rest[start + 1..start + end].trim_matches(|c| c == '{' || c == '}');
                out.push_str(&format!("{{{{input.{name}}}}}"));
                rest = &rest[start + end + 1..];
                rest = rest.trim_start_matches('}');
            }
            None => {
                rest = &rest[start..];
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

fn deref<'a>(root: &'a Value, value: &'a Value) -> &'a Value {
    let mut current = value;
    for _ in 0..8 {
        let Some(pointer) = current.get("$ref").and_then(Value::as_str) else {
            break;
        };
        let Some(found) = pointer
            .strip_prefix('#')
            .and_then(|path| root.pointer(path))
        else {
            break;
        };
        current = found;
    }
    current
}

/// A ready-to-drop `http` node for one API operation.
#[allow(clippy::too_many_arguments)]
fn http_operation(
    package: &str,
    index: usize,
    method: &str,
    base_url: &str,
    path: &str,
    name: &str,
    summary: &str,
    params: Vec<Value>,
    body_fields: Vec<String>,
) -> Value {
    let mut query = Map::new();
    let mut headers = Map::new();
    for param in &params {
        let (Some(name), Some(location)) = (
            param.get("name").and_then(Value::as_str),
            param.get("in").and_then(Value::as_str),
        ) else {
            continue;
        };
        let required = param.get("required").and_then(Value::as_bool) == Some(true);
        let token = json!(format!("{{{{input.{name}}}}}"));
        if location == "query" && required && valid_id(&name.replace('.', "_")) {
            query.insert(name.to_owned(), token);
        } else if location == "header" && required && !name.eq_ignore_ascii_case("authorization") {
            headers.insert(name.to_owned(), token);
        }
    }
    let mut http = json!({
        "method": method.to_ascii_uppercase(),
        "url": format!("{}{}", base_url.trim_end_matches('/'), template_path(path)),
        "timeout_ms": 15_000,
    });
    if !query.is_empty() {
        http["query_params"] = Value::Object(query);
    }
    if !headers.is_empty() {
        http["headers"] = Value::Object(headers);
    }
    if !body_fields.is_empty() && method != "get" && method != "delete" {
        http["body_json"] = Value::Object(
            body_fields
                .iter()
                .map(|field| (field.clone(), json!(format!("{{{{input.{field}}}}}"))))
                .collect(),
        );
    }
    let operation_id = format!("{}-{}", slug(name), index);
    json!({
        "id": operation_id,
        "name": name,
        "summary": summary,
        "method": method.to_ascii_uppercase(),
        "path": path,
        "parameters": params,
        "body_fields": body_fields,
        "node": { "kind": "http", "http": http },
        "action_id": format!("api:{package}:{operation_id}"),
    })
}

fn openapi_operations(
    root: &Value,
    package: &str,
    base_url: &str,
    skipped: &mut Vec<String>,
) -> Vec<Value> {
    let mut operations = Vec::new();
    let Some(paths) = root.get("paths").and_then(Value::as_object) else {
        return operations;
    };
    for (path, item) in paths {
        let item = deref(root, item);
        let shared = item.get("parameters").and_then(Value::as_array);
        let Some(methods) = item.as_object() else {
            continue;
        };
        for (method, operation) in methods {
            let method = method.to_ascii_lowercase();
            if !HTTP_METHODS.contains(&method.as_str()) {
                if matches!(method.as_str(), "head" | "options" | "trace") {
                    skipped.push(format!(
                        "{} {path}: method not supported",
                        method.to_uppercase()
                    ));
                }
                continue;
            }
            if operations.len() >= MAX_OPERATIONS {
                skipped.push(format!(
                    "{} {path}: over the 400-operation limit",
                    method.to_uppercase()
                ));
                continue;
            }
            let mut params = Vec::new();
            let mut body_fields = Vec::new();
            let listed = shared.into_iter().flatten().chain(
                operation
                    .get("parameters")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            );
            for param in listed {
                let param = deref(root, param);
                if param.get("in").and_then(Value::as_str) == Some("body") {
                    // Swagger 2 body parameter.
                    body_fields.extend(schema_fields(root, param.get("schema")));
                    continue;
                }
                params.push(json!({
                    "name": param.get("name").cloned().unwrap_or(Value::Null),
                    "in": param.get("in").cloned().unwrap_or(Value::Null),
                    "required": param.get("required").and_then(Value::as_bool).unwrap_or(false)
                        || param.get("in").and_then(Value::as_str) == Some("path"),
                    "description": prose(param.get("description").and_then(Value::as_str), skipped),
                }));
            }
            if let Some(body) = operation.get("requestBody") {
                let schema = deref(root, body).pointer("/content/application~1json/schema");
                body_fields.extend(schema_fields(root, schema));
            }
            let name = operation
                .get("operationId")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{method} {path}"));
            let summary = prose(
                operation
                    .get("summary")
                    .or_else(|| operation.get("description"))
                    .and_then(Value::as_str),
                skipped,
            )
            .chars()
            .take(240)
            .collect::<String>();
            operations.push(http_operation(
                package,
                operations.len() + 1,
                &method,
                base_url,
                path,
                &name,
                &summary,
                params,
                body_fields,
            ));
        }
    }
    operations
}

fn schema_fields(root: &Value, schema: Option<&Value>) -> Vec<String> {
    schema
        .map(|schema| deref(root, schema))
        .and_then(|schema| schema.get("properties"))
        .and_then(Value::as_object)
        .map(|properties| {
            properties
                .keys()
                .filter(|key| valid_id(key))
                .take(32)
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

fn openapi_auth(root: &Value) -> Value {
    let schemes = root
        .pointer("/components/securitySchemes")
        .or_else(|| root.get("securityDefinitions"))
        .and_then(Value::as_object);
    let Some((name, scheme)) = schemes.and_then(|schemes| schemes.iter().next()) else {
        return json!({ "type": "none" });
    };
    let kind = scheme.get("type").and_then(Value::as_str).unwrap_or("");
    let style = scheme.get("scheme").and_then(Value::as_str).unwrap_or("");
    let env = format!(
        "{}_API_KEY",
        slug(name).replace('-', "_").to_ascii_uppercase()
    );
    match (kind, style) {
        ("http", "basic") | ("basic", _) => {
            json!({ "type": "basic_auth", "scheme": name, "env_var_name": env })
        }
        ("http", _) => {
            json!({ "type": "bearer_token", "scheme": name, "header_name": "Authorization", "prefix": "Bearer ", "env_var_name": env })
        }
        ("apiKey", _) => json!({
            "type": "api_key_header", "scheme": name,
            "header_name": scheme.get("name").cloned().unwrap_or(json!("X-API-Key")),
            "in": scheme.get("in").cloned().unwrap_or(json!("header")), "env_var_name": env }),
        ("oauth2", _) => {
            let flow = scheme
                .pointer("/flows/authorizationCode")
                .or_else(|| scheme.pointer("/flows/clientCredentials"))
                .unwrap_or(scheme);
            json!({
                "type": "oauth2", "scheme": name,
                "authorize_url": flow.get("authorizationUrl").cloned().unwrap_or(Value::Null),
                "token_url": flow.get("tokenUrl").cloned().unwrap_or(Value::Null),
                "scopes": flow.get("scopes").and_then(Value::as_object)
                    .map(|scopes| scopes.keys().cloned().collect::<Vec<_>>().join(" ")).unwrap_or_default(),
            })
        }
        _ => json!({ "type": "none" }),
    }
}

fn postman_url(url: &Value) -> String {
    let raw = match url {
        Value::String(text) => text.clone(),
        other => other
            .get("raw")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    };
    // Postman `{{var}}` and `:param` become `{name}`, which `template_path`
    // turns into workflow input placeholders.
    let mut out = String::new();
    let mut rest = raw.split('?').next().unwrap_or("");
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        match rest[start..].find("}}") {
            Some(end) => {
                out.push_str(&format!("{{{}}}", rest[start + 2..start + end].trim()));
                rest = &rest[start + end + 2..];
            }
            None => break,
        }
    }
    out.push_str(rest);
    out.split('/')
        .map(|part| match part.strip_prefix(':') {
            Some(name) if valid_id(name) => format!("{{{name}}}"),
            _ => part.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn postman_operations(
    items: &[Value],
    package: &str,
    prefix: &str,
    operations: &mut Vec<Value>,
    skipped: &mut Vec<String>,
) {
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("request");
        let label = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix} / {name}")
        };
        if let Some(children) = item.get("item").and_then(Value::as_array) {
            postman_operations(children, package, &label, operations, skipped);
            continue;
        }
        let Some(request) = item.get("request") else {
            continue;
        };
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .to_ascii_lowercase();
        if !HTTP_METHODS.contains(&method.as_str()) || operations.len() >= MAX_OPERATIONS {
            skipped.push(format!("{label}: method not supported or over the limit"));
            continue;
        }
        let url = postman_url(request.get("url").unwrap_or(&Value::Null));
        if url.is_empty() {
            skipped.push(format!("{label}: request has no URL"));
            continue;
        }
        let params: Vec<Value> = request
            .pointer("/url/query")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|query| query.get("disabled").and_then(Value::as_bool) != Some(true))
            .map(|query| json!({ "name": query.get("key").cloned().unwrap_or(Value::Null), "in": "query", "required": true }))
            .collect();
        let body_fields = request
            .pointer("/body/raw")
            .and_then(Value::as_str)
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|body| {
                body.as_object().map(|map| {
                    map.keys()
                        .filter(|key| valid_id(key))
                        .take(32)
                        .cloned()
                        .collect()
                })
            })
            .unwrap_or_default();
        let index = operations.len() + 1;
        operations.push(http_operation(
            package,
            index,
            &method,
            "",
            &url,
            &label,
            "",
            params,
            body_fields,
        ));
    }
}

/// A description from a spec, or nothing when it reads as a credential.
/// API documents explain their sign-in in prose ("send `Authorization:
/// Bearer <token>`"), which cannot be told from a real key: the sentence is
/// left out and said so, where it used to refuse the whole import.
fn prose(text: Option<&str>, skipped: &mut Vec<String>) -> String {
    let text = text.unwrap_or("");
    if contains_secret_material(text) {
        let note = "a description that reads as a credential was left out";
        if !skipped.iter().any(|known| known == note) {
            skipped.push(note.to_owned());
        }
        return String::new();
    }
    text.to_owned()
}

/// The address operations are sent to. A spec may give its server as a path
/// (`/api/v3`) or not at all: then the address comes from `origin`, which is
/// where the spec was downloaded from or the `base_url` sent with it.
fn absolute_base(base: &str, origin: Option<&str>) -> Result<String> {
    let base = base.trim();
    if base.starts_with("https://") || base.starts_with("http://") {
        return Ok(base.to_owned());
    }
    if !base.is_empty() && !base.starts_with('/') {
        return Err(Error::Invalid(format!(
            "the spec's server address `{base}` is not an http(s) address"
        )));
    }
    let Some(origin) = origin.map(str::trim).filter(|origin| !origin.is_empty()) else {
        return Err(Error::Invalid(if base.is_empty() {
            "the spec names no server: send `base_url` with the API's address".into()
        } else {
            format!(
                "the spec's server address is relative (`{base}`): send `base_url` with the API's address"
            )
        }));
    };
    let Some((scheme, rest)) = origin.split_once("://") else {
        return Err(Error::Invalid(
            "`base_url` must be an http(s) address".into(),
        ));
    };
    if !matches!(scheme, "http" | "https") {
        return Err(Error::Invalid(
            "`base_url` must be an http(s) address".into(),
        ));
    }
    if base.is_empty() {
        return Ok(origin.trim_end_matches('/').to_owned());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    Ok(format!("{scheme}://{authority}{base}"))
}

use crate::workflow_http::url_holds_credentials as holds_credentials;

/// Turns an OpenAPI 3 / Swagger 2 document or a Postman collection into a
/// package of ready-to-use `http` node operations.
pub fn import_spec(
    name: Option<&str>,
    spec: &Value,
    origin: Option<&str>,
) -> Result<ImportedPackage> {
    let root = decode_spec(spec)?;
    let mut skipped = Vec::new();
    let title = |fallback: &str| {
        name.map(str::to_owned)
            .or_else(|| {
                root.pointer("/info/title")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| {
                root.pointer("/info/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| fallback.to_owned())
    };
    let (source, name, base_url, auth, operations) = if root.get("openapi").is_some() {
        let name = title("Imported API");
        let id = slug(&name);
        let base = absolute_base(
            root.pointer("/servers/0/url")
                .and_then(Value::as_str)
                .unwrap_or(""),
            origin,
        )?;
        let operations = openapi_operations(&root, &id, &base, &mut skipped);
        ("openapi3", name, base, openapi_auth(&root), operations)
    } else if root.get("swagger").is_some() {
        let name = title("Imported API");
        let id = slug(&name);
        let scheme = root
            .pointer("/schemes/0")
            .and_then(Value::as_str)
            .unwrap_or("https");
        let host = root.get("host").and_then(Value::as_str).unwrap_or("");
        let base_path = root.get("basePath").and_then(Value::as_str).unwrap_or("");
        let base = if host.is_empty() {
            absolute_base(base_path, origin)?
        } else {
            format!("{scheme}://{host}{base_path}")
        };
        let operations = openapi_operations(&root, &id, &base, &mut skipped);
        ("swagger2", name, base, openapi_auth(&root), operations)
    } else if root
        .pointer("/info/schema")
        .and_then(Value::as_str)
        .is_some_and(|schema| schema.contains("postman"))
        || (root.get("item").is_some() && root.get("info").is_some())
    {
        let name = title("Imported collection");
        let id = slug(&name);
        let mut operations = Vec::new();
        let items = root
            .get("item")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        postman_operations(&items, &id, "", &mut operations, &mut skipped);
        (
            "postman",
            name,
            String::new(),
            json!({ "type": "none" }),
            operations,
        )
    } else {
        return Err(Error::Invalid(
            "spec is not OpenAPI 3, Swagger 2, or a Postman collection".into(),
        ));
    };
    if !valid_text(&name, 120, false) {
        return Err(Error::Invalid("invalid package name".into()));
    }
    if operations.is_empty() {
        return Err(Error::Invalid("spec has no importable operations".into()));
    }
    let package = ImportedPackage {
        id: slug(&name),
        name,
        source: source.into(),
        base_url,
        auth,
        operations,
        skipped,
    };
    // A password written into an address would be stored with the package.
    if holds_credentials(&package.base_url)
        || package.operations.iter().any(|operation| {
            operation
                .pointer("/node/http/url")
                .and_then(Value::as_str)
                .is_some_and(holds_credentials)
        })
    {
        return Err(Error::Invalid(
            "the spec's addresses hold a user name or password: remove them and use a credential profile".into(),
        ));
    }
    if contains_secret_material(&serde_json::to_string(&package.operations).unwrap_or_default()) {
        return Err(Error::Invalid(
            "spec contains secret material; remove example credentials and retry".into(),
        ));
    }
    Ok(package)
}

/// Downloads a spec document (up to 1 MiB) through the HTTP helper and its
/// SSRF policy. Loopback hosts need `REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT=1`.
pub async fn fetch_spec(url: &str) -> Result<Value> {
    fetch_document_with_mode(url, "spec", MAX_SPEC_BYTES, true).await
}

/// Downloads one document named by its user (`what` says which, in the
/// refusals) with a GET through the HTTP helper: no credential is sent, the
/// host policy is checked here and again by the helper at every redirect,
/// and an answer larger than `max_bytes` is refused rather than cut.
pub async fn fetch_document(url: &str, what: &str, max_bytes: usize) -> Result<Value> {
    fetch_document_with_mode(url, what, max_bytes, false).await
}

async fn fetch_document_with_mode(
    url: &str,
    what: &str,
    max_bytes: usize,
    document_text: bool,
) -> Result<Value> {
    use tokio::io::AsyncWriteExt;
    let allow_private = std::env::var("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT").as_deref() == Ok("1");
    if !valid_text(url, 2_048, false) || url.contains('@') || contains_secret_material(url) {
        return Err(Error::Invalid(format!("invalid {what} URL")));
    }
    crate::workflow_http::enforce_host_policy(url, allow_private)?;
    let request = json!({
        "method": "GET", "url": url, "headers": { "Accept": "application/json, application/yaml, */*" },
        "timeout_ms": 20_000, "allow_private_hosts": allow_private, "max_response": max_bytes,
        "document_text": document_text,
    });
    let failed =
        |message: &str| Error::Invalid(format!("could not download the {what}: {message}"));
    let mut child = tokio::process::Command::new("/usr/bin/python3")
        .args(["-I", "-u"])
        .arg(crate::workflow_http::helper_path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| failed("helper did not start"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| failed("helper did not start"))?;
    stdin
        .write_all(request.to_string().as_bytes())
        .await
        .map_err(|_| failed("helper did not start"))?;
    drop(stdin);
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| failed("timed out"))?
        .map_err(|_| failed("helper failed"))?;
    let reply: Value =
        serde_json::from_slice(&output.stdout).map_err(|_| failed("invalid reply"))?;
    if reply.get("ok") != Some(&json!(true)) {
        let status = reply.get("status").and_then(Value::as_u64);
        return Err(failed(&match status {
            Some(status) => format!("HTTP {status}"),
            None => reply["error"]
                .as_str()
                .unwrap_or("request failed")
                .chars()
                .take(120)
                .collect(),
        }));
    }
    if reply.get("truncated") == Some(&json!(true)) {
        return Err(failed("the answer exceeds the size limit"));
    }
    Ok(reply["body_json_or_text"].clone())
}

// ---------------------------------------------------------------------------
// Plugins
// ---------------------------------------------------------------------------

/// Validates a declarative plugin manifest and returns its normalised form.
pub fn validate_manifest(manifest: &Value) -> Result<Value> {
    let invalid = |message: &str| Error::Invalid(format!("plugin manifest: {message}"));
    let encoded = manifest.to_string();
    if encoded.len() > MAX_MANIFEST_BYTES {
        return Err(invalid("larger than 128 KiB"));
    }
    if contains_secret_material(&encoded) {
        return Err(invalid(
            "contains secret material; reference env variable names instead",
        ));
    }
    if manifest.get("manifest_version").and_then(Value::as_u64) != Some(1) {
        return Err(invalid("manifest_version must be 1"));
    }
    let text = |name: &str, limit: usize| {
        manifest
            .get(name)
            .and_then(Value::as_str)
            .filter(|value| valid_text(value, limit, false))
            .ok_or_else(|| invalid(&format!("`{name}` is required")))
    };
    let id = text("id", 64)?;
    if !valid_id(id) {
        return Err(invalid("`id` must use letters, digits, - or _"));
    }
    let name = text("name", 120)?;
    let version = text("version", 32)?;
    if let Some(credential) = manifest.get("credential") {
        let env = credential
            .get("env_var_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !valid_env_name(env) {
            return Err(invalid(
                "credential.env_var_name must be an environment variable name",
            ));
        }
    }
    let operations = manifest
        .get("operations")
        .and_then(Value::as_array)
        .filter(|operations| !operations.is_empty() && operations.len() <= 128)
        .ok_or_else(|| invalid("`operations` must list 1 to 128 operations"))?;
    let mut seen = std::collections::BTreeSet::new();
    let mut normalised = Vec::new();
    for operation in operations {
        let op_id = operation
            .get("id")
            .and_then(Value::as_str)
            .filter(|value| valid_id(value))
            .ok_or_else(|| invalid("every operation needs a valid `id`"))?;
        if !seen.insert(op_id) {
            return Err(invalid("operation ids must be unique"));
        }
        let kind = operation.get("type").and_then(Value::as_str).unwrap_or("");
        let node = match kind {
            "http" => {
                let binding: crate::workflow_http::HttpBinding =
                    serde_json::from_value(operation.get("http").cloned().unwrap_or(Value::Null))
                        .map_err(|_| {
                        invalid(&format!("operation `{op_id}` has an invalid http block"))
                    })?;
                binding.validate()?;
                json!({ "kind": "http", "http": operation["http"] })
            }
            "mcp" => {
                let binding: crate::mcp_connectors::McpToolBinding =
                    serde_json::from_value(operation.get("mcp").cloned().unwrap_or(Value::Null))
                        .map_err(|_| {
                            invalid(&format!("operation `{op_id}` has an invalid mcp block"))
                        })?;
                binding.validate()?;
                json!({ "kind": "mcp_tool", "mcp_tool": operation["mcp"] })
            }
            "script" => {
                let binding: crate::workflow_code::CodeBinding =
                    serde_json::from_value(operation.get("script").cloned().unwrap_or(Value::Null))
                        .map_err(|_| {
                            invalid(&format!("operation `{op_id}` has an invalid script block"))
                        })?;
                binding.validate()?;
                json!({ "kind": "code", "code": operation["script"] })
            }
            "wasm" => return Err(invalid("WASM adapters are not supported by this build")),
            _ => return Err(invalid("operation type must be http, mcp, or script")),
        };
        normalised.push(json!({
            "id": op_id,
            "name": operation.get("name").and_then(Value::as_str).unwrap_or(op_id),
            "description": operation.get("description").and_then(Value::as_str).unwrap_or(""),
            "type": kind,
            "node": node,
            "action_id": format!("plugin:{id}:{op_id}"),
        }));
    }
    Ok(json!({
        "manifest_version": 1,
        "id": id,
        "name": name,
        "version": version,
        "description": manifest.get("description").and_then(Value::as_str).unwrap_or(""),
        "credential": manifest.get("credential").cloned().unwrap_or(Value::Null),
        "operations": normalised,
    }))
}

// ---------------------------------------------------------------------------
// n8n conversion
// ---------------------------------------------------------------------------

pub use crate::n8n_convert::convert_n8n;
pub use crate::n8n_convert::{Models as N8nModels, convert_n8n_with};

// ---------------------------------------------------------------------------
// Store
// ---------------------------------------------------------------------------

impl SqliteStore {
    /// Replaces the tools discovered for a connector (`tools/list` result).
    pub fn save_connector_tools(
        &mut self,
        connector_id: &str,
        tools: &[Value],
        now: i64,
    ) -> Result<usize> {
        self.mcp_connector(connector_id)?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM mcp_connector_tools WHERE connector_id=?1",
            [connector_id],
        )?;
        let mut saved = 0;
        for tool in tools.iter().take(128) {
            let Some(name) = tool
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| valid_text(name, 64, false))
            else {
                continue;
            };
            let description: String = tool
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(400)
                .collect();
            let schema = tool
                .get("input_schema")
                .cloned()
                .unwrap_or(json!({}))
                .to_string();
            tx.execute(
                "INSERT OR REPLACE INTO mcp_connector_tools(connector_id,name,description,input_schema,discovered_ms)
                 VALUES (?1,?2,?3,?4,?5)",
                params![connector_id, name, description, if schema.len() > 8_192 { "{}".into() } else { schema }, now],
            )?;
            saved += 1;
        }
        tx.commit()?;
        Ok(saved)
    }

    pub fn save_integration_package(&mut self, package: &ImportedPackage, now: i64) -> Result<()> {
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM integration_packages WHERE id<>?1",
            [&package.id],
            |row| row.get(0),
        )?;
        if count >= MAX_PACKAGES {
            return Err(Error::Capacity);
        }
        self.connection.execute(
            "INSERT INTO integration_packages(id,name,source,base_url,auth,operations,created_ms,updated_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?7)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,source=excluded.source,base_url=excluded.base_url,
                auth=excluded.auth,operations=excluded.operations,updated_ms=excluded.updated_ms",
            params![package.id, package.name, package.source, package.base_url, package.auth.to_string(),
                    Value::Array(package.operations.clone()).to_string(), now],
        )?;
        Ok(())
    }

    pub fn list_integration_packages(&self, with_operations: bool) -> Result<Vec<Value>> {
        let mut statement = self.connection.prepare(
            "SELECT id,name,source,base_url,auth,operations,updated_ms FROM integration_packages ORDER BY name,id")?;
        let rows = statement.query_map([], |row| {
            let auth: String = row.get(4)?;
            let operations: String = row.get(5)?;
            let operations: Value = serde_json::from_str(&operations).unwrap_or(json!([]));
            let mut package = json!({
                "id": row.get::<_, String>(0)?, "name": row.get::<_, String>(1)?,
                "source": row.get::<_, String>(2)?, "base_url": row.get::<_, String>(3)?,
                "auth": serde_json::from_str::<Value>(&auth).unwrap_or(Value::Null),
                "operation_count": operations.as_array().map(Vec::len).unwrap_or(0),
                "updated_at": row.get::<_, i64>(6)?,
            });
            if with_operations {
                package["operations"] = operations;
            }
            Ok(package)
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_integration_package(&mut self, id: &str) -> Result<()> {
        match self
            .connection
            .execute("DELETE FROM integration_packages WHERE id=?1", [id])?
        {
            1 => Ok(()),
            _ => Err(Error::NotFound),
        }
    }

    pub fn install_plugin(&mut self, manifest: &Value, now: i64) -> Result<Value> {
        let manifest = validate_manifest(manifest)?;
        let id = manifest["id"].as_str().unwrap_or_default().to_owned();
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM integration_plugins WHERE id<>?1",
            [&id],
            |row| row.get(0),
        )?;
        if count >= MAX_PLUGINS {
            return Err(Error::Capacity);
        }
        self.connection.execute(
            "INSERT INTO integration_plugins(id,name,version,manifest,enabled,installed_ms,updated_ms)
             VALUES (?1,?2,?3,?4,1,?5,?5)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name,version=excluded.version,
                manifest=excluded.manifest,updated_ms=excluded.updated_ms",
            params![id, manifest["name"].as_str(), manifest["version"].as_str(), manifest.to_string(), now],
        )?;
        self.plugin(&id)
    }

    pub fn plugin(&self, id: &str) -> Result<Value> {
        self.connection
            .query_row(
                "SELECT manifest,enabled,installed_ms,updated_ms FROM integration_plugins WHERE id=?1",
                [id],
                read_plugin,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn list_plugins(&self) -> Result<Vec<Value>> {
        let mut statement = self.connection.prepare(
            "SELECT manifest,enabled,installed_ms,updated_ms FROM integration_plugins ORDER BY name,id")?;
        let rows = statement.query_map([], read_plugin)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_plugin_enabled(&mut self, id: &str, enabled: bool, now: i64) -> Result<Value> {
        let changed = self.connection.execute(
            "UPDATE integration_plugins SET enabled=?2,updated_ms=?3 WHERE id=?1",
            params![id, i64::from(enabled), now],
        )?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        self.plugin(id)
    }

    pub fn remove_plugin(&mut self, id: &str) -> Result<()> {
        match self
            .connection
            .execute("DELETE FROM integration_plugins WHERE id=?1", [id])?
        {
            1 => Ok(()),
            _ => Err(Error::NotFound),
        }
    }

    /// Every integration action as a ready node config for the canvas drawer:
    /// discovered MCP tools, imported API operations, and enabled plugin operations.
    pub fn integration_actions(&self) -> Result<Vec<Value>> {
        let mut actions = Vec::new();
        {
            let mut statement = self.connection.prepare(
                "SELECT t.connector_id,c.name,t.name,t.description FROM mcp_connector_tools t
                 JOIN mcp_connectors c ON c.id=t.connector_id WHERE c.enabled=1 ORDER BY c.name,t.name")?;
            let rows = statement.query_map([], |row| {
                let (connector, label, tool, description): (String, String, String, String) =
                    (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
                Ok(json!({
                    "id": format!("mcp:{connector}:{tool}"), "group": label, "source": "mcp",
                    "label": tool, "description": description,
                    "node": { "kind": "mcp_tool", "mcp_tool": { "connector_id": connector, "tool_name": tool } },
                }))
            })?;
            actions.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
        }
        for package in self.list_integration_packages(true)? {
            for operation in package["operations"].as_array().into_iter().flatten() {
                actions.push(json!({
                    "id": operation["action_id"], "group": package["name"], "source": "api",
                    "label": operation["name"], "description": operation["summary"], "node": operation["node"],
                }));
            }
        }
        for plugin in self.list_plugins()? {
            if plugin["enabled"] != json!(true) {
                continue;
            }
            for operation in plugin["operations"].as_array().into_iter().flatten() {
                actions.push(json!({
                    "id": operation["action_id"], "group": plugin["name"], "source": "plugin",
                    "label": operation["name"], "description": operation["description"], "node": operation["node"],
                }));
            }
        }
        Ok(actions)
    }
}

fn read_plugin(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let manifest: String = row.get(0)?;
    let mut plugin: Value = serde_json::from_str(&manifest).unwrap_or(json!({}));
    plugin["enabled"] = json!(row.get::<_, i64>(1)? == 1);
    plugin["installed_at"] = json!(row.get::<_, i64>(2)?);
    plugin["updated_at"] = json!(row.get::<_, i64>(3)?);
    Ok(plugin)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PETSTORE_YAML: &str = r#"
openapi: 3.0.3
info:
  title: Pet Store   # demo
  version: "1.0"
servers:
  - url: https://pets.example.com/v1
components:
  securitySchemes:
    petKey:
      type: apiKey
      in: header
      name: X-Pet-Key
  schemas:
    NewPet:
      type: object
      required: [name]
      properties:
        name:
          type: string
        tag:
          type: string
paths:
  /pets:
    get:
      operationId: listPets
      summary: List all pets
      parameters:
        - name: limit
          in: query
          required: true
        - name: cursor
          in: query
    post:
      operationId: createPet
      requestBody:
        content:
          application/json:
            schema:
              $ref: '#/components/schemas/NewPet'
  /pets/{petId}:
    parameters:
      - name: petId
        in: path
        required: true
    delete:
      operationId: deletePet
    head:
      operationId: probePet
"#;

    #[test]
    fn yaml_subset_parses_api_specs() {
        let value = parse_yaml(PETSTORE_YAML).unwrap();
        assert_eq!(value["info"]["title"], json!("Pet Store"));
        assert_eq!(value["info"]["version"], json!("1.0"));
        assert_eq!(
            value["servers"][0]["url"],
            json!("https://pets.example.com/v1")
        );
        assert_eq!(
            value["components"]["schemas"]["NewPet"]["required"],
            json!(["name"])
        );
        assert_eq!(
            value["paths"]["/pets"]["get"]["parameters"][1]["name"],
            json!("cursor")
        );
        for unsupported in [
            "a: &anchor\n  b: 1\nc: *anchor",
            "&x a: 1",
            "a: *alias",
            "items:\n  - &anchor value",
            "items:\n  - *alias",
        ] {
            assert!(parse_yaml(unsupported).is_err(), "{unsupported}");
        }
        assert_eq!(
            parse_yaml("text: |\n  one\n  two\nn: 3").unwrap(),
            json!({"text": "one\ntwo", "n": 3})
        );
    }

    #[test]
    fn yaml_block_text_keeps_markers_and_nesting_is_bounded() {
        let value = parse_yaml(
            "text: |\n  * literal\n  & text\nfold: >\n  * bullet\n  & detail\nquoted: \"*alias\"",
        )
        .unwrap();
        assert_eq!(
            value,
            json!({"text": "* literal\n& text", "fold": "* bullet & detail", "quoted": "*alias"})
        );
        let nested: String = (0..MAX_YAML_BLOCK_DEPTH + 2)
            .map(|depth| format!("{}child:\n", "  ".repeat(depth)))
            .collect();
        assert!(
            parse_yaml(&nested)
                .unwrap_err()
                .to_string()
                .contains("nesting")
        );
    }

    #[test]
    fn yaml_duplicate_mapping_keys_are_refused_without_echoing_the_key() {
        for spec in [
            "url: first\nurl: second",
            "url: first\n\"url\": second",
            "'url': first\nurl: second",
            "paths:\n  /items:\n    get: first\n    get: second",
            "servers:\n  - url: first\n    url: second",
            "private-label: first\nprivate-label: second",
        ] {
            let error = parse_yaml(spec).unwrap_err().to_string();
            assert!(error.contains("duplicate mapping key"), "{error}");
            assert!(!error.contains("private-label"), "{error}");
        }
        let separate = parse_yaml(
            "left:\n  url: first\nright:\n  url: second\nservers:\n  - url: third\n  - url: fourth\ntext: |\n  url: fifth\n  url: sixth",
        )
        .unwrap();
        assert_eq!(separate["left"]["url"], json!("first"));
        assert_eq!(separate["right"]["url"], json!("second"));
        assert_eq!(separate["servers"][1]["url"], json!("fourth"));
        assert_eq!(separate["text"], json!("url: fifth\nurl: sixth"));
    }

    #[test]
    fn json_duplicate_keys_are_refused_before_they_are_discarded() {
        for text in [
            r#"{"url":"first","url":"second"}"#,
            r#"{"servers":[{"url":"first","\u0075rl":"second"}]}"#,
            r#"{"nested":{"private-label":null,"private-label":false}}"#,
        ] {
            let error = parse_unique_json(text).unwrap_err().to_string();
            assert!(error.contains(DUPLICATE_JSON_KEY), "{error}");
            assert!(!error.contains("private-label"), "{error}");
            assert!(decode_spec(&json!(text)).is_err());
        }
        let text =
            r#"{"left":{"url":"one"},"right":{"url":"two"},"values":[null,true,-4,4,1.5,"text"]}"#;
        let expected: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parse_unique_json(text).unwrap(), expected);
        assert_eq!(decode_spec(&json!(text)).unwrap(), expected);
        assert!(parse_unique_json(r#"{"x":1} {"y":2}"#).is_err());
    }

    #[test]
    fn n8n_export_text_is_checked_before_conversion() {
        let valid = json!({"name": "test", "nodes": [], "connections": {}});
        assert_eq!(decode_n8n_source(&valid).unwrap().as_ref(), &valid);
        let text = json!(valid.to_string());
        assert_eq!(decode_n8n_source(&text).unwrap().as_ref(), &valid);
        let duplicate = json!(r#"{"nodes":[{"name":"one","name":"two"}]}"#);
        assert!(decode_n8n_source(&duplicate).is_err());
        assert!(decode_n8n_source(&json!("[]")).is_err());
    }

    #[test]
    fn openapi_yaml_becomes_http_node_operations() {
        let package = import_spec(None, &json!(PETSTORE_YAML), None).unwrap();
        assert_eq!(
            (package.id.as_str(), package.source.as_str()),
            ("pet-store", "openapi3")
        );
        assert_eq!(package.auth["type"], json!("api_key_header"));
        assert_eq!(package.auth["header_name"], json!("X-Pet-Key"));
        assert_eq!(package.operations.len(), 3);
        assert_eq!(
            package.skipped,
            vec!["HEAD /pets/{petId}: method not supported"]
        );
        let by = |name: &str| {
            package
                .operations
                .iter()
                .find(|op| op["name"] == json!(name))
                .unwrap()
        };
        let list = by("listPets");
        assert_eq!(
            list["node"]["http"]["url"],
            json!("https://pets.example.com/v1/pets")
        );
        assert_eq!(
            list["node"]["http"]["query_params"],
            json!({"limit": "{{input.limit}}"})
        );
        let create = by("createPet");
        assert_eq!(
            create["node"]["http"]["body_json"],
            json!({"name": "{{input.name}}", "tag": "{{input.tag}}"})
        );
        let delete = by("deletePet");
        assert_eq!(
            delete["node"]["http"]["url"],
            json!("https://pets.example.com/v1/pets/{{input.petId}}")
        );
        assert_eq!(delete["node"]["http"]["method"], json!("DELETE"));
        for operation in &package.operations {
            let binding: crate::workflow_http::HttpBinding =
                serde_json::from_value(operation["node"]["http"].clone()).unwrap();
            binding.validate().unwrap();
        }
    }

    #[test]
    fn swagger_and_postman_are_imported_and_unknown_specs_refused() {
        let swagger = json!({"swagger": "2.0", "info": {"title": "Legacy"}, "host": "api.legacy.test",
            "basePath": "/v2", "schemes": ["https"], "securityDefinitions": {"basic": {"type": "basic"}},
            "paths": {"/orders": {"post": {"operationId": "createOrder", "parameters": [
                {"in": "body", "name": "body", "schema": {"properties": {"sku": {}, "qty": {}}}}]}}}});
        let package = import_spec(Some("Legacy API"), &swagger, None).unwrap();
        assert_eq!(
            (package.source.as_str(), package.auth["type"].as_str()),
            ("swagger2", Some("basic_auth"))
        );
        assert_eq!(
            package.operations[0]["node"]["http"]["url"],
            json!("https://api.legacy.test/v2/orders")
        );
        assert_eq!(package.operations[0]["body_fields"], json!(["qty", "sku"]));

        let postman = json!({"info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [{"name": "Orders", "item": [{"name": "Get order", "request": {"method": "GET",
                "url": {"raw": "{{baseUrl}}/orders/:orderId?expand=items", "query": [{"key": "expand", "value": "items"}]}}}]}]});
        let package = import_spec(None, &postman, None).unwrap();
        assert_eq!(package.source, "postman");
        assert_eq!(package.operations[0]["name"], json!("Orders / Get order"));
        assert_eq!(
            package.operations[0]["node"]["http"]["url"],
            json!("{{input.baseUrl}}/orders/{{input.orderId}}")
        );
        assert_eq!(
            package.operations[0]["node"]["http"]["query_params"],
            json!({"expand": "{{input.expand}}"})
        );

        assert!(import_spec(None, &json!({"hello": "world"}), None).is_err());
        assert!(import_spec(None, &json!({"openapi": "3.0.0", "paths": {}}), None).is_err());
    }

    #[test]
    fn plugin_manifests_are_validated() {
        let manifest = json!({"manifest_version": 1, "id": "weather", "name": "Weather", "version": "1.0.0",
            "credential": {"env_var_name": "WEATHER_API_KEY"},
            "operations": [
                {"id": "forecast", "name": "Forecast", "type": "http",
                 "http": {"method": "GET", "url": "https://api.weather.test/forecast", "query_params": {"city": "{{input.city}}"}}},
                {"id": "search", "type": "mcp", "mcp": {"connector_id": "files", "tool_name": "search"}},
                {"id": "shape", "type": "script", "script": {"script": "result = {'ok': True}"}}]});
        let normalised = validate_manifest(&manifest).unwrap();
        assert_eq!(
            normalised["operations"][0]["action_id"],
            json!("plugin:weather:forecast")
        );
        assert_eq!(
            normalised["operations"][1]["node"]["kind"],
            json!("mcp_tool")
        );
        assert_eq!(normalised["operations"][2]["node"]["kind"], json!("code"));

        let broken = |edit: fn(&mut Value)| {
            let mut copy = manifest.clone();
            edit(&mut copy);
            validate_manifest(&copy).is_err()
        };
        assert!(broken(|m| m["manifest_version"] = json!(2)));
        assert!(broken(|m| m["id"] = json!("bad id")));
        assert!(broken(|m| m["operations"][0]["type"] = json!("wasm")));
        assert!(broken(|m| m["operations"][1]["id"] = json!("forecast")));
        assert!(broken(
            |m| m["credential"]["env_var_name"] = json!("not an env")
        ));
        assert!(broken(
            |m| m["operations"][0]["http"]["headers"] =
                json!({"Authorization": "Bearer sk-abcdefghijklmnopqrstuvwxyz123456"})
        ));
        assert!(broken(|m| m["operations"] = json!([])));
    }

    #[test]
    fn catalogs_cover_the_requested_apps_without_secrets() {
        for id in [
            "gmail",
            "google-drive",
            "google-sheets",
            "google-calendar",
            "notion",
            "slack",
            "github",
            "linear",
            "jira",
            "trello",
            "stripe",
            "hubspot",
            "postgres",
            "mysql",
            "supabase",
            "aws-s3",
            "airtable",
        ] {
            assert!(mcp_preset(id).is_some(), "{id}");
        }
        for id in [
            "whatsapp-evolution",
            "telegram",
            "discord",
            "chatwoot",
            "twilio",
            "sendgrid",
            "clickup",
            "todoist",
            "mongodb",
            "redis",
            "pipedrive",
            "woocommerce",
            "elevenlabs",
            "apify",
            "openai",
            "anthropic",
            "google-gemini",
            "openrouter",
            "ollama",
        ] {
            assert!(credential_template(id).is_some(), "{id}");
        }
        for template in CREDENTIAL_TEMPLATES {
            assert!(valid_env_name(template.env_var_name), "{}", template.id);
            assert!(valid_id(template.id));
        }
        assert!(
            MCP_PRESETS
                .iter()
                .all(|preset| valid_id(preset.id) && preset.api_key_env.is_none_or(valid_env_name))
        );
        assert_eq!(slug("Pet Store (v2)!"), "pet-store-v2");
    }

    #[test]
    fn deeply_nested_flow_sequences_do_not_recurse_without_bound() {
        let nested = format!("{}{}", "[".repeat(200_000), "]".repeat(200_000));
        assert!(yaml_scalar(&nested).is_array());
        assert_eq!(yaml_scalar("[a, [b, c]]")[0], json!("a"));
        assert_eq!(yaml_scalar("[1, 2]"), json!([1, 2]));
    }

    #[test]
    fn a_spec_with_a_relative_or_missing_server_takes_its_address_from_the_origin() {
        let spec = |server: Option<&str>| {
            let mut value = json!({"openapi": "3.0.0", "info": {"title": "Relative"},
                "paths": {"/pets": {"get": {"operationId": "listPets",
                    "summary": "Send `Authorization: Bearer <token>` to list pets"}}}});
            if let Some(server) = server {
                value["servers"] = json!([{ "url": server }]);
            }
            value
        };
        let url = |package: &ImportedPackage| {
            package.operations[0]["node"]["http"]["url"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let relative = import_spec(
            None,
            &spec(Some("/api/v3")),
            Some("https://pets.example/docs/x"),
        )
        .unwrap();
        assert_eq!(url(&relative), "https://pets.example/api/v3/pets");
        let missing = import_spec(None, &spec(None), Some("https://pets.example/v2/")).unwrap();
        assert_eq!(url(&missing), "https://pets.example/v2/pets");
        // Without an origin the reason says what to send, in place of operations that cannot run.
        let refused = import_spec(None, &spec(Some("/api/v3")), None)
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("relative") && refused.contains("base_url"),
            "{refused}"
        );
        assert!(import_spec(None, &spec(None), None).is_err());
        assert!(
            import_spec(
                None,
                &spec(Some("{scheme}://x")),
                Some("https://pets.example")
            )
            .is_err()
        );
        // The sentence about the sign-in is left out; the import is not refused for it.
        assert_eq!(relative.operations[0]["summary"], "");
        assert!(
            relative
                .skipped
                .iter()
                .any(|note| note.contains("reads as a credential"))
        );
        // A password in an address is refused.
        let refused = import_spec(None, &spec(Some("https://user:pw@pets.example")), None)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("user name or password"), "{refused}");
    }
}
