//! Schema-23 visual `notify` outbound action nodes and the notifications feed.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, secret_configured, valid_env_name};
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_http::{self, HttpMethod, PreparedHttp};
use crate::workspace_vars::interpolate;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const IR_VERSION: u32 = 23;
pub(crate) const SCHEMA_VERSION: i64 = 44;
const _: () = assert!(SCHEMA_VERSION > crate::workspace_files::SCHEMA_VERSION);

const MAX_TITLE: usize = 160;
const MAX_MESSAGE: usize = 4_096;
const MAX_CHAT_ID: usize = 64;
const MAX_LIST: u32 = 80;
const DEFAULT_LIST: u32 = 40;
const NOTIFY_TIMEOUT_MS: u64 = 8_000;
static ID_SEQ: AtomicU64 = AtomicU64::new(1);

/// The table and its indexes, without the version line: also what
/// `migrate_email_channel` makes the table again from.
const TABLES: &str = "
CREATE TABLE IF NOT EXISTS notifications (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    channel TEXT NOT NULL CHECK(channel IN ('in_app','slack','discord','telegram','webhook','email')),
    title TEXT NOT NULL,
    message TEXT NOT NULL,
    severity TEXT NOT NULL CHECK(severity IN ('info','success','warning','error')),
    delivery_mode TEXT NOT NULL CHECK(delivery_mode IN ('live','dry_run')),
    status TEXT NOT NULL CHECK(status IN ('delivered','dry_run','failed')),
    payload_json TEXT NOT NULL,
    response_status INTEGER,
    error_message TEXT,
    read_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS notifications_workspace
    ON notifications(workspace_id, created_at DESC, id);
CREATE INDEX IF NOT EXISTS notifications_unread
    ON notifications(workspace_id, read_at, created_at DESC);
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifyChannel {
    #[default]
    InApp,
    Slack,
    Discord,
    Telegram,
    Webhook,
    /// One plain-text message through an SMTP server (Phase 158).
    Email,
}

impl NotifyChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InApp => "in_app",
            Self::Slack => "slack",
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::Webhook => "webhook",
            Self::Email => "email",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::InApp => "IN-APP",
            Self::Slack => "SLACK",
            Self::Discord => "DISCORD",
            Self::Telegram => "TELEGRAM",
            Self::Webhook => "WEBHOOK",
            Self::Email => "EMAIL",
        }
    }

    pub fn external(self) -> bool {
        !matches!(self, Self::InApp)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotifySeverity {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl NotifySeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    fn discord_color(self) -> u32 {
        match self {
            Self::Info => 0x3b82f6,
            Self::Success => 0x16a34a,
            Self::Warning => 0xd97706,
            Self::Error => 0xdc2626,
        }
    }
}

fn default_title() -> String {
    "Workflow alert".into()
}

fn default_message() -> String {
    "{{input.prompt}}".into()
}

fn default_dry_run() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyBinding {
    #[serde(default)]
    pub channel: NotifyChannel,
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_message")]
    pub message: String,
    #[serde(default)]
    pub severity: NotifySeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_url_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default = "default_dry_run")]
    pub dry_run: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_profile_id: Option<String>,
    /// Email: the variable that holds `smtps://user:password@host` or `smtp://...`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smtp_url_env: Option<String>,
    /// Email: the sender, a plain address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_from: Option<String>,
    /// Email: up to ten addresses, separated by commas; may hold `{{...}}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_to: Option<String>,
    /// Email: addresses that get a copy and are named in the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_cc: Option<String>,
    /// Email: addresses that get a copy and are named nowhere in the message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_bcc: Option<String>,
    /// Email: the one address an answer goes to, when not to the sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_reply_to: Option<String>,
}

impl Default for NotifyBinding {
    fn default() -> Self {
        Self {
            channel: NotifyChannel::InApp,
            title: default_title(),
            message: default_message(),
            severity: NotifySeverity::Info,
            webhook_url_env: None,
            bot_token_env: None,
            chat_id: None,
            dry_run: true,
            credential_profile_id: None,
            smtp_url_env: None,
            email_from: None,
            email_to: None,
            email_cc: None,
            email_bcc: None,
            email_reply_to: None,
        }
    }
}

impl NotifyBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.title, MAX_TITLE, false) || contains_secret_material(&self.title) {
            return Err(Error::Invalid(
                "notify title is empty, too large, or contains secret material".into(),
            ));
        }
        if !valid_text(&self.message, MAX_MESSAGE, true) || contains_secret_material(&self.message)
        {
            return Err(Error::Invalid(
                "notify message is empty, too large, or contains secret material".into(),
            ));
        }
        if let Some(name) = self.webhook_url_env.as_deref() {
            validate_env_name(name, "webhook_url_env")?;
        }
        if let Some(name) = self.bot_token_env.as_deref() {
            validate_env_name(name, "bot_token_env")?;
        }
        if let Some(chat_id) = self.chat_id.as_deref()
            && (!valid_text(chat_id, MAX_CHAT_ID, false) || contains_secret_material(chat_id))
        {
            return Err(Error::Invalid("invalid telegram chat_id".into()));
        }
        if let Some(name) = self.smtp_url_env.as_deref() {
            validate_env_name(name, "smtp_url_env")?;
        }
        if let Some(from) = self.email_from.as_deref()
            && !crate::notify_email::valid_address(from)
        {
            return Err(Error::Invalid(
                "email_from is not a plain address (name@domain)".into(),
            ));
        }
        if let Some(to) = self.email_to.as_deref()
            && (!valid_text(to, crate::notify_email::MAX_TO_LINE, false)
                || contains_secret_material(to))
        {
            return Err(Error::Invalid(
                "email_to is empty, too large, or contains secret material".into(),
            ));
        }
        for (field, line) in [
            ("email_cc", self.email_cc.as_deref()),
            ("email_bcc", self.email_bcc.as_deref()),
            ("email_reply_to", self.email_reply_to.as_deref()),
        ] {
            if let Some(line) = line
                && (!valid_text(line, crate::notify_email::MAX_TO_LINE, false)
                    || contains_secret_material(line))
            {
                return Err(Error::Invalid(format!(
                    "{field} is empty, too large, or contains secret material"
                )));
            }
        }
        crate::credential_profiles::validate_optional_profile_id(
            self.credential_profile_id.as_deref(),
        )?;
        Ok(())
    }

    pub fn effective_dry_run(&self) -> bool {
        self.channel.external() && self.dry_run
    }
}

