//! Two-way channel gateways. A gateway receives messages from Telegram,
//! Slack, WhatsApp (Evolution API) or a Discord relay on a verified webhook,
//! starts its workflow with the message as input, and sends the workflow's
//! reply back to the same chat. Bot tokens and verification secrets are
//! referenced by environment variable name only.
use crate::credential_profiles::CredentialAuthSpec;
use crate::model::{Error, Payload, Result, RunView, StartRun, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::ports::ExecutionQueue;
use crate::sqlite::SqliteStore;
use crate::workflow_http::{HttpMethod, PreparedHttp};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub(crate) const SCHEMA_VERSION: i64 = 56;
const _: () = assert!(SCHEMA_VERSION > crate::integrations_hub::SCHEMA_VERSION);
/// Lets gateways call loopback API hosts (local Evolution API, tests).
pub const LOCAL_ENV: &str = "REDDINGTON_ALLOW_LOCAL_CHANNELS";
pub const MAX_INBOUND_BYTES: usize = 262_144;
const MAX_GATEWAYS: i64 = 64;
const MAX_TEXT: usize = 4_000;
const SLACK_SKEW_S: i64 = 300;
const SELECT: &str =
    "SELECT id,workspace_id,name,channel,workflow_id,token_env,secret_env,base_url,
    instance,reply_mode,reply_field,enabled,created_ms,updated_ms FROM channel_gateways";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS channel_gateways (
            id TEXT PRIMARY KEY,
            workspace_id TEXT NOT NULL,
            name TEXT NOT NULL,
            channel TEXT NOT NULL CHECK(channel IN ('telegram','slack','discord','whatsapp')),
            workflow_id TEXT NOT NULL,
            token_env TEXT NOT NULL,
            secret_env TEXT NOT NULL,
            base_url TEXT,
            instance TEXT,
            reply_mode TEXT NOT NULL CHECK(reply_mode IN ('auto','none')),
            reply_field TEXT NOT NULL,
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS channel_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            gateway_id TEXT NOT NULL,
            direction TEXT NOT NULL CHECK(direction IN ('in','out')),
            peer TEXT NOT NULL,
            sender TEXT NOT NULL DEFAULT '',
            thread TEXT,
            text TEXT NOT NULL,
            external_id TEXT,
            run_id INTEGER,
            status TEXT NOT NULL CHECK(status IN ('received','replied','no_reply','failed','sent','ignored')),
            detail TEXT NOT NULL DEFAULT '',
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS channel_messages_external
            ON channel_messages(gateway_id,direction,external_id) WHERE external_id IS NOT NULL;
        CREATE INDEX IF NOT EXISTS channel_messages_pending
            ON channel_messages(status,id) WHERE direction='in' AND status='received';
        CREATE TABLE IF NOT EXISTS channel_routine_deliveries (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            gateway_id TEXT NOT NULL,
            peer TEXT NOT NULL,
            profile TEXT NOT NULL,
            routine_key TEXT,
            cursor INTEGER NOT NULL,
            retry_after_ms INTEGER NOT NULL DEFAULT 0,
            created_ms INTEGER NOT NULL
        );
        PRAGMA user_version=56;",
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChannelGateway {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub channel: String,
    pub workflow_id: String,
    pub token_env: String,
    pub secret_env: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    pub reply_mode: String,
    pub reply_field: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayDraft {
    pub id: String,
    pub name: String,
    pub channel: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The workflow started for each inbound message.
    #[serde(default)]
    pub workflow_id: Option<String>,
    /// Alternative to `workflow_id`: reply with this agent profile.
    #[serde(default)]
    pub agent_profile_id: Option<String>,
    pub token_env: String,
    pub secret_env: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub instance: Option<String>,
    #[serde(default)]
    pub reply_mode: Option<String>,
    #[serde(default)]
    pub reply_field: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChannelMessage {
    pub id: i64,
    pub gateway_id: String,
    pub direction: String,
    pub peer: String,
    pub sender: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    pub status: String,
    pub detail: String,
    pub created_at: i64,
}

/// What an inbound webhook body means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inbound {
    Message {
        peer: String,
        sender: String,
        text: String,
        external_id: Option<String>,
        thread: Option<String>,
    },
    /// Slack's endpoint verification handshake.
    Challenge(String),
    Ignored(&'static str),
}

pub fn local_allowed() -> bool {
    std::env::var(LOCAL_ENV).as_deref() == Ok("1")
}

pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0_u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn same(left: &str, right: &str) -> bool {
    bool::from(left.as_bytes().ct_eq(right.as_bytes()))
}

/// Checks that an inbound request really comes from the channel. `header`
/// looks a request header up by lower-case name.
pub fn verify(
    channel: &str,
    secret: &str,
    header: &dyn Fn(&str) -> Option<String>,
    body: &[u8],
    now_s: i64,
) -> bool {
    if secret.is_empty() {
        return false;
    }
    match channel {
        "telegram" => {
            header("x-telegram-bot-api-secret-token").is_some_and(|sent| same(&sent, secret))
        }
        "slack" => {
            let (Some(timestamp), Some(signature)) = (
                header("x-slack-request-timestamp"),
                header("x-slack-signature"),
            ) else {
                return false;
            };
            let Ok(sent_s) = timestamp.parse::<i64>() else {
                return false;
            };
            if (now_s - sent_s).abs() > SLACK_SKEW_S {
                return false;
            }
            let mut signed = format!("v0:{timestamp}:").into_bytes();
            signed.extend_from_slice(body);
            same(
                &signature,
                &format!("v0={}", hex(&hmac_sha256(secret.as_bytes(), &signed))),
            )
        }
        _ => header("x-reddington-channel-secret")
            .or_else(|| {
                header("authorization")
                    .and_then(|value| value.strip_prefix("Bearer ").map(str::to_owned))
            })
            .is_some_and(|sent| same(&sent, secret)),
    }
}

fn clip(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

fn scalar(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.chars().take(128).collect()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Extracts the chat, sender and text from a channel's webhook payload.
pub fn parse_inbound(channel: &str, body: &Value) -> Inbound {
    let message = |peer: Option<String>,
                   sender: Option<String>,
                   text: Option<&str>,
                   external: Option<String>,
                   thread: Option<String>| {
        match (peer, text.map(str::trim).filter(|text| !text.is_empty())) {
            (Some(peer), Some(text)) => Inbound::Message {
                peer,
                sender: sender.unwrap_or_default(),
                text: clip(text),
                external_id: external,
                thread,
            },
            _ => Inbound::Ignored("no text message"),
        }
    };
    match channel {
        "telegram" => {
            let Some(update) = body.get("message").or_else(|| body.get("channel_post")) else {
                return Inbound::Ignored("not a message update");
            };
            if update.pointer("/from/is_bot").and_then(Value::as_bool) == Some(true) {
                return Inbound::Ignored("sent by a bot");
            }
            message(
                scalar(update.pointer("/chat/id")),
                scalar(update.pointer("/from/username"))
                    .or_else(|| scalar(update.pointer("/from/id"))),
                update.get("text").and_then(Value::as_str),
                scalar(body.get("update_id")),
                None,
            )
        }
        "slack" => {
            if body.get("type").and_then(Value::as_str) == Some("url_verification") {
                return match body.get("challenge").and_then(Value::as_str) {
                    Some(challenge) if challenge.len() <= 256 => {
                        Inbound::Challenge(challenge.to_owned())
                    }
                    _ => Inbound::Ignored("invalid challenge"),
                };
            }
            let Some(event) = body.get("event") else {
                return Inbound::Ignored("not an event callback");
            };
            let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
            if !matches!(kind, "message" | "app_mention") {
                return Inbound::Ignored("unsupported event type");
            }
            if event.get("bot_id").is_some() || event.get("subtype").is_some() {
                return Inbound::Ignored("bot or system message");
            }
            // A mention in a channel arrives twice, as `message` and as
            // `app_mention`, under two event ids: the message's own identity
            // (channel and timestamp) is what tells them, and Slack's
            // retries, apart from a new message.
            let own = match (scalar(event.get("channel")), scalar(event.get("ts"))) {
                (Some(channel), Some(ts)) => Some(format!("{channel}:{ts}")),
                _ => None,
            };
            message(
                scalar(event.get("channel")),
                scalar(event.get("user")),
                event.get("text").and_then(Value::as_str),
                own.or_else(|| scalar(body.get("event_id"))),
                scalar(event.get("thread_ts")).or_else(|| scalar(event.get("ts"))),
            )
        }
        "whatsapp" => {
            let event = body.get("event").and_then(Value::as_str).unwrap_or("");
            if !event.eq_ignore_ascii_case("messages.upsert")
                && !event.eq_ignore_ascii_case("messages_upsert")
            {
                return Inbound::Ignored("unsupported event type");
            }
            let Some(data) = body.get("data") else {
                return Inbound::Ignored("no message data");
            };
            if data.pointer("/key/fromMe").and_then(Value::as_bool) == Some(true) {
                return Inbound::Ignored("sent by this account");
            }
            message(
                scalar(data.pointer("/key/remoteJid")),
                scalar(data.get("pushName")),
                data.pointer("/message/conversation")
                    .or_else(|| data.pointer("/message/extendedTextMessage/text"))
                    .and_then(Value::as_str),
                scalar(data.pointer("/key/id")),
                None,
            )
        }
        _ => {
            if body.pointer("/author/bot").and_then(Value::as_bool) == Some(true) {
                return Inbound::Ignored("sent by a bot");
            }
            message(
                scalar(body.get("channel_id")),
                scalar(body.pointer("/author/username"))
                    .or_else(|| scalar(body.pointer("/author/id"))),
                body.get("content").and_then(Value::as_str),
                scalar(body.get("id")),
                None,
            )
        }
    }
}

/// A chat id is used in request paths and bodies, so its shape is checked.
fn check_peer(channel: &str, peer: &str) -> Result<()> {
    let bad = peer.is_empty()
        || peer.len() > 128
        || peer
            .chars()
            .any(|ch| ch.is_control() || "/?#\\ ".contains(ch))
        || (channel == "discord" && !peer.bytes().all(|byte| byte.is_ascii_digit()));
    if bad {
        return Err(Error::Invalid("channel send: invalid chat id".into()));
    }
    Ok(())
}

/// Builds the outbound request for a reply. The bot token is read from its
/// environment variable when the helper runs (or, for Telegram, placed in the
/// request URL, which is never stored or logged).
pub fn outbound(
    gateway: &ChannelGateway,
    peer: &str,
    text: &str,
    thread: Option<&str>,
) -> Result<PreparedHttp> {
    let invalid = |message: &str| Error::Invalid(format!("channel send: {message}"));
    check_peer(&gateway.channel, peer)?;
    let text: String = text
        .chars()
        .take(if gateway.channel == "discord" {
            2_000
        } else {
            MAX_TEXT
        })
        .collect();
    if text.trim().is_empty() {
        return Err(invalid("empty message"));
    }
    let base = |default: &str| {
        gateway
            .base_url
            .as_deref()
            .unwrap_or(default)
            .trim_end_matches('/')
            .to_owned()
    };
    let header = |name: &str, prefix: &str| CredentialAuthSpec {
        kind: "api_key_header".into(),
        header_name: name.into(),
        prefix: prefix.into(),
        env_var_name: gateway.token_env.clone(),
        secondary_env_var_name: None,
    };
    let (url, body, auth) = match gateway.channel.as_str() {
        "telegram" => {
            let token = std::env::var(&gateway.token_env)
                .ok()
                .filter(|token| !token.is_empty() && !token.contains(['/', '?', '#', ' ']))
                .ok_or_else(|| invalid("bot token environment variable is not configured"))?;
            (
                format!(
                    "{}/bot{token}/sendMessage",
                    base("https://api.telegram.org")
                ),
                json!({ "chat_id": peer, "text": text }),
                None,
            )
        }
        "slack" => {
            let mut body = json!({ "channel": peer, "text": text });
            if let Some(thread) = thread {
                body["thread_ts"] = json!(thread);
            }
            (
                format!("{}/chat.postMessage", base("https://slack.com/api")),
                body,
                Some(header("Authorization", "Bearer ")),
            )
        }
        "discord" => (
            format!(
                "{}/channels/{peer}/messages",
                base("https://discord.com/api/v10")
            ),
            json!({ "content": text }),
            Some(header("Authorization", "Bot ")),
        ),
        _ => {
            let root = gateway
                .base_url
                .as_deref()
                .ok_or_else(|| invalid("WhatsApp gateways need the Evolution API base_url"))?;
            let instance = gateway
                .instance
                .as_deref()
                .ok_or_else(|| invalid("WhatsApp gateways need the Evolution instance name"))?;
            let number = peer.split('@').next().unwrap_or(peer);
            (
                format!("{}/message/sendText/{instance}", root.trim_end_matches('/')),
                json!({ "number": number, "text": text }),
                Some(header("apikey", "")),
            )
        }
    };
    let allow_private = local_allowed();
    crate::workflow_http::enforce_host_policy(&url, allow_private).map_err(|_| {
        invalid(
            "the channel API host is private; set REDDINGTON_ALLOW_LOCAL_CHANNELS=1 to allow it",
        )
    })?;
    Ok(PreparedHttp {
        method: HttpMethod::Post,
        url,
        headers: Default::default(),
        body: Some(body.to_string()),
        parts: Vec::new(),
        response_file: None,
        auth_env_var: None,
        credential_auth: auth,
        timeout_ms: 15_000,
        allow_private_hosts: allow_private,
    })
}

/// Sends a message through the gateway. Errors carry a short reason only.
pub async fn send(
    gateway: &ChannelGateway,
    peer: &str,
    text: &str,
    thread: Option<&str>,
) -> std::result::Result<(), String> {
    let prepared = outbound(gateway, peer, text, thread).map_err(|error| error.to_string())?;
    let response = crate::workflow_http::dispatch(&prepared)
        .await
        .map_err(|_| {
            "the channel API could not be reached or the token is not configured".to_owned()
        })?;
    if !response.ok {
        return Err(format!("the channel API answered HTTP {}", response.status));
    }
    // Slack answers 200 with ok=false on API errors.
    if gateway.channel == "slack" && response.body_json_or_text.get("ok") == Some(&json!(false)) {
        let code: String = response.body_json_or_text["error"]
            .as_str()
            .unwrap_or("error")
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
            .take(60)
            .collect();
        return Err(format!("Slack refused the message ({code})"));
    }
    Ok(())
}

/// Picks the reply text out of a finished run: `reply_field` on a leaf node.
pub fn reply_text(run: &RunView, field: &str) -> Option<String> {
    run.output
        .values()
        .find_map(|payload| match payload.get(field) {
            Some(Value::String(text)) if !text.trim().is_empty() => Some(clip(text)),
            Some(Value::Null) | None | Some(Value::String(_)) => None,
            Some(other) => Some(clip(&other.to_string())),
        })
}

fn read_gateway(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelGateway> {
    Ok(ChannelGateway {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        channel: row.get(3)?,
        workflow_id: row.get(4)?,
        token_env: row.get(5)?,
        secret_env: row.get(6)?,
        base_url: row.get(7)?,
        instance: row.get(8)?,
        reply_mode: row.get(9)?,
        reply_field: row.get(10)?,
        enabled: row.get::<_, i64>(11)? == 1,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
    })
}

fn read_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChannelMessage> {
    Ok(ChannelMessage {
        id: row.get(0)?,
        gateway_id: row.get(1)?,
        direction: row.get(2)?,
        peer: row.get(3)?,
        sender: row.get(4)?,
        thread: row.get(5)?,
        text: row.get(6)?,
        run_id: row.get(7)?,
        status: row.get(8)?,
        detail: row.get(9)?,
        created_at: row.get(10)?,
    })
}

const MESSAGE_COLUMNS: &str =
    "id,gateway_id,direction,peer,sender,thread,text,run_id,status,detail,created_ms";

/// A routine inbox item waiting to be forwarded to a channel.
#[derive(Clone, Debug)]
pub struct RoutineForward {
    pub rule_id: i64,
    pub gateway: ChannelGateway,
    pub peer: String,
    pub inbox_id: i64,
    pub text: String,
}

impl SqliteStore {
    pub fn create_channel_gateway(
        &mut self,
        draft: GatewayDraft,
        now: i64,
    ) -> Result<ChannelGateway> {
        if !valid_id(&draft.id) || !valid_text(&draft.name, 120, false) {
            return Err(Error::Invalid("invalid gateway id or name".into()));
        }
        if !matches!(
            draft.channel.as_str(),
            "telegram" | "slack" | "discord" | "whatsapp"
        ) {
            return Err(Error::Invalid(
                "channel must be telegram, slack, discord, or whatsapp".into(),
            ));
        }
        for (name, what) in [
            (&draft.token_env, "token_env"),
            (&draft.secret_env, "secret_env"),
        ] {
            if !valid_env_name(name) {
                return Err(Error::Invalid(format!(
                    "{what} must be an environment variable name, not a secret value"
                )));
            }
        }
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let base_url = match draft
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
        {
            None => None,
            Some(url) => {
                if !valid_text(url, 512, false)
                    || !(url.starts_with("https://") || url.starts_with("http://"))
                    || url.contains('@')
                    || contains_secret_material(url)
                {
                    return Err(Error::Invalid(
                        "base_url must be an http(s) URL without credentials".into(),
                    ));
                }
                crate::workflow_http::enforce_host_policy(url, local_allowed())?;
                Some(url.to_owned())
            }
        };
        let instance = draft
            .instance
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if instance.is_some_and(|value| !valid_id(value)) {
            return Err(Error::Invalid("invalid instance name".into()));
        }
        if draft.channel == "whatsapp" && (base_url.is_none() || instance.is_none()) {
            return Err(Error::Invalid(
                "WhatsApp gateways need the Evolution API base_url and instance".into(),
            ));
        }
        let reply_mode = draft.reply_mode.as_deref().unwrap_or("auto");
        if !matches!(reply_mode, "auto" | "none") {
            return Err(Error::Invalid("reply_mode must be auto or none".into()));
        }
        let reply_field = draft.reply_field.as_deref().unwrap_or("reply");
        if !valid_id(reply_field) {
            return Err(Error::Invalid("invalid reply_field".into()));
        }
        let count: i64 =
            self.connection
                .query_row("SELECT COUNT(*) FROM channel_gateways", [], |row| {
                    row.get(0)
                })?;
        if count >= MAX_GATEWAYS {
            return Err(Error::Capacity);
        }
        if self.find_channel_gateway(&draft.id)?.is_some() {
            return Err(Error::Conflict(
                "a channel gateway already uses this id".into(),
            ));
        }
        let workflow_id = match (
            draft.workflow_id.as_deref(),
            draft.agent_profile_id.as_deref(),
        ) {
            (Some(workflow), None) => {
                crate::ports::WorkflowStore::revision(self, workflow, None)?;
                workflow.to_owned()
            }
            (None, Some(profile)) => {
                self.publish_channel_agent_workflow(&draft.id, &draft.name, profile, &workspace_id)?
            }
            _ => {
                return Err(Error::Invalid(
                    "send exactly one of workflow_id or agent_profile_id".into(),
                ));
            }
        };
        self.connection.execute(
            "INSERT INTO channel_gateways(id,workspace_id,name,channel,workflow_id,token_env,secret_env,base_url,
                instance,reply_mode,reply_field,enabled,created_ms,updated_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,?12,?12)",
            params![draft.id, workspace_id, draft.name.trim(), draft.channel, workflow_id, draft.token_env,
                    draft.secret_env, base_url, instance, reply_mode, reply_field, now],
        )?;
        self.channel_gateway(&draft.id)
    }

    /// Publishes the two-node workflow that lets an agent profile answer a channel.
    fn publish_channel_agent_workflow(
        &mut self,
        gateway: &str,
        name: &str,
        profile: &str,
        workspace: &str,
    ) -> Result<String> {
        if !valid_id(profile) {
            return Err(Error::Invalid("invalid agent_profile_id".into()));
        }
        let id: String = format!("channel-{gateway}").chars().take(64).collect();
        let workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": id, "name": format!("{} (channel agent)", name.trim()).chars().take(120).collect::<String>(),
            "permission_mode": "auto",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "answer", "kind": "agent", "agent": {
                    "profile_id": profile, "prompt": "{{input.text}}", "output_field": "reply"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "answer", "to_port": "main"}]
        }))
        .map_err(|_| Error::Invalid("could not build the channel agent workflow".into()))?;
        let revision = crate::ports::WorkflowStore::publish(
            self,
            crate::model::Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            },
        )?;
        if revision.revision == 1 {
            self.assign_workflow_workspace(&id, workspace)?;
        }
        Ok(id)
    }

    pub fn channel_gateway(&self, id: &str) -> Result<ChannelGateway> {
        self.find_channel_gateway(id)?.ok_or(Error::NotFound)
    }

    fn find_channel_gateway(&self, id: &str) -> Result<Option<ChannelGateway>> {
        Ok(self
            .connection
            .query_row(&format!("{SELECT} WHERE id=?1"), [id], read_gateway)
            .optional()?)
    }

    pub fn list_channel_gateways(&self) -> Result<Vec<ChannelGateway>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} ORDER BY name,id"))?;
        let rows = statement.query_map([], read_gateway)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn set_channel_gateway_enabled(
        &mut self,
        id: &str,
        enabled: bool,
        now: i64,
    ) -> Result<ChannelGateway> {
        let changed = self.connection.execute(
            "UPDATE channel_gateways SET enabled=?2,updated_ms=?3 WHERE id=?1",
            params![id, i64::from(enabled), now],
        )?;
        if changed != 1 {
            return Err(Error::NotFound);
        }
        self.channel_gateway(id)
    }

    pub fn delete_channel_gateway(&mut self, id: &str) -> Result<()> {
        if self
            .connection
            .execute("DELETE FROM channel_gateways WHERE id=?1", [id])?
            != 1
        {
            return Err(Error::NotFound);
        }
        self.connection
            .execute("DELETE FROM channel_messages WHERE gateway_id=?1", [id])?;
        self.connection.execute(
            "DELETE FROM channel_routine_deliveries WHERE gateway_id=?1",
            [id],
        )?;
        Ok(())
    }

    /// Records an inbound message and starts the gateway's workflow with it.
    /// A webhook retry of the same message returns the first run.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_channel_message(
        &mut self,
        gateway: &ChannelGateway,
        peer: &str,
        sender: &str,
        text: &str,
        external_id: Option<&str>,
        thread: Option<&str>,
        now: i64,
    ) -> Result<(ChannelMessage, bool)> {
        if let Some(external) = external_id
            && let Some(existing) = self
                .connection
                .query_row(
                    &format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE gateway_id=?1 AND direction='in' AND external_id=?2"),
                    params![gateway.id, external],
                    read_message,
                )
                .optional()?
        {
            return Ok((existing, true));
        }
        if contains_secret_material(text) {
            let id = self.insert_channel_message(
                &gateway.id,
                "in",
                peer,
                sender,
                thread,
                "[withheld: looked like a secret]",
                external_id,
                None,
                "ignored",
                "message looked like secret material",
                now,
            )?;
            return Ok((self.channel_message(id)?, false));
        }
        let input: Payload = serde_json::from_value(json!({
            "channel": gateway.channel, "gateway_id": gateway.id, "chat_id": peer,
            "user": sender, "text": text, "thread_id": thread, "message_id": external_id,
        }))
        .map_err(|_| Error::Invalid("invalid channel message".into()))?;
        let receipt = self.submit(
            StartRun {
                stop_after: None,
                workflow_id: gateway.workflow_id.clone(),
                revision: None,
                input,
                idempotency_key: None,
            },
            now,
        )?;
        let id = self.insert_channel_message(
            &gateway.id,
            "in",
            peer,
            sender,
            thread,
            text,
            external_id,
            Some(receipt.run_id),
            "received",
            "",
            now,
        )?;
        Ok((self.channel_message(id)?, false))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_channel_message(
        &mut self,
        gateway_id: &str,
        direction: &str,
        peer: &str,
        sender: &str,
        thread: Option<&str>,
        text: &str,
        external_id: Option<&str>,
        run_id: Option<i64>,
        status: &str,
        detail: &str,
        now: i64,
    ) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO channel_messages(gateway_id,direction,peer,sender,thread,text,external_id,run_id,status,detail,created_ms,updated_ms)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?11)",
            params![gateway_id, direction, peer, sender, thread, clip(text), external_id, run_id, status,
                    detail.chars().take(200).collect::<String>(), now],
        )?;
        // Keep the log bounded per gateway.
        self.connection.execute(
            "DELETE FROM channel_messages WHERE gateway_id=?1 AND status<>'received' AND id NOT IN
                (SELECT id FROM channel_messages WHERE gateway_id=?1 ORDER BY id DESC LIMIT 500)",
            [gateway_id],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    pub fn channel_message(&self, id: i64) -> Result<ChannelMessage> {
        Ok(self.connection.query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE id=?1"),
            [id],
            read_message,
        )?)
    }

    pub fn list_channel_messages(
        &self,
        gateway_id: &str,
        limit: i64,
    ) -> Result<Vec<ChannelMessage>> {
        self.channel_gateway(gateway_id)?;
        let mut statement = self.connection.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM channel_messages WHERE gateway_id=?1 ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![gateway_id, limit.clamp(1, 200)], read_message)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn settle_channel_message(
        &mut self,
        id: i64,
        status: &str,
        detail: &str,
        now: i64,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE channel_messages SET status=?2,detail=?3,updated_ms=?4 WHERE id=?1",
            params![
                id,
                status,
                detail.chars().take(200).collect::<String>(),
                now
            ],
        )?;
        Ok(())
    }

    /// Inbound messages whose run has finished and that still await a reply decision.
    pub fn channel_finished_messages(
        &self,
        limit: i64,
    ) -> Result<Vec<(ChannelMessage, ChannelGateway, RunView)>> {
        let ids = {
            let mut statement = self.connection.prepare(
                "SELECT m.id FROM channel_messages AS m JOIN runs AS r ON r.id=m.run_id
                 WHERE m.direction='in' AND m.status='received'
                   AND r.state IN ('succeeded','dead_letter','cancelled') ORDER BY m.id LIMIT ?1",
            )?;
            let rows = statement.query_map([limit], |row| row.get::<_, i64>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut ready = Vec::new();
        for id in ids {
            let message = self.channel_message(id)?;
            let (Some(gateway), Some(run_id)) = (
                self.find_channel_gateway(&message.gateway_id)?,
                message.run_id,
            ) else {
                continue;
            };
            ready.push((message, gateway, self.run(run_id)?));
        }
        Ok(ready)
    }

    pub fn create_channel_routine_delivery(
        &mut self,
        gateway_id: &str,
        peer: &str,
        profile: &str,
        routine_key: Option<&str>,
        now: i64,
    ) -> Result<Value> {
        let gateway = self.channel_gateway(gateway_id)?;
        check_peer(&gateway.channel, peer)?;
        if !valid_id(profile) || routine_key.is_some_and(|key| !valid_text(key, 64, false)) {
            return Err(Error::Invalid("invalid profile or routine_key".into()));
        }
        // Only items published after the rule is created are forwarded.
        let cursor: i64 = self.connection.query_row(
            "SELECT COALESCE(MAX(id),0) FROM profile_routine_inbox",
            [],
            |row| row.get(0),
        )?;
        self.connection.execute(
            "INSERT INTO channel_routine_deliveries(gateway_id,peer,profile,routine_key,cursor,created_ms)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![gateway_id, peer, profile, routine_key, cursor, now],
        )?;
        let id = self.connection.last_insert_rowid();
        Ok(
            json!({ "id": id, "gateway_id": gateway_id, "peer": peer, "profile": profile, "routine_key": routine_key }),
        )
    }

    pub fn list_channel_routine_deliveries(&self, gateway_id: &str) -> Result<Vec<Value>> {
        let mut statement = self.connection.prepare(
            "SELECT id,peer,profile,routine_key,cursor FROM channel_routine_deliveries WHERE gateway_id=?1 ORDER BY id",
        )?;
        let rows = statement.query_map([gateway_id], |row| {
            Ok(json!({
                "id": row.get::<_, i64>(0)?, "gateway_id": gateway_id, "peer": row.get::<_, String>(1)?,
                "profile": row.get::<_, String>(2)?, "routine_key": row.get::<_, Option<String>>(3)?,
                "last_inbox_id": row.get::<_, i64>(4)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn delete_channel_routine_delivery(&mut self, gateway_id: &str, rule: i64) -> Result<()> {
        match self.connection.execute(
            "DELETE FROM channel_routine_deliveries WHERE gateway_id=?1 AND id=?2",
            params![gateway_id, rule],
        )? {
            1 => Ok(()),
            _ => Err(Error::NotFound),
        }
    }

    /// Routine inbox items not yet forwarded to their channel (one per rule).
    pub fn channel_due_routine_forwards(&self, now: i64) -> Result<Vec<RoutineForward>> {
        let mut statement = self.connection.prepare(
            "SELECT d.id,d.gateway_id,d.peer,i.id,r.title,r.routine_key
             FROM channel_routine_deliveries AS d
             JOIN profile_routine_inbox AS i ON i.profile=d.profile AND i.id>d.cursor
             JOIN profile_routines AS r ON r.id=i.routine
             WHERE d.retry_after_ms<=?1 AND (d.routine_key IS NULL OR d.routine_key=r.routine_key)
               AND i.id=(SELECT MIN(n.id) FROM profile_routine_inbox AS n JOIN profile_routines AS nr ON nr.id=n.routine
                         WHERE n.profile=d.profile AND n.id>d.cursor
                           AND (d.routine_key IS NULL OR d.routine_key=nr.routine_key))
             ORDER BY d.id LIMIT 20",
        )?;
        let rows = statement
            .query_map([now], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut due = Vec::new();
        for (rule_id, gateway_id, peer, inbox_id, title, key) in rows {
            if let Some(gateway) = self
                .find_channel_gateway(&gateway_id)?
                .filter(|gateway| gateway.enabled)
            {
                due.push(RoutineForward {
                    rule_id,
                    gateway,
                    peer,
                    inbox_id,
                    text: format!("⏰ {title} ({key})"),
                });
            }
        }
        Ok(due)
    }

    /// Advances a rule past an inbox item, or schedules a retry after a failure.
    pub fn settle_channel_routine_forward(
        &mut self,
        rule_id: i64,
        inbox_id: i64,
        sent: bool,
        now: i64,
    ) -> Result<()> {
        if sent {
            self.connection.execute(
                "UPDATE channel_routine_deliveries SET cursor=MAX(cursor,?2),retry_after_ms=0 WHERE id=?1",
                params![rule_id, inbox_id],
            )?;
        } else {
            self.connection.execute(
                "UPDATE channel_routine_deliveries SET retry_after_ms=?2 WHERE id=?1",
                params![rule_id, now + 30_000],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway(channel: &str) -> ChannelGateway {
        ChannelGateway {
            id: "g".into(),
            workspace_id: "default".into(),
            name: "G".into(),
            channel: channel.into(),
            workflow_id: "flow".into(),
            token_env: "CHANNEL_TEST_TOKEN_UNSET".into(),
            secret_env: "CHANNEL_TEST_SECRET_UNSET".into(),
            base_url: None,
            instance: None,
            reply_mode: "auto".into(),
            reply_field: "reply".into(),
            enabled: true,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn hmac_matches_rfc_4231_and_slack_signatures_verify() {
        // RFC 4231 test case 2.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let body = br#"{"type":"event_callback"}"#;
        let secret = "signing-secret";
        let mut signed = b"v0:1000:".to_vec();
        signed.extend_from_slice(body);
        let signature = format!("v0={}", hex(&hmac_sha256(secret.as_bytes(), &signed)));
        let headers = |timestamp: &'static str, signature: String| {
            move |name: &str| match name {
                "x-slack-request-timestamp" => Some(timestamp.to_owned()),
                "x-slack-signature" => Some(signature.clone()),
                _ => None,
            }
        };
        assert!(verify(
            "slack",
            secret,
            &headers("1000", signature.clone()),
            body,
            1_100
        ));
        assert!(
            !verify(
                "slack",
                secret,
                &headers("1000", signature.clone()),
                body,
                1_000 + SLACK_SKEW_S + 1
            ),
            "replay"
        );
        assert!(
            !verify(
                "slack",
                secret,
                &headers("1000", signature.clone()),
                b"{}",
                1_100
            ),
            "tampered body"
        );
        assert!(!verify(
            "slack",
            "other",
            &headers("1000", signature),
            body,
            1_100
        ));
        let telegram = |name: &str| {
            (name == "x-telegram-bot-api-secret-token").then(|| "hook-secret".to_owned())
        };
        assert!(verify("telegram", "hook-secret", &telegram, b"", 0));
        assert!(!verify("telegram", "different", &telegram, b"", 0));
        assert!(
            !verify("telegram", "", &telegram, b"", 0),
            "an unset secret never verifies"
        );
        let bearer = |name: &str| (name == "authorization").then(|| "Bearer relay".to_owned());
        assert!(verify("whatsapp", "relay", &bearer, b"", 0));
        assert!(!verify("discord", "relay", &|_| None, b"", 0));
    }

    #[test]
    fn inbound_payloads_are_parsed_per_channel() {
        let telegram = json!({"update_id": 7, "message": {"chat": {"id": -100123}, "from": {"username": "ana"}, "text": " hi "}});
        assert_eq!(
            parse_inbound("telegram", &telegram),
            Inbound::Message {
                peer: "-100123".into(),
                sender: "ana".into(),
                text: "hi".into(),
                external_id: Some("7".into()),
                thread: None
            }
        );
        assert_eq!(
            parse_inbound(
                "telegram",
                &json!({"message": {"chat": {"id": 1}, "from": {"is_bot": true}, "text": "x"}})
            ),
            Inbound::Ignored("sent by a bot")
        );
        assert_eq!(
            parse_inbound("telegram", &json!({"edited_message": {}})),
            Inbound::Ignored("not a message update")
        );

        assert_eq!(
            parse_inbound(
                "slack",
                &json!({"type": "url_verification", "challenge": "abc"})
            ),
            Inbound::Challenge("abc".into())
        );
        let slack = json!({"type": "event_callback", "event_id": "Ev1", "event": {"type": "message", "channel": "C1", "user": "U1", "text": "ping", "ts": "17.5"}});
        assert_eq!(
            parse_inbound("slack", &slack),
            Inbound::Message {
                peer: "C1".into(),
                sender: "U1".into(),
                text: "ping".into(),
                external_id: Some("C1:17.5".into()),
                thread: Some("17.5".into())
            }
        );
        // The same message as a mention, under another event id, is the same message.
        let mention = json!({"type": "event_callback", "event_id": "Ev2", "event": {"type": "app_mention", "channel": "C1", "user": "U1", "text": "ping", "ts": "17.5"}});
        assert_eq!(
            parse_inbound("slack", &slack),
            parse_inbound("slack", &mention)
        );
        let echo = json!({"type": "event_callback", "event": {"type": "message", "channel": "C1", "bot_id": "B1", "text": "pong"}});
        assert_eq!(
            parse_inbound("slack", &echo),
            Inbound::Ignored("bot or system message")
        );

        let whatsapp = json!({"event": "messages.upsert", "data": {"key": {"remoteJid": "5511999@s.whatsapp.net", "fromMe": false, "id": "M1"},
            "pushName": "Bia", "message": {"extendedTextMessage": {"text": "oi"}}}});
        assert_eq!(
            parse_inbound("whatsapp", &whatsapp),
            Inbound::Message {
                peer: "5511999@s.whatsapp.net".into(),
                sender: "Bia".into(),
                text: "oi".into(),
                external_id: Some("M1".into()),
                thread: None
            }
        );
        let mine = json!({"event": "MESSAGES_UPSERT", "data": {"key": {"remoteJid": "x", "fromMe": true}, "message": {"conversation": "a"}}});
        assert_eq!(
            parse_inbound("whatsapp", &mine),
            Inbound::Ignored("sent by this account")
        );

        let discord =
            json!({"id": "9", "channel_id": "42", "author": {"username": "cy"}, "content": "yo"});
        assert_eq!(
            parse_inbound("discord", &discord),
            Inbound::Message {
                peer: "42".into(),
                sender: "cy".into(),
                text: "yo".into(),
                external_id: Some("9".into()),
                thread: None
            }
        );
    }

    #[test]
    fn outbound_requests_use_each_channel_api_without_embedding_tokens() {
        let slack = outbound(&gateway("slack"), "C1", "hello", Some("17.5")).unwrap();
        assert_eq!(slack.url, "https://slack.com/api/chat.postMessage");
        assert_eq!(
            slack.body.as_deref(),
            Some(r#"{"channel":"C1","text":"hello","thread_ts":"17.5"}"#)
        );
        let auth = slack.credential_auth.unwrap();
        assert_eq!(
            (
                auth.header_name.as_str(),
                auth.prefix.as_str(),
                auth.env_var_name.as_str()
            ),
            ("Authorization", "Bearer ", "CHANNEL_TEST_TOKEN_UNSET")
        );

        let discord = outbound(&gateway("discord"), "42", &"x".repeat(3_000), None).unwrap();
        assert_eq!(
            discord.url,
            "https://discord.com/api/v10/channels/42/messages"
        );
        assert_eq!(discord.credential_auth.unwrap().prefix, "Bot ");
        assert!(discord.body.unwrap().len() < 2_100);
        assert!(outbound(&gateway("discord"), "42/../x", "hi", None).is_err());
        assert!(outbound(&gateway("discord"), "general", "hi", None).is_err());

        let mut whatsapp = gateway("whatsapp");
        assert!(outbound(&whatsapp, "5511999@s.whatsapp.net", "oi", None).is_err());
        whatsapp.base_url = Some("https://evolution.example.com/".into());
        whatsapp.instance = Some("main".into());
        let sent = outbound(&whatsapp, "5511999@s.whatsapp.net", "oi", None).unwrap();
        assert_eq!(
            sent.url,
            "https://evolution.example.com/message/sendText/main"
        );
        assert_eq!(
            sent.body.as_deref(),
            Some(r#"{"number":"5511999","text":"oi"}"#)
        );
        assert_eq!(sent.credential_auth.unwrap().header_name, "apikey");

        // Telegram needs its token for the URL and refuses to guess one.
        assert!(outbound(&gateway("telegram"), "1", "hi", None).is_err());
        assert!(outbound(&gateway("slack"), "C1", "   ", None).is_err());
    }
}