fn validate_env_name(name: &str, field: &str) -> Result<()> {
    if !valid_env_name(name) {
        return Err(Error::Invalid(format!(
            "{field} must be an uppercase environment variable name"
        )));
    }
    if contains_secret_material(name) {
        return Err(Error::Invalid(format!(
            "{field} cannot contain raw secret material"
        )));
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyTestRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub channel: NotifyChannel,
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_message")]
    pub message: String,
    #[serde(default)]
    pub severity: NotifySeverity,
    #[serde(default)]
    pub webhook_url_env: Option<String>,
    #[serde(default)]
    pub bot_token_env: Option<String>,
    #[serde(default)]
    pub chat_id: Option<String>,
    #[serde(default = "default_dry_run")]
    pub dry_run: bool,
    #[serde(default)]
    pub input: Payload,
    #[serde(default)]
    pub credential_profile_id: Option<String>,
    #[serde(default)]
    pub smtp_url_env: Option<String>,
    #[serde(default)]
    pub email_from: Option<String>,
    #[serde(default)]
    pub email_to: Option<String>,
    #[serde(default)]
    pub email_cc: Option<String>,
    #[serde(default)]
    pub email_bcc: Option<String>,
    #[serde(default)]
    pub email_reply_to: Option<String>,
}

impl NotifyTestRequest {
    pub fn binding(&self) -> NotifyBinding {
        NotifyBinding {
            channel: self.channel,
            title: self.title.clone(),
            message: self.message.clone(),
            severity: self.severity,
            webhook_url_env: self.webhook_url_env.clone(),
            bot_token_env: self.bot_token_env.clone(),
            chat_id: self.chat_id.clone(),
            dry_run: self.dry_run,
            credential_profile_id: self.credential_profile_id.clone(),
            smtp_url_env: self.smtp_url_env.clone(),
            email_from: self.email_from.clone(),
            email_to: self.email_to.clone(),
            email_cc: self.email_cc.clone(),
            email_bcc: self.email_bcc.clone(),
            email_reply_to: self.email_reply_to.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct NotifyResult {
    pub ok: bool,
    pub channel: String,
    pub delivery_mode: String,
    pub status: String,
    pub payload: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notification_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct NotificationRecord {
    pub id: String,
    pub workspace_id: String,
    pub run_id: i64,
    pub node_id: String,
    pub channel: String,
    pub title: String,
    pub message: String,
    pub severity: String,
    pub delivery_mode: String,
    pub status: String,
    pub payload: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_status: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct NotificationList {
    pub notifications: Vec<NotificationRecord>,
    pub unread_count: u32,
}

#[derive(Clone, Debug)]
pub struct PreparedNotify {
    pub binding: NotifyBinding,
    pub title: String,
    pub message: String,
    pub payload: Value,
    pub live: bool,
    url: Option<String>,
    pub credential_auth: Option<crate::credential_profiles::CredentialAuthSpec>,
    /// Who an email is from and to; none on every other channel.
    pub email: Option<crate::notify_email::Envelope>,
}

struct NotificationDraft<'a> {
    workspace_id: &'a str,
    run_id: i64,
    node_id: &'a str,
    prepared: &'a PreparedNotify,
    status: &'a str,
    delivery_mode: &'a str,
    response_status: Option<u16>,
    error_message: Option<&'a str>,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(TABLES)?;
    tx.execute_batch("PRAGMA user_version=44;")?;
    Ok(())
}

/// Lets `email` into a notifications table made before Phase 158.
///
/// The table's own rule names the channels it takes, and SQLite cannot change
/// such a rule in place: the table is made again and its rows are copied, in
/// the transaction that opens the database. It is asked of the table as it
/// is, not of `user_version`, which stays where it was; a table that already
/// takes `email` is left alone.
pub(crate) fn migrate_email_channel(tx: &Transaction<'_>) -> Result<()> {
    let made: Option<String> = tx
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='notifications'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if made.is_none_or(|sql| sql.contains("'email'")) {
        return Ok(());
    }
    tx.execute_batch(
        "ALTER TABLE notifications RENAME TO notifications_before_email;
         DROP INDEX IF EXISTS notifications_workspace;
         DROP INDEX IF EXISTS notifications_unread;",
    )?;
    tx.execute_batch(TABLES)?;
    tx.execute_batch(
        "INSERT INTO notifications
            (id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,status,
             payload_json,response_status,error_message,read_at,created_at)
         SELECT id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,status,
             payload_json,response_status,error_message,read_at,created_at
         FROM notifications_before_email;
         DROP TABLE notifications_before_email;",
    )?;
    Ok(())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id() -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("ntf-{}-{seq}", now_ms())
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn format_payload(
    channel: NotifyChannel,
    title: &str,
    message: &str,
    severity: NotifySeverity,
    chat_id: Option<&str>,
) -> Value {
    match channel {
        NotifyChannel::InApp => json!({
            "channel": "in_app",
            "title": title,
            "message": message,
            "severity": severity.as_str(),
        }),
        NotifyChannel::Slack => json!({
            "text": format!("*{title}*\n{message}"),
            "blocks": [
                {
                    "type": "header",
                    "text": { "type": "plain_text", "text": title }
                },
                {
                    "type": "section",
                    "text": { "type": "mrkdwn", "text": message }
                },
                {
                    "type": "context",
                    "elements": [{ "type": "mrkdwn", "text": format!("severity: {}", severity.as_str()) }]
                }
            ]
        }),
        NotifyChannel::Discord => json!({
            "content": title,
            "embeds": [{
                "title": title,
                "description": message,
                "color": severity.discord_color(),
                "footer": { "text": format!("severity: {}", severity.as_str()) }
            }]
        }),
        NotifyChannel::Telegram => json!({
            "chat_id": chat_id.unwrap_or(""),
            "text": format!("{title}\n\n{message}"),
        }),
        NotifyChannel::Webhook => json!({
            "title": title,
            "message": message,
            "severity": severity.as_str(),
            "channel": "webhook",
        }),
        // The sender and the addresses are added by `prepare_notify`.
        NotifyChannel::Email => json!({
            "channel": "email",
            "subject": crate::notify_email::subject(title),
            "text": message,
            "severity": severity.as_str(),
        }),
    }
}

fn redact_text(value: &str) -> String {
    if contains_secret_material(value) {
        "[redacted]".into()
    } else {
        value.to_owned()
    }
}

fn redact_payload(value: Value) -> Value {
    crate::workflow_nodes::redact_value(&value)
}

/// What a notify node hands on of what it sent. A node's output goes to the
/// nodes after it, and can be what a published workflow, a webhook or a
/// sub-workflow answers its caller with: who got a hidden copy of an e-mail
/// is not in it. Those addresses stay in the notification's own record,
/// which only people signed in to the workspace read.
fn handed_on(prepared: &PreparedNotify) -> Value {
    let mut payload = prepared.payload.clone();
    if prepared.email.is_some()
        && let Value::Object(shown) = &mut payload
    {
        shown.remove("bcc");
    }
    payload
}

pub fn prepare_notify(
    binding: &NotifyBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<PreparedNotify> {
    binding.validate()?;
    let title = interpolate(&binding.title, vars, input)?;
    let message = interpolate(&binding.message, vars, input)?;
    if title.trim().is_empty() || message.trim().is_empty() {
        return Err(Error::Invalid(
            "notify title and message resolved to empty text".into(),
        ));
    }
    let payload = redact_payload(format_payload(
        binding.channel,
        &redact_text(&title),
        &redact_text(&message),
        binding.severity,
        binding.chat_id.as_deref(),
    ));
    let live = binding.channel.external() && !binding.dry_run;
    let mut payload = payload;
    let email = if binding.channel == NotifyChannel::Email {
        let envelope = email_envelope(binding, &redact_text(&title), vars, input, live)?;
        if let Value::Object(shown) = &mut payload {
            shown.insert("from".into(), json!(envelope.from));
            shown.insert("to".into(), json!(envelope.to));
            if !envelope.cc.is_empty() {
                shown.insert("cc".into(), json!(envelope.cc));
            }
            if !envelope.bcc.is_empty() {
                shown.insert("bcc".into(), json!(envelope.bcc));
            }
            if let Some(address) = envelope.reply_to.as_deref() {
                shown.insert("reply_to".into(), json!(address));
            }
        }
        Some(envelope)
    } else {
        None
    };
    let url = if live && email.is_none() {
        Some(resolve_live_url(binding)?)
    } else {
        None
    };
    Ok(PreparedNotify {
        binding: binding.clone(),
        title: redact_text(&title),
        message: redact_text(&message),
        payload,
        live,
        url,
        credential_auth: None,
        email,
    })
}

/// Who the message is from and to. To send it, the server's variable must be set too.
fn email_envelope(
    binding: &NotifyBinding,
    title: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    live: bool,
) -> Result<crate::notify_email::Envelope> {
    let (Some(from), Some(to)) = (binding.email_from.as_deref(), binding.email_to.as_deref())
    else {
        return Err(Error::Invalid(
            "email notify requires email_from and email_to".into(),
        ));
    };
    let to = crate::notify_email::recipients(&interpolate(to, vars, input)?)?;
    // A line that is not written, or that its `{{...}}` left empty, names nobody.
    let more = |line: Option<&str>, field: &str| -> Result<Vec<String>> {
        match line {
            Some(line) => crate::notify_email::addresses(&interpolate(line, vars, input)?, field),
            None => Ok(Vec::new()),
        }
    };
    let (to, cc, bcc) = crate::notify_email::everyone(
        to,
        more(binding.email_cc.as_deref(), "email_cc")?,
        more(binding.email_bcc.as_deref(), "email_bcc")?,
    )?;
    let reply_to = match binding.email_reply_to.as_deref() {
        Some(line) => crate::notify_email::reply_address(&interpolate(line, vars, input)?)?,
        None => None,
    };
    let url_env = if live {
        let name = binding
            .smtp_url_env
            .as_deref()
            .ok_or_else(|| Error::Invalid("email live notify requires smtp_url_env".into()))?;
        let url = env_value(name).ok_or_else(|| {
            Error::Invalid(format!(
                "notify smtp_url_env {name} is not set in the environment"
            ))
        })?;
        if !crate::notify_email::url_shape(&url) {
            return Err(Error::Invalid(
                "notify SMTP URL from the environment must be smtp:// or smtps://".into(),
            ));
        }
        Some(name.to_owned())
    } else {
        None
    };
    Ok(crate::notify_email::Envelope {
        url_env,
        from: from.to_owned(),
        to,
        cc,
        bcc,
        reply_to,
        subject: crate::notify_email::subject(title),
    })
}

fn resolve_live_url(binding: &NotifyBinding) -> Result<String> {
    match binding.channel {
        NotifyChannel::InApp | NotifyChannel::Email => Err(Error::Invalid(format!(
            "{} notify does not dispatch HTTP",
            binding.channel.as_str()
        ))),
        NotifyChannel::Telegram => {
            let name = binding.bot_token_env.as_deref().ok_or_else(|| {
                Error::Invalid("telegram live notify requires bot_token_env".into())
            })?;
            let token = env_value(name).ok_or_else(|| {
                Error::Invalid(format!(
                    "notify bot_token_env {name} is not set in the environment"
                ))
            })?;
            if binding
                .chat_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_none()
            {
                return Err(Error::Invalid(
                    "telegram live notify requires chat_id".into(),
                ));
            }
            Ok(format!("https://api.telegram.org/bot{token}/sendMessage"))
        }
        NotifyChannel::Slack | NotifyChannel::Discord | NotifyChannel::Webhook => {
            let name = binding.webhook_url_env.as_deref().ok_or_else(|| {
                Error::Invalid(format!(
                    "{} live notify requires webhook_url_env",
                    binding.channel.as_str()
                ))
            })?;
            let url = env_value(name).ok_or_else(|| {
                Error::Invalid(format!(
                    "notify webhook_url_env {name} is not set in the environment"
                ))
            })?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(Error::Invalid(
                    "notify webhook URL from the environment must be http or https".into(),
                ));
            }
            Ok(url)
        }
    }
}

pub async fn dispatch_live(prepared: &PreparedNotify) -> std::result::Result<u16, String> {
    if let Some(envelope) = prepared.email.as_ref() {
        // The reply code of a mail server that took the message is 250: a success here too.
        return crate::notify_email::send(envelope, &prepared.message).await;
    }
    let Some(url) = prepared.url.as_deref() else {
        return Err("notify live dispatch is missing a destination".into());
    };
    let body = serde_json::to_string(&prepared.payload).unwrap_or_else(|_| "{}".into());
    let request = PreparedHttp {
        method: HttpMethod::Post,
        url: url.to_owned(),
        headers: BTreeMap::from([("Content-Type".into(), "application/json".into())]),
        body: Some(body),
        parts: Vec::new(),
        response_file: None,
        auth_env_var: None,
        credential_auth: prepared.credential_auth.clone(),
        timeout_ms: NOTIFY_TIMEOUT_MS,
        allow_private_hosts: true,
    };
    match workflow_http::dispatch(&request).await {
        Ok(response) => Ok(response.status),
        Err(_) => Err("notify HTTP dispatch failed".into()),
    }
}

fn notification_from_row(row: &Row<'_>) -> rusqlite::Result<NotificationRecord> {
    let payload_json: String = row.get(10)?;
    Ok(NotificationRecord {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        run_id: row.get(2)?,
        node_id: row.get(3)?,
        channel: row.get(4)?,
        title: row.get(5)?,
        message: row.get(6)?,
        severity: row.get(7)?,
        delivery_mode: row.get(8)?,
        status: row.get(9)?,
        payload: serde_json::from_str(&payload_json).unwrap_or(Value::Null),
        response_status: row.get(11)?,
        error_message: row.get(12)?,
        read_at: row.get(13)?,
        created_at: row.get(14)?,
    })
}

const NOTIFICATION_SELECT: &str = "SELECT id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,status,payload_json,response_status,error_message,read_at,created_at FROM notifications";

impl SqliteStore {
    pub(crate) fn validate_workflow_notify(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Notify || node.notify.is_some())
            {
                return Err(Error::Invalid(
                    "notify nodes require workflow schema_version 23".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Notify {
                continue;
            }
            let binding = node
                .notify
                .as_ref()
                .ok_or_else(|| Error::Invalid("notify nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    fn insert_notification(&mut self, draft: NotificationDraft<'_>) -> Result<NotificationRecord> {
        let NotificationDraft {
            workspace_id,
            run_id,
            node_id,
            prepared,
            status,
            delivery_mode,
            response_status,
            error_message,
        } = draft;
        let id = next_id();
        let created_at = now_ms();
        let payload_json = serde_json::to_string(&prepared.payload)
            .map_err(|_| Error::Invalid("invalid notify payload".into()))?;
        if contains_secret_material(&payload_json)
            || contains_secret_material(&prepared.title)
            || contains_secret_material(&prepared.message)
        {
            return Err(Error::Invalid(
                "notify payload cannot include secret material".into(),
            ));
        }
        self.connection.execute(
            "INSERT INTO notifications(id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,status,payload_json,response_status,error_message,read_at,created_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL,?14)",
            params![
                id,
                workspace_id,
                run_id,
                node_id,
                prepared.binding.channel.as_str(),
                prepared.title,
                prepared.message,
                prepared.binding.severity.as_str(),
                delivery_mode,
                status,
                payload_json,
                response_status.map(i64::from),
                error_message,
                created_at
            ],
        )?;
        self.notification(&id)
    }

    pub fn notification(&self, id: &str) -> Result<NotificationRecord> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid notification id".into()));
        }
        self.connection
            .query_row(
                &format!("{NOTIFICATION_SELECT} WHERE id=?1"),
                [id],
                notification_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn list_notifications(
        &self,
        workspace_id: Option<&str>,
        channel: Option<&str>,
        unread_only: bool,
        limit: Option<u32>,
    ) -> Result<NotificationList> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        if let Some(channel) = channel
            && !matches!(
                channel,
                "in_app" | "slack" | "discord" | "telegram" | "webhook" | "email"
            )
        {
            return Err(Error::Invalid("invalid notification channel".into()));
        }
        let limit = limit.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let mut sql = format!("{NOTIFICATION_SELECT} WHERE workspace_id=?1");
        if channel.is_some() {
            sql.push_str(" AND channel=?2");
        }
        if unread_only {
            sql.push_str(" AND read_at IS NULL");
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ?");
        let mut statement = self.connection.prepare(&sql)?;
        let rows = if let Some(channel) = channel {
            statement.query_map(params![workspace_id, channel, limit], notification_from_row)?
        } else {
            statement.query_map(params![workspace_id, limit], notification_from_row)?
        };
        let notifications = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let unread_count: u32 = self.connection.query_row(
            "SELECT COUNT(*) FROM notifications WHERE workspace_id=?1 AND read_at IS NULL",
            [&workspace_id],
            |row| row.get(0),
        )?;
        Ok(NotificationList {
            notifications,
            unread_count,
        })
    }

    pub fn mark_notification_read(&mut self, id: &str) -> Result<NotificationRecord> {
        let current = self.notification(id)?;
        if current.read_at.is_none() {
            self.connection.execute(
                "UPDATE notifications SET read_at=?2 WHERE id=?1",
                params![id, now_ms()],
            )?;
        }
        self.notification(id)
    }

    pub fn mark_all_notifications_read(&mut self, workspace_id: Option<&str>) -> Result<u32> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let updated = self.connection.execute(
            "UPDATE notifications SET read_at=?2 WHERE workspace_id=?1 AND read_at IS NULL",
            params![workspace_id, now_ms()],
        )?;
        Ok(updated as u32)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn settle_notify(
        &mut self,
        workspace_id: &str,
        run_id: i64,
        node_id: &str,
        prepared: &PreparedNotify,
        response_status: Option<u16>,
        error: Option<String>,
        input: &Payload,
    ) -> Result<Payload> {
        let (status, delivery_mode) = if prepared.binding.channel == NotifyChannel::InApp {
            ("delivered", "live")
        } else if prepared.binding.effective_dry_run() {
            ("dry_run", "dry_run")
        } else if error.is_some() || response_status.is_some_and(|code| !(200..300).contains(&code))
        {
            ("failed", "live")
        } else {
            ("delivered", "live")
        };
        let record = self.insert_notification(NotificationDraft {
            workspace_id,
            run_id,
            node_id,
            prepared,
            status,
            delivery_mode,
            response_status,
            error_message: error.as_deref(),
        })?;
        if status == "failed" {
            return Err(Error::Invalid(
                error.unwrap_or_else(|| "notify delivery failed".into()),
            ));
        }
        let mut output = input.clone();
        output.insert("ok".into(), Value::Bool(true));
        output.insert(
            "channel".into(),
            Value::String(prepared.binding.channel.as_str().into()),
        );
        output.insert("delivery_mode".into(), Value::String(delivery_mode.into()));
        output.insert("status".into(), Value::String(status.into()));
        output.insert("payload".into(), handed_on(prepared));
        output.insert("notification_id".into(), Value::String(record.id));
        output.insert("title".into(), Value::String(prepared.title.clone()));
        output.insert("message".into(), Value::String(prepared.message.clone()));
        output.insert(
            "severity".into(),
            Value::String(prepared.binding.severity.as_str().into()),
        );
        if let Some(code) = response_status {
            output.insert("response_status".into(), json!(code));
        }
        crate::model::validate_payload(&output)?;
        Ok(output)
    }

    pub fn execute_notify_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        match self.prepare_notify_claim(claim) {
            Ok(prepared) if !prepared.live => {
                let view = ExecutionQueue::run(self, claim.run_id)?;
                let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
                match self.settle_notify(
                    &workspace_id,
                    claim.run_id,
                    &claim.node.id,
                    &prepared,
                    None,
                    None,
                    &claim.input,
                ) {
                    Ok(output) => self.finish(claim, &output, now),
                    Err(_) => self.fail(claim, Failure::InvalidOutput, now),
                }
            }
            Ok(_) => Err(Error::Invalid(
                "live notify claims must dispatch outside the store lock".into(),
            )),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }

    pub fn prepare_notify_claim_result(
        &self,
        claim: &crate::model::Claim,
    ) -> Result<std::result::Result<PreparedNotify, String>> {
        Ok(self
            .prepare_notify_claim(claim)
            .map_err(|error| error.to_string()))
    }

    pub fn prepare_notify_claim(&self, claim: &crate::model::Claim) -> Result<PreparedNotify> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let binding = claim
            .node
            .notify
            .clone()
            .ok_or_else(|| Error::Invalid("notify nodes require a notify binding".into()))?;
        let vars = self.vars_for_run(claim.run_id)?;
        let dry_run = crate::permission::is_plan(crate::permission::effective_mode(
            &WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow,
            &claim.node,
        ));
        let mut binding = binding;
        if dry_run {
            binding.dry_run = true;
        }
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        let mut prepared = prepare_notify(&binding, &vars, &scoped)?;
        if let Some(profile_id) = binding.credential_profile_id.as_deref() {
            prepared.credential_auth =
                Some(self.credential_auth_for_workflow(&view.workflow_id, profile_id)?);
        }
        Ok(prepared)
    }

    pub fn prepare_notify_test(
        &self,
        request: &NotifyTestRequest,
    ) -> Result<std::result::Result<(String, PreparedNotify), String>> {
        let binding = request.binding();
        binding.validate()?;
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let vars = self.variable_map(&workspace_id).unwrap_or_default();
        // The test sends what the node will: with the profile selected in the editor.
        let credential = match binding.credential_profile_id.as_deref() {
            Some(profile_id) => match self.credential_auth_spec(&workspace_id, profile_id) {
                Ok(spec) => Some(spec),
                Err(error) => return Ok(Err(error.to_string())),
            },
            None => None,
        };
        Ok(prepare_notify(&binding, &vars, &request.input)
            .map(|mut prepared| {
                prepared.credential_auth = credential;
                (workspace_id, prepared)
            })
            .map_err(|error| error.to_string()))
    }

    pub fn fail_notify_claim(
        &mut self,
        claim: &crate::model::Claim,
        prepared: Option<&PreparedNotify>,
        error: String,
        now: i64,
    ) -> Result<()> {
        if let Some(prepared) = prepared {
            let view = ExecutionQueue::run(self, claim.run_id)?;
            let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
            let _ = self.insert_notification(NotificationDraft {
                workspace_id: &workspace_id,
                run_id: claim.run_id,
                node_id: &claim.node.id,
                prepared,
                status: "failed",
                delivery_mode: if prepared.live { "live" } else { "dry_run" },
                response_status: None,
                error_message: Some(&error),
            });
        }
        self.fail(claim, Failure::InvalidOutput, now)
    }

    /// Finishes a step whose live notification was taken (`code`).
    pub fn finish_sent_notify(
        &mut self,
        claim: &crate::model::Claim,
        prepared: &PreparedNotify,
        code: u16,
        now: i64,
    ) -> Result<()> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
        let output = self.settle_notify(
            &workspace_id,
            claim.run_id,
            &claim.node.id,
            prepared,
            Some(code),
            None,
            &claim.input,
        )?;
        self.finish(claim, &output, now)
    }

    /// Stops a step for good, with the reason on the run and in the
    /// notifications: no retry of the node sends its notification again.
    /// For a delivery that may have happened.
    pub fn stop_notify_claim(
        &mut self,
        claim: &crate::model::Claim,
        prepared: &PreparedNotify,
        error: String,
        now: i64,
    ) -> Result<()> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
        let _ = self.insert_notification(NotificationDraft {
            workspace_id: &workspace_id,
            run_id: claim.run_id,
            node_id: &claim.node.id,
            prepared,
            status: "failed",
            delivery_mode: "live",
            response_status: None,
            error_message: Some(&error),
        });
        self.fail_with_reason(claim, Failure::Stopped, &error, now)
    }

    pub fn settle_notify_test(
        &mut self,
        workspace_id: &str,
        request: &NotifyTestRequest,
        prepared: &PreparedNotify,
        response_status: Option<u16>,
        error: Option<String>,
    ) -> NotifyResult {
        match self.settle_notify(
            workspace_id,
            0,
            "notify-test",
            prepared,
            response_status,
            error.clone(),
            &request.input,
        ) {
            Ok(output) => NotifyResult {
                ok: true,
                channel: output
                    .get("channel")
                    .and_then(Value::as_str)
                    .unwrap_or("in_app")
                    .into(),
                delivery_mode: output
                    .get("delivery_mode")
                    .and_then(Value::as_str)
                    .unwrap_or("dry_run")
                    .into(),
                status: output
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("delivered")
                    .into(),
                payload: prepared.payload.clone(),
                notification_id: output
                    .get("notification_id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                response_status,
                error: None,
            },
            Err(err) => NotifyResult {
                ok: false,
                channel: prepared.binding.channel.as_str().into(),
                delivery_mode: if prepared.live { "live" } else { "dry_run" }.into(),
                status: "failed".into(),
                payload: prepared.payload.clone(),
                notification_id: None,
                response_status,
                error: Some(error.unwrap_or_else(|| err.to_string())),
            },
        }
    }
}

pub fn planned_notify_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let _ = (tx, run);
    let binding = node
        .notify
        .as_ref()
        .ok_or_else(|| Error::Invalid("notify nodes require a notify binding".into()))?;
    binding.validate()?;
    let mut output = input;
    output.insert("ok".into(), Value::Bool(true));
    output.insert("kind".into(), json!("notify"));
    output.insert(
        "channel".into(),
        Value::String(binding.channel.as_str().into()),
    );
    output.insert(
        "delivery_mode".into(),
        json!(if binding.effective_dry_run() {
            "dry_run"
        } else {
            "live"
        }),
    );
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), json!(node.id));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn notify_env_ready(binding: &NotifyBinding) -> bool {
    if !binding.channel.external() || binding.dry_run {
        return true;
    }
    match binding.channel {
        NotifyChannel::Telegram => binding
            .bot_token_env
            .as_deref()
            .is_some_and(|name| secret_configured(Some(name))),
        NotifyChannel::Slack | NotifyChannel::Discord | NotifyChannel::Webhook => binding
            .webhook_url_env
            .as_deref()
            .is_some_and(|name| secret_configured(Some(name))),
        NotifyChannel::Email => binding
            .smtp_url_env
            .as_deref()
            .is_some_and(|name| secret_configured(Some(name))),
        NotifyChannel::InApp => true,
    }
}

pub fn alert_triage_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 23,
        "id": "alert-triage-automation",
        "name": "Alert & Triage Automation",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"webhook","path":"alert-triage","method":"POST"},"position":{"x":40,"y":120}},
            {"id":"filter","kind":"guardrail","guardrail":{
                "redact_pii": true,
                "blocked_patterns": [],
                "required_patterns": [],
                "action": "redact"
            },"position":{"x":280,"y":110}},
            {"id":"route","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"Triage this inbound alert and summarize the risk: {{text}}"
            },
            "pin_enabled":true,
            "pinned_output":{"reply":"Inbound alert triaged. Escalate if the request looks abusive."},
            "position":{"x":540,"y":110}},
            {"id":"alert","kind":"notify","notify":{
                "channel":"in_app",
                "title":"Alert triage complete",
                "message":"{{reply}}",
                "severity":"warning",
                "dry_run": true
            },"position":{"x":820,"y":110}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"filter","to_port":"main"},
            {"from":"filter","from_port":"main","to":"route","to_port":"main"},
            {"from":"route","from_port":"main","to":"alert","to_port":"main"}
        ]
    }))
    .expect("alert triage template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "alert-triage-automation".into(),
        name: "Alert & Triage Automation".into(),
        summary: "Receive a webhook, apply a guardrail, route through the model router, then deliver an in-app or Slack notification.".into(),
        schema_version: 23,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod email_tests {
    use super::*;

    fn email(to: &str) -> NotifyBinding {
        NotifyBinding {
            channel: NotifyChannel::Email,
            title: "Order {{input.order}}".into(),
            message: "Paid.".into(),
            email_from: Some("shop@example.com".into()),
            email_to: Some(to.into()),
            ..NotifyBinding::default()
        }
    }

    fn input() -> Payload {
        serde_json::from_value(json!({"order": 7, "email": "client@example.org"})).unwrap()
    }

    #[test]
    fn a_preview_shows_who_it_would_go_to_and_names_no_server() {
        let prepared = prepare_notify(
            &email("ops@example.com, {{input.email}}"),
            &BTreeMap::new(),
            &input(),
        )
        .unwrap();
        assert!(!prepared.live);
        let envelope = prepared.email.as_ref().unwrap();
        assert_eq!(envelope.url_env, None);
        assert_eq!(envelope.to, ["ops@example.com", "client@example.org"]);
        assert_eq!(
            prepared.payload,
            json!({"channel": "email", "from": "shop@example.com", "severity": "info",
                   "to": ["ops@example.com", "client@example.org"],
                   "subject": "Order 7", "text": "Paid."})
        );
    }

    fn copied(cc: &str, bcc: &str, reply_to: &str) -> NotifyBinding {
        NotifyBinding {
            email_cc: Some(cc.into()),
            email_bcc: Some(bcc.into()),
            email_reply_to: Some(reply_to.into()),
            ..email("ops@example.com, {{input.email}}")
        }
    }

    #[test]
    fn copies_and_a_reply_address_are_filled_in_checked_and_shown() {
        let vars = BTreeMap::new();
        let prepared = prepare_notify(
            &copied(
                "{{input.email}}; boss@example.com",
                "audit@example.com, OPS@example.com",
                "{{input.help}}",
            ),
            &vars,
            &serde_json::from_value(
                json!({"order": 7, "email": "client@example.org", "help": "help@example.com"}),
            )
            .unwrap(),
        )
        .unwrap();
        let envelope = prepared.email.as_ref().unwrap();
        // An address named twice gets one copy, under the first line that names it.
        assert_eq!(envelope.to, ["ops@example.com", "client@example.org"]);
        assert_eq!(envelope.cc, ["boss@example.com"]);
        assert_eq!(envelope.bcc, ["audit@example.com"]);
        assert_eq!(envelope.reply_to.as_deref(), Some("help@example.com"));
        assert_eq!(
            prepared.payload,
            json!({"channel": "email", "from": "shop@example.com", "severity": "info",
                   "to": ["ops@example.com", "client@example.org"], "cc": ["boss@example.com"],
                   "bcc": ["audit@example.com"], "reply_to": "help@example.com",
                   "subject": "Order 7", "text": "Paid."})
        );
        // What the node hands on names everyone but the hidden copy; the
        // notification's own record names them all.
        let mut store = SqliteStore::open(":memory:").unwrap();
        let output = store
            .settle_notify("default", 0, "mail", &prepared, None, None, &Payload::new())
            .unwrap();
        assert_eq!(
            output["payload"],
            json!({"channel": "email", "from": "shop@example.com", "severity": "info",
                   "to": ["ops@example.com", "client@example.org"], "cc": ["boss@example.com"],
                   "reply_to": "help@example.com", "subject": "Order 7", "text": "Paid."})
        );
        assert!(!serde_json::to_string(&output).unwrap().contains("audit@"));
        let kept = store
            .notification(output["notification_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(kept.payload, prepared.payload);
        assert_eq!(kept.payload["bcc"], json!(["audit@example.com"]));
        // Lines whose `{{...}}` come out empty name nobody, and the message is as it was without them.
        let plain = prepare_notify(
            &copied("{{input.none}}", "{{input.none}}", "{{input.none}}"),
            &vars,
            &input(),
        )
        .unwrap();
        let without =
            prepare_notify(&email("ops@example.com, {{input.email}}"), &vars, &input()).unwrap();
        assert_eq!(plain.email, without.email);
        assert_eq!(plain.payload, without.payload);
        // What is refused, with the field named and what was written not repeated.
        let line = |field: usize, text: &str| {
            let mut binding = email("ops@example.com, {{input.email}}");
            match field {
                0 => binding.email_cc = Some(text.into()),
                1 => binding.email_bcc = Some(text.into()),
                _ => binding.email_reply_to = Some(text.into()),
            }
            binding
        };
        let many: Vec<String> = (0..9).map(|n| format!("n{n}@example.com")).collect();
        let input: Payload = serde_json::from_value(json!({
            "order": 7, "email": "client@example.org", "many": many.join(","),
            "evil": "audit@example.com\r\nBcc: x@example.com", "two": "a@example.com, b@example.com"}))
        .unwrap();
        for (binding, said) in [
            (
                line(0, "Boss <boss@example.com>"),
                "email_cc holds something that is not a plain address",
            ),
            (
                line(1, "{{input.evil}}"),
                "email_bcc holds something that is not a plain address",
            ),
            (
                line(2, "{{input.two}}"),
                "email_reply_to is not one plain address",
            ),
            (
                line(2, "{{input.evil}}"),
                "email_reply_to is not one plain address",
            ),
            (
                line(0, "{{input.many}}"),
                "together name more than 10 addresses",
            ),
            (
                line(1, "{{input.many}}"),
                "together name more than 10 addresses",
            ),
        ] {
            let refused = prepare_notify(&binding, &vars, &input)
                .unwrap_err()
                .to_string();
            assert!(refused.contains(said), "{refused}");
            assert!(
                !refused.contains("Boss") && !refused.contains("x@example.com"),
                "{refused}"
            );
        }
        // Nine more is one too many only because two are already named: eight more are sent.
        let eight: Payload = serde_json::from_value(
            json!({"order": 7, "email": "client@example.org", "many": many[..8].join(",")}),
        )
        .unwrap();
        let full = prepare_notify(&line(1, "{{input.many}}"), &vars, &eight).unwrap();
        assert_eq!(full.email.as_ref().unwrap().bcc.len(), 8);
        // What a binding may hold when it is saved.
        for field in 0..3 {
            for bad in [
                String::new(),
                "x".repeat(513),
                "a@example.com\r\nBcc: x@example.com".to_owned(),
                format!("sk-{}@example.com", "a1B2".repeat(8)),
            ] {
                let mut binding = copied("a@example.com", "b@example.com", "c@example.com");
                let (name, slot) = match field {
                    0 => ("email_cc", &mut binding.email_cc),
                    1 => ("email_bcc", &mut binding.email_bcc),
                    _ => ("email_reply_to", &mut binding.email_reply_to),
                };
                *slot = Some(bad);
                let refused = binding.validate().unwrap_err().to_string();
                assert!(
                    refused.contains(&format!(
                        "{name} is empty, too large, or contains secret material"
                    )),
                    "{refused}"
                );
            }
        }
        // A workflow saved before these fields is read as it was, and written back without them.
        let old = json!({"channel": "email", "title": "t", "message": "m", "severity": "info", "dry_run": true,
                         "email_from": "shop@example.com", "email_to": "ops@example.com"});
        let binding: NotifyBinding = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&binding).unwrap(), old);
    }

    #[test]
    fn sending_needs_both_ends_and_the_servers_variable() {
        let vars = BTreeMap::new();
        let mut binding = email("ops@example.com");
        binding.email_to = None;
        let missing = prepare_notify(&binding, &vars, &input()).unwrap_err();
        assert!(missing.to_string().contains("email_from and email_to"));
        // Live with no variable named, and with one that is not set.
        let mut binding = email("ops@example.com");
        binding.dry_run = false;
        let unnamed = prepare_notify(&binding, &vars, &input()).unwrap_err();
        assert!(unnamed.to_string().contains("requires smtp_url_env"));
        binding.smtp_url_env = Some("REDDINGTON_TEST_SMTP_URL_THAT_IS_NOT_SET".into());
        let unset = prepare_notify(&binding, &vars, &input()).unwrap_err();
        assert!(unset.to_string().contains("is not set in the environment"));
        // What a binding may hold.
        binding.email_from = Some("Shop <shop@example.com>".into());
        assert!(binding.validate().is_err());
        let mut binding = email("ops@example.com");
        binding.smtp_url_env = Some("smtp_url".into());
        assert!(binding.validate().is_err());
    }

    #[test]
    fn an_older_table_is_made_again_with_its_rows_and_its_version() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        // The table as it was made before the email channel.
        connection
            .execute_batch(&TABLES.replace(",'email')", ")"))
            .unwrap();
        connection
            .execute_batch(
                "PRAGMA user_version=72;
                 INSERT INTO notifications VALUES
                   ('n1','default',1,'a','slack','T','M','info','live','delivered','{}',200,NULL,NULL,10),
                   ('n2','default',2,'b','in_app','T2','M2','error','live','failed','{}',NULL,'why',5,20);",
            )
            .unwrap();
        let insert = "INSERT INTO notifications VALUES
            (?1,'default',3,'c',?2,'T','M','info','live','delivered','{}',250,NULL,NULL,30)";
        assert!(connection.execute(insert, params!["n3", "email"]).is_err());
        for _ in 0..2 {
            let tx = connection.transaction().unwrap();
            migrate_email_channel(&tx).unwrap();
            tx.commit().unwrap();
        }
        connection.execute(insert, params!["n3", "email"]).unwrap();
        assert!(connection.execute(insert, params!["n4", "fax"]).is_err());
        let kept: Vec<(String, String, Option<String>, Option<i64>)> = connection
            .prepare("SELECT id,channel,error_message,read_at FROM notifications ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            kept,
            [
                ("n1".to_owned(), "slack".to_owned(), None, None),
                (
                    "n2".to_owned(),
                    "in_app".to_owned(),
                    Some("why".to_owned()),
                    Some(5)
                ),
                ("n3".to_owned(), "email".to_owned(), None, None),
            ]
        );
        let (version, tables, indexes): (i64, i64, i64) = connection
            .query_row(
                "SELECT (SELECT user_version FROM pragma_user_version),
                        (SELECT COUNT(*) FROM sqlite_master WHERE type='table'),
                        (SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND tbl_name='notifications' AND name LIKE 'notifications_%')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!((version, tables, indexes), (72, 1, 2));
    }
}
