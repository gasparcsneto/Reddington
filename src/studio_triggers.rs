//! Live webhook and schedule trigger registrations, events, and run history.
use crate::model::{Error, Payload, Result, StartRun, Workflow, valid_id, validate_payload};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::published_apps::{bearer_token, tokens_match};
use crate::run_annotations::{
    RunAnnotation, RunTimeSaved, Vote, clean_metadata_key, clean_metadata_value, clean_tag,
};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::webhook_options::{WebhookAuth, WebhookOptions};
use crate::workflow_nodes::{
    ScheduleSpec, fires_once, jitter_ms, next_due_ms, next_fire_ms, one_shot_due, parse_schedule,
    same_one_shot_schedule, split_jitter, upcoming_due_ms, upcoming_fire_ms, valid_http_method,
    valid_webhook_path,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const SCHEMA_VERSION: i64 = 42;
const _: () = assert!(SCHEMA_VERSION > crate::studio_budget::SCHEMA_VERSION);

const MAX_PREVIEW: usize = 480;
pub(crate) const MAX_HISTORY: u32 = 100;
const DEFAULT_HISTORY: u32 = 40;
static ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS trigger_registrations (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    workflow_name TEXT NOT NULL,
    node_id TEXT NOT NULL,
    trigger_type TEXT NOT NULL CHECK(trigger_type IN ('webhook','schedule','manual')),
    webhook_path TEXT UNIQUE,
    http_method TEXT NOT NULL DEFAULT 'POST',
    auth_env_var TEXT,
    schedule_expr TEXT,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    last_triggered_at INTEGER,
    trigger_count INTEGER NOT NULL DEFAULT 0 CHECK(trigger_count >= 0),
    workflow_json TEXT NOT NULL,
    next_run_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at),
    UNIQUE(workspace_id, workflow_id, node_id)
);
CREATE INDEX IF NOT EXISTS trigger_registrations_workspace
    ON trigger_registrations(workspace_id, trigger_type, enabled);
CREATE INDEX IF NOT EXISTS trigger_registrations_due
    ON trigger_registrations(enabled, trigger_type, next_run_at);
CREATE TABLE IF NOT EXISTS trigger_events (
    id TEXT PRIMARY KEY,
    registration_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    trigger_type TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('succeeded','failed','rejected')),
    run_id INTEGER,
    payload_preview TEXT,
    error_message TEXT,
    duration_ms INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS trigger_events_registration
    ON trigger_events(registration_id, created_at DESC);
CREATE INDEX IF NOT EXISTS trigger_events_workspace
    ON trigger_events(workspace_id, created_at DESC);
PRAGMA user_version=42;
";

pub(crate) fn migrate_publication_pins(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('trigger_registrations') WHERE name='publication_revision')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch(
            "ALTER TABLE trigger_registrations ADD COLUMN publication_revision INTEGER;",
        )?;
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TriggerRegistration {
    pub id: String,
    pub workspace_id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub node_id: String,
    pub trigger_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_path: Option<String>,
    pub http_method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_env_var: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_expr: Option<String>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_triggered_at: Option<i64>,
    pub trigger_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publication_revision: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    pub recent_event_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TriggerEvent {
    pub id: String,
    pub registration_id: String,
    pub workspace_id: String,
    pub trigger_type: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload_preview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    pub created_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunHistoryItem {
    pub run_id: i64,
    pub workflow_id: String,
    pub workflow_name: String,
    pub trigger_type: String,
    pub status: String,
    pub state: String,
    pub duration_ms: i64,
    pub total_cost_usd: f64,
    pub node_count: i64,
    pub created_at: i64,
    pub annotation: RunAnnotation,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerSyncRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub workflow: Option<Workflow>,
    #[serde(default)]
    pub publication_revision: Option<i64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerRegisterRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub workflow_id: String,
    #[serde(default)]
    pub workflow_name: Option<String>,
    pub node_id: String,
    pub trigger_type: String,
    #[serde(default)]
    pub webhook_path: Option<String>,
    #[serde(default)]
    pub http_method: Option<String>,
    #[serde(default)]
    pub auth_env_var: Option<String>,
    #[serde(default)]
    pub schedule_expr: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub workflow: Option<Workflow>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerPatch {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub webhook_path: Option<String>,
    #[serde(default)]
    pub schedule_expr: Option<String>,
    #[serde(default)]
    pub auth_env_var: Option<String>,
    #[serde(default)]
    pub http_method: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerTestRequest {
    #[serde(default)]
    pub payload: Option<Value>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerTickRequest {
    #[serde(default)]
    pub now_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct TriggerEventDraft<'a> {
    pub status: &'a str,
    pub run_id: Option<i64>,
    pub preview: Option<&'a str>,
    pub error: Option<&'a str>,
    pub duration_ms: Option<i64>,
}

/// What a list of runs is narrowed by. Every part is applied by the
/// database, so the newest `limit` runs that match are returned however far
/// back they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryQuery {
    pub workspace_id: Option<String>,
    /// `succeeded`, `failed` (dead letter or cancelled), or a run state.
    pub status: Option<String>,
    pub trigger_type: Option<String>,
    pub workflow_id: Option<String>,
    /// Started at or after this instant (milliseconds).
    pub started_after: Option<i64>,
    /// Started before this instant (milliseconds).
    pub started_before: Option<i64>,
    /// What was said of the run; `none` for the runs nobody has judged.
    pub vote: Option<Vote>,
    pub tag: Option<String>,
    pub metadata_key: Option<String>,
    pub metadata_value: Option<String>,
    /// Only runs older than this run id: the last id of the page before.
    pub before: Option<i64>,
    pub limit: Option<u32>,
}

/// The states a run can be listed by, and `failed` for the two it ends badly in.
const HISTORY_STATUSES: [&str; 7] = [
    "succeeded",
    "failed",
    "queued",
    "running",
    "waiting_human",
    "dead_letter",
    "cancelled",
];

#[derive(Clone, Debug, Serialize)]
pub struct TriggerFireResult {
    pub ok: bool,
    pub run_id: i64,
    pub status: String,
    pub outputs: Value,
    pub duration_ms: i64,
    pub registration_id: String,
    pub trigger_type: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TriggerTickResult {
    pub fired: Vec<TriggerFireResult>,
    pub skipped: u32,
    pub now_ms: i64,
}

#[derive(Clone, Debug)]
pub struct PreparedFire {
    pub registration: TriggerRegistration,
    pub workflow_id: String,
    pub input: Payload,
    pub preview: String,
    pub live: bool,
    /// When the caller of a webhook is answered.
    pub response_mode: crate::webhook_response::ResponseMode,
    /// The workflow's `respond` steps, in document order.
    pub respond_nodes: Vec<String>,
    /// Files stored for this fire and held by a receipt until its run is
    /// queued: the call that queues the run lets the receipts go.
    pub held_files: Vec<String>,
}

/// What a call is refused with when its webhook is not, after its body was
/// read, what it was when the caller was let in.
pub const WEBHOOK_CHANGED: &str = "the webhook changed while the call was being read";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    add_column(
        tx,
        "runs",
        "trigger_source",
        "TEXT NOT NULL DEFAULT 'manual'",
    )?;
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

fn add_column(tx: &Transaction<'_>, table: &str, column: &str, decl: &str) -> Result<()> {
    if !table_exists(tx, table)? || has_column(tx, table, column)? {
        return Ok(());
    }
    tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
    Ok(())
}

fn table_exists(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let mut statement = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn parse_trigger_schedule(expression: &str) -> Result<i64> {
    let expression = expression.trim();
    let (line, _) = split_jitter(expression)?;
    if let Some(rest) = line.strip_prefix("interval:") {
        let seconds: i64 = rest
            .trim()
            .parse()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| Error::Invalid("interval:N requires a positive second count".into()))?;
        let millis = seconds.saturating_mul(1_000);
        if !(1_000..=31_536_000_000).contains(&millis) {
            return Err(Error::Invalid(
                "interval must be between 1 second and 365 days".into(),
            ));
        }
        return Ok(millis);
    }
    parse_schedule(expression)?;
    Ok(0)
}

pub fn next_trigger_fire_ms(expression: &str, after_ms: i64) -> Result<i64> {
    let expression = expression.trim();
    if expression.starts_with("interval:") {
        let interval = parse_trigger_schedule(expression)?;
        return Ok(after_ms.saturating_add(interval));
    }
    next_fire_ms(expression, after_ms)
}

/// The next time a trigger's schedule fires after `after_ms`; none for a
/// one-shot time that is not ahead any more.
pub fn upcoming_trigger_fire_ms(expression: &str, after_ms: i64) -> Result<Option<i64>> {
    let expression = expression.trim();
    if expression.starts_with("interval:") {
        return next_trigger_fire_ms(expression, after_ms).map(Some);
    }
    upcoming_fire_ms(expression, after_ms)
}

/// What a trigger's jitter is drawn from: the place of its node, which a
/// save of the workflow does not change.
fn jitter_key(workspace_id: &str, workflow_id: &str, node_id: &str) -> String {
    format!("trigger\n{workspace_id}\n{workflow_id}\n{node_id}")
}

/// When the trigger kept under `key` is next due after `after_ms`: its
/// schedule's next time, moved later by its `jitter:` if it has one.
fn next_trigger_due_ms(key: &str, expression: &str, after_ms: i64) -> Result<i64> {
    match jitter_ms(expression) {
        Some(_) => next_due_ms(key, expression, after_ms),
        None => next_trigger_fire_ms(expression, after_ms),
    }
}

/// `next_trigger_due_ms`, with none for a one-shot time that is not ahead
/// any more.
fn upcoming_trigger_due_ms(key: &str, expression: &str, after_ms: i64) -> Result<Option<i64>> {
    match jitter_ms(expression) {
        Some(_) => upcoming_due_ms(key, expression, after_ms),
        None => upcoming_trigger_fire_ms(expression, after_ms),
    }
}

pub fn schedule_preview(expression: &str, next_run_at: Option<i64>) -> String {
    let human = human_schedule(expression);
    match next_run_at {
        Some(next) => format!("{human} · next {}", iso_utc(next)),
        None => human,
    }
}

fn human_schedule(expression: &str) -> String {
    let expression = expression.trim();
    if let Ok((line, Some(_))) = split_jitter(expression) {
        let length = expression.rsplit("jitter:").next().unwrap_or_default();
        return format!("{}, each time up to {length} later", human_schedule(line));
    }
    let canonical = crate::schedule_phrases::canonical(expression);
    let expression = canonical.as_ref();
    if let Some(rest) = expression.strip_prefix("@every ") {
        return format!("every {rest}");
    }
    if let Some(rest) = expression.strip_prefix("interval:") {
        return format!("every {rest}s");
    }
    if expression == "0 9 * * *" {
        return "daily 09:00 UTC".into();
    }
    if let Ok(ScheduleSpec::Once(at)) = parse_schedule(expression) {
        return format!("once at {}", iso_utc(at));
    }
    if let Some(rest) = expression.strip_prefix("in:") {
        return format!("once, {} after it was set", rest.trim());
    }
    // `TZ=America/Sao_Paulo 0 9 * * *` reads better with the zone last.
    let zoned = expression
        .strip_prefix("CRON_TZ=")
        .or_else(|| expression.strip_prefix("TZ="))
        .and_then(|rest| rest.split_once(char::is_whitespace));
    match zoned {
        Some((zone, line)) => format!("cron {} ({zone})", line.trim_start()),
        None => format!("cron {expression}"),
    }
}

fn iso_utc(ms: i64) -> String {
    let secs = ms.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let hour = tod / 3_600;
    let minute = (tod % 3_600) / 60;
    let second = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

fn new_id(prefix: &str, now: i64) -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{now}-{seq}")
}

fn bool_from_int(value: i64) -> bool {
    value != 0
}

fn registration_from_row(row: &Row<'_>) -> rusqlite::Result<TriggerRegistration> {
    let enabled = bool_from_int(row.get::<_, i64>(10)?);
    let schedule_expr: Option<String> = row.get(9)?;
    let next_run_at: Option<i64> = row.get(14)?;
    let webhook_path: Option<String> = row.get(6)?;
    let trigger_type: String = row.get(5)?;
    Ok(TriggerRegistration {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        workflow_id: row.get(2)?,
        workflow_name: row.get(3)?,
        node_id: row.get(4)?,
        trigger_type: trigger_type.clone(),
        webhook_url: webhook_path
            .as_ref()
            .map(|path| format!("/api/webhooks/{path}")),
        webhook_path,
        http_method: row.get(7)?,
        auth_env_var: row.get(8)?,
        next_run_preview: schedule_expr.as_deref().map(|expr| {
            let preview = schedule_preview(expr, next_run_at);
            // A one-shot time that fired, or was already behind when it was saved.
            if enabled && next_run_at.is_none() && fires_once(expr) {
                format!("{preview} · no further run")
            } else {
                preview
            }
        }),
        schedule_expr,
        enabled,
        last_triggered_at: row.get(11)?,
        trigger_count: row.get(12)?,
        next_run_at,
        recent_event_count: 0,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        publication_revision: row.get(17)?,
    })
}

const REGISTRATION_COLUMNS: &str = "id,workspace_id,workflow_id,workflow_name,node_id,trigger_type,webhook_path,http_method,auth_env_var,schedule_expr,enabled,last_triggered_at,trigger_count,workflow_json,next_run_at,created_at,updated_at,publication_revision";

fn event_from_row(row: &Row<'_>) -> rusqlite::Result<TriggerEvent> {
    Ok(TriggerEvent {
        id: row.get(0)?,
        registration_id: row.get(1)?,
        workspace_id: row.get(2)?,
        trigger_type: row.get(3)?,
        status: row.get(4)?,
        run_id: row.get(5)?,
        payload_preview: row.get(6)?,
        error_message: row.get(7)?,
        duration_ms: row.get(8)?,
        created_at: row.get(9)?,
    })
}

fn validate_auth_env(name: Option<&str>) -> Result<Option<String>> {
    let Some(name) = name.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if !valid_env_name(name) {
        return Err(Error::Invalid(
            "auth_env_var must be an uppercase environment variable name".into(),
        ));
    }
    Ok(Some(name.to_owned()))
}

fn validate_webhook_path(path: &str) -> Result<String> {
    let path = path.trim().trim_matches('/');
    if !valid_webhook_path(path) {
        return Err(Error::Invalid("invalid webhook path".into()));
    }
    Ok(path.to_owned())
}

fn sanitize_text(value: &str) -> String {
    if contains_secret_material(value) {
        "[redacted]".into()
    } else {
        value.chars().take(MAX_PREVIEW).collect()
    }
}

pub fn sanitize_headers(headers: &[(String, String)]) -> Map<String, Value> {
    let mut clean = Map::new();
    for (name, value) in headers {
        let key = name.to_ascii_lowercase();
        if matches!(
            key.as_str(),
            "authorization"
                | "cookie"
                | "set-cookie"
                | "x-reddington-secret"
                | "x-api-key"
                | "proxy-authorization"
        ) || contains_secret_material(name)
            || contains_secret_material(value)
        {
            continue;
        }
        clean.insert(key, json!(sanitize_text(value)));
    }
    clean
}

pub fn parse_query(raw: Option<&str>) -> Map<String, Value> {
    let mut query = Map::new();
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return query;
    };
    for pair in raw.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.is_empty() || contains_secret_material(key) {
            continue;
        }
        // What the sender wrote, not its encoding: `name=Jo%C3%A3o` is "João".
        let key = percent_decode(&key.replace('+', " "));
        if key.is_empty() || contains_secret_material(&key) {
            continue;
        }
        query.insert(
            key,
            json!(sanitize_text(&percent_decode(&value.replace('+', " ")))),
        );
    }
    query
}

pub fn parse_body(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return json!({});
    }
    if let Ok(value) = serde_json::from_slice::<Value>(bytes) {
        return redact_json(&value);
    }
    json!(sanitize_text(&String::from_utf8_lossy(bytes)))
}

/// The body as the text that was sent, for a trigger that asks for it raw.
/// A body that reads as carrying a credential is not kept, as everywhere else.
pub fn raw_body(bytes: &[u8]) -> Value {
    Value::String(crate::workspace_knowledge::redact_secrets(
        &String::from_utf8_lossy(bytes),
    ))
}

/// Hands on what a verified token claims, as `webhook.jwt`.
pub fn attach_claims(input: &mut Payload, claims: Map<String, Value>) {
    if let Some(Value::Object(webhook)) = input.get_mut("webhook") {
        webhook.insert("jwt".into(), redact_json(&Value::Object(claims)));
    }
}

fn redact_json(value: &Value) -> Value {
    match value {
        Value::String(text) if contains_secret_material(text) => json!("[redacted]"),
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| {
                    if contains_secret_material(key) {
                        (key.clone(), json!("[redacted]"))
                    } else {
                        (key.clone(), redact_json(item))
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn webhook_payload(
    path: &str,
    method: &str,
    headers: Map<String, Value>,
    query: Map<String, Value>,
    body: Value,
    extra: Option<Value>,
) -> Result<Payload> {
    let mut input = Payload::new();
    input.insert(
        "webhook".into(),
        json!({
            "path": path,
            "method": method,
            "headers": headers,
            "query": query,
            "body": body,
        }),
    );
    let inbound = extra.unwrap_or_else(|| match &body {
        Value::Object(map) => Value::Object(map.clone()),
        other => json!({ "body": other }),
    });
    input.insert("input".into(), inbound.clone());
    if let Value::Object(map) = inbound {
        for (key, value) in map {
            if key != "webhook" && key != "input" && key != "trigger" {
                input.entry(key).or_insert(value);
            }
        }
    }
    validate_payload(&input)?;
    Ok(input)
}

pub fn schedule_payload(expression: &str, now: i64, extra: Option<Value>) -> Result<Payload> {
    let mut input = Payload::new();
    input.insert(
        "schedule".into(),
        json!({
            "expr": expression,
            "fired_at": now,
        }),
    );
    let inbound = extra.unwrap_or_else(|| json!({ "scheduled": true }));
    input.insert("input".into(), inbound.clone());
    if let Value::Object(map) = inbound {
        for (key, value) in map {
            if key != "schedule" && key != "input" && key != "trigger" {
                input.entry(key).or_insert(value);
            }
        }
    }
    validate_payload(&input)?;
    Ok(input)
}

/// What a call brought to sign in with. `signed` is the signature header
/// and the body it signs; before the body is read there is none, and a
/// trigger that signs callers in by signature lets nobody in.
#[derive(Clone, Copy, Default)]
pub struct WebhookProof<'a> {
    pub secret_header: Option<&'a str>,
    pub authorization: Option<&'a str>,
    pub signed: Option<(Option<&'a str>, &'a [u8])>,
    /// The header the Slack form carries the signed time in, when the call
    /// brought one.
    pub signed_time: Option<&'a str>,
}

/// Lets the call in or not. With JWT sign-in, also what the token claims.
pub fn authorize_webhook(
    registration: &TriggerRegistration,
    options: &crate::webhook_options::WebhookOptions,
    proof: WebhookProof<'_>,
    now_ms: i64,
) -> Result<Option<Map<String, Value>>> {
    let auth = options.auth;
    let WebhookProof {
        secret_header,
        authorization,
        signed,
        signed_time,
    } = proof;
    let Some(name) = registration.auth_env_var.as_deref() else {
        // Basic, JWT and signature sign-in are refused at save without a
        // variable; a registration that still names none lets nobody in
        // under them.
        return match auth {
            WebhookAuth::Secret => Ok(None),
            _ => Err(Error::Forbidden),
        };
    };
    let expected = std::env::var(name).unwrap_or_default();
    if expected.is_empty() {
        return Err(Error::Forbidden);
    }
    match auth {
        WebhookAuth::Secret => {
            let provided = secret_header
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .or_else(|| bearer_token(authorization));
            provided
                .is_some_and(|provided| tokens_match(&expected, provided))
                .then_some(None)
                .ok_or(Error::Forbidden)
        }
        WebhookAuth::Basic => crate::webhook_options::basic_matches(&expected, authorization)
            .then_some(None)
            .ok_or(Error::Forbidden),
        WebhookAuth::Jwt => bearer_token(authorization)
            .and_then(|token| {
                crate::webhook_options::jwt_claims(expected.as_bytes(), token, now_ms / 1_000)
            })
            .map(Some)
            .ok_or(Error::Forbidden),
        // Which form the caller must sign in is the trigger's to say, never the call's.
        WebhookAuth::Signature => signed
            .is_some_and(|(sent, body)| match options.signature_time {
                None => crate::webhook_options::signature_matches(expected.as_bytes(), sent, body),
                Some(form) => crate::webhook_options::timed_signature_matches(
                    form,
                    expected.as_bytes(),
                    sent,
                    signed_time,
                    body,
                    now_ms.div_euclid(1_000),
                ),
            })
            .then_some(None)
            .ok_or(Error::Forbidden),
    }
}

fn preview_payload(input: &Payload) -> String {
    let encoded = serde_json::to_string(input).unwrap_or_else(|_| "{}".into());
    sanitize_text(&encoded)
}

fn workflow_json(workflow: &Workflow) -> Result<String> {
    serde_json::to_string(workflow).map_err(|_| Error::Invalid("invalid workflow JSON".into()))
}

fn validate_trigger_source(source: &str) -> Result<()> {
    if matches!(
        source,
        "manual" | "webhook" | "schedule" | "api" | "app" | "mcp"
    ) {
        Ok(())
    } else {
        Err(Error::Invalid("invalid trigger source".into()))
    }
}

impl SqliteStore {
    pub fn list_trigger_registrations(
        &self,
        workspace_id: Option<&str>,
    ) -> Result<Vec<TriggerRegistration>> {
        let mut items = if let Some(workspace_id) = workspace_id {
            let workspace_id = resolve_workspace_id(Some(workspace_id))?;
            let mut statement = self.connection.prepare(&format!(
                "SELECT {REGISTRATION_COLUMNS} FROM trigger_registrations
                 WHERE workspace_id=?1 ORDER BY updated_at DESC, id"
            ))?;
            let rows = statement.query_map([workspace_id], registration_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut statement = self.connection.prepare(&format!(
                "SELECT {REGISTRATION_COLUMNS} FROM trigger_registrations
                 ORDER BY updated_at DESC, id"
            ))?;
            let rows = statement.query_map([], registration_from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for item in &mut items {
            item.recent_event_count = self.connection.query_row(
                "SELECT COUNT(*) FROM trigger_events WHERE registration_id=?1",
                [&item.id],
                |row| row.get(0),
            )?;
        }
        Ok(items)
    }

    pub fn trigger_registration(&self, id: &str) -> Result<TriggerRegistration> {
        Self::read_trigger_registration(&self.connection, id)
    }

    fn read_trigger_registration(connection: &Connection, id: &str) -> Result<TriggerRegistration> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid trigger id".into()));
        }
        let mut item = connection
            .query_row(
                &format!("SELECT {REGISTRATION_COLUMNS} FROM trigger_registrations WHERE id=?1"),
                [id],
                registration_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        item.recent_event_count = connection.query_row(
            "SELECT COUNT(*) FROM trigger_events WHERE registration_id=?1",
            [id],
            |row| row.get(0),
        )?;
        Ok(item)
    }

    pub fn trigger_registration_by_path(&self, path: &str) -> Result<TriggerRegistration> {
        let path = validate_webhook_path(path)?;
        self.connection
            .query_row(
                &format!(
                    "SELECT {REGISTRATION_COLUMNS} FROM trigger_registrations WHERE webhook_path=?1"
                ),
                [path],
                registration_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn stored_workflow_json(&self, id: &str) -> Result<String> {
        Self::read_stored_workflow_json(&self.connection, id)
    }

    fn read_stored_workflow_json(connection: &Connection, id: &str) -> Result<String> {
        connection
            .query_row(
                "SELECT workflow_json FROM trigger_registrations WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn sync_workflow_triggers(
        &mut self,
        workspace_id: &str,
        workflow: &Workflow,
        now: i64,
    ) -> Result<Vec<TriggerRegistration>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        workflow.validate_manual()?;
        if WorkflowStore::revision(self, &workflow.id, None).is_err() {
            return Err(Error::Invalid(
                "save the workflow revision before registering triggers".into(),
            ));
        }
        let snapshot = workflow_json(workflow)?;
        let mut registered = Vec::new();
        for node in &workflow.nodes {
            if node.kind != crate::model::NodeKind::Trigger {
                continue;
            }
            let binding = node.trigger.clone().unwrap_or_default();
            binding.validate()?;
            registered.push(self.upsert_trigger_registration(
                &workspace_id,
                workflow,
                &node.id,
                binding.trigger_type.as_str(),
                binding.path.as_deref(),
                binding.method.as_deref(),
                binding.secret_env.as_deref(),
                binding.schedule.as_deref(),
                true,
                &snapshot,
                now,
            )?);
        }
        Ok(registered)
    }

    pub fn ensure_test_trigger_registration(
        &mut self,
        workspace: &str,
        workflow_id: &str,
        node_id: &str,
        now: i64,
    ) -> Result<TriggerRegistration> {
        let workspace = resolve_workspace_id(Some(workspace))?;
        self.require_workspace(&workspace)?;
        let tx = self.write()?;
        if Self::read_workflow_workspace_id(&tx, workflow_id)? != workspace {
            return Err(Error::NotFound);
        }
        let existing: Option<String> = tx.query_row(
            "SELECT id FROM trigger_registrations WHERE workspace_id=?1 AND workflow_id=?2 AND node_id=?3",
            params![workspace, workflow_id, node_id],
            |row| row.get(0),
        ).optional()?;
        if let Some(id) = existing {
            return Self::read_trigger_registration(&tx, &id);
        }
        let saved = crate::sqlite::revision(&tx, workflow_id, None)?.workflow;
        let node = saved
            .node(node_id)
            .filter(|node| node.kind == crate::model::NodeKind::Trigger)
            .ok_or(Error::NotFound)?;
        let binding = node.trigger.clone().unwrap_or_default();
        binding.validate()?;
        let (id, created) = Self::upsert_trigger_in(
            &tx,
            &workspace,
            &saved,
            node_id,
            binding.trigger_type.as_str(),
            binding.path.as_deref(),
            binding.method.as_deref(),
            binding.secret_env.as_deref(),
            binding.schedule.as_deref(),
            false,
            &workflow_json(&saved)?,
            None,
            now,
        )?;
        tx.commit()?;
        let registration = self.trigger_registration(&id)?;
        if created {
            self.audit_trigger_registration(&registration, now);
        }
        Ok(registration)
    }

    pub fn publish_trigger_revision(
        &mut self,
        workspace: &str,
        workflow_id: &str,
        requested: i64,
        now: i64,
    ) -> Result<Vec<TriggerRegistration>> {
        let workspace = resolve_workspace_id(Some(workspace))?;
        self.require_workspace(&workspace)?;
        let tx = self.write()?;
        let selected = crate::sqlite::revision(&tx, workflow_id, None)?;
        if selected.revision != requested {
            return Err(Error::Conflict(
                "workflow revision changed before publication".into(),
            ));
        }
        if Self::read_workflow_workspace_id(&tx, workflow_id)? != workspace {
            return Err(Error::NotFound);
        }
        let workflow = selected.workflow;
        workflow.validate_manual()?;
        if crate::permission::workflow_blocks_execution(&workflow) {
            return Err(Error::Invalid(
                "a plan-only workflow cannot publish triggers".into(),
            ));
        }
        let snapshot = workflow_json(&workflow)?;
        let nodes: Vec<_> = workflow
            .nodes
            .iter()
            .filter(|node| node.kind == crate::model::NodeKind::Trigger)
            .collect();
        let ids: Vec<_> = nodes.iter().map(|node| node.id.as_str()).collect();
        tx.execute(
            "UPDATE trigger_registrations SET enabled=0,webhook_path=NULL,next_run_at=NULL,updated_at=MAX(updated_at,?3)
             WHERE workspace_id=?1 AND workflow_id=?2
               AND node_id NOT IN (SELECT value FROM json_each(?4))",
            params![workspace, workflow_id, now, crate::sqlite::encode(&ids)?],
        )?;
        let mut written = Vec::with_capacity(nodes.len());
        for node in nodes {
            let binding = node.trigger.clone().unwrap_or_default();
            binding.validate()?;
            let registered = Self::upsert_trigger_in(
                &tx,
                &workspace,
                &workflow,
                &node.id,
                binding.trigger_type.as_str(),
                binding.path.as_deref(),
                binding.method.as_deref(),
                binding.secret_env.as_deref(),
                binding.schedule.as_deref(),
                true,
                &snapshot,
                Some(requested),
                now,
            )?;
            written.push(registered);
        }
        tx.commit()?;
        let mut registrations = Vec::with_capacity(written.len());
        for (id, created) in written {
            let registration = self.trigger_registration(&id)?;
            if created {
                self.audit_trigger_registration(&registration, now);
            }
            registrations.push(registration);
        }
        Ok(registrations)
    }

    pub fn unpublish_trigger_revision(
        &mut self,
        workspace: &str,
        workflow: &str,
        expected: i64,
        now: i64,
    ) -> Result<()> {
        let workspace = resolve_workspace_id(Some(workspace))?;
        let tx = self.write()?;
        if Self::read_workflow_workspace_id(&tx, workflow)? != workspace {
            return Err(Error::NotFound);
        }
        let current: Option<i64> = tx.query_row(
            "SELECT MAX(publication_revision) FROM trigger_registrations
             WHERE workspace_id=?1 AND workflow_id=?2 AND enabled=1",
            params![workspace, workflow],
            |row| row.get(0),
        )?;
        if current != Some(expected) {
            return Err(Error::Conflict(
                "trigger publication changed before it was paused".into(),
            ));
        }
        tx.execute(
            "UPDATE trigger_registrations SET enabled=0,next_run_at=NULL,updated_at=MAX(updated_at,?3)
             WHERE workspace_id=?1 AND workflow_id=?2 AND publication_revision=?4",
            params![workspace, workflow, now, expected],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn register_trigger(
        &mut self,
        request: TriggerRegisterRequest,
        now: i64,
    ) -> Result<TriggerRegistration> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        if !valid_id(&request.workflow_id) || !valid_id(&request.node_id) {
            return Err(Error::Invalid("invalid workflow or node id".into()));
        }
        let workflow = if let Some(workflow) = request.workflow {
            workflow
        } else {
            WorkflowStore::revision(self, &request.workflow_id, None)?.workflow
        };
        if workflow.id != request.workflow_id {
            return Err(Error::Invalid("workflow id mismatch".into()));
        }
        let snapshot = workflow_json(&workflow)?;
        let name = request
            .workflow_name
            .unwrap_or_else(|| workflow.name.clone());
        let mut workflow = workflow;
        workflow.name = name;
        self.upsert_trigger_registration(
            &workspace_id,
            &workflow,
            &request.node_id,
            &request.trigger_type,
            request.webhook_path.as_deref(),
            request.http_method.as_deref(),
            request.auth_env_var.as_deref(),
            request.schedule_expr.as_deref(),
            request.enabled.unwrap_or(true),
            &snapshot,
            now,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_trigger_registration(
        &mut self,
        workspace_id: &str,
        workflow: &Workflow,
        node_id: &str,
        trigger_type: &str,
        webhook_path: Option<&str>,
        http_method: Option<&str>,
        auth_env_var: Option<&str>,
        schedule_expr: Option<&str>,
        enabled: bool,
        snapshot: &str,
        now: i64,
    ) -> Result<TriggerRegistration> {
        let tx = self.write()?;
        let pinned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM trigger_registrations
             WHERE workspace_id=?1 AND workflow_id=?2 AND publication_revision IS NOT NULL)",
            params![workspace_id, workflow.id],
            |row| row.get(0),
        )?;
        if pinned {
            return Err(Error::Conflict(
                "publish a saved revision to update these triggers".into(),
            ));
        }
        let (id, created) = Self::upsert_trigger_in(
            &tx,
            workspace_id,
            workflow,
            node_id,
            trigger_type,
            webhook_path,
            http_method,
            auth_env_var,
            schedule_expr,
            enabled,
            snapshot,
            None,
            now,
        )?;
        tx.commit()?;
        let registration = self.trigger_registration(&id)?;
        if created {
            self.audit_trigger_registration(&registration, now);
        }
        Ok(registration)
    }

    fn audit_trigger_registration(&mut self, registration: &TriggerRegistration, now: i64) {
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &registration.workspace_id,
                entity_type: "trigger",
                entity_id: &registration.id,
                entity_name: &registration.workflow_name,
                action: "create",
                summary: "Registered workflow trigger",
                metadata: serde_json::json!({
                    "trigger_type": registration.trigger_type,
                    "enabled": registration.enabled,
                }),
            },
            now,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn upsert_trigger_in(
        tx: &rusqlite::Transaction<'_>,
        workspace_id: &str,
        workflow: &Workflow,
        node_id: &str,
        trigger_type: &str,
        webhook_path: Option<&str>,
        http_method: Option<&str>,
        auth_env_var: Option<&str>,
        schedule_expr: Option<&str>,
        enabled: bool,
        snapshot: &str,
        publication_revision: Option<i64>,
        now: i64,
    ) -> Result<(String, bool)> {
        if !matches!(trigger_type, "webhook" | "schedule" | "manual") {
            return Err(Error::Invalid("invalid trigger type".into()));
        }
        if !valid_id(node_id) {
            return Err(Error::Invalid("invalid node id".into()));
        }
        let method = http_method.unwrap_or("POST").to_ascii_uppercase();
        if trigger_type == "webhook" && !valid_http_method(&method) {
            return Err(Error::Invalid("invalid webhook HTTP method".into()));
        }
        let path = if trigger_type == "webhook" {
            Some(validate_webhook_path(webhook_path.ok_or_else(|| {
                Error::Invalid("webhook triggers require a path".into())
            })?)?)
        } else {
            None
        };
        let auth = if trigger_type == "webhook" {
            validate_auth_env(auth_env_var)?
        } else {
            None
        };
        let schedule = if trigger_type == "schedule" {
            let expr = schedule_expr
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| Error::Invalid("schedule triggers require an expression".into()))?;
            // A line that names no zone is registered in the workflow's.
            let expr = crate::workflow_zone::scheduled(expr, workflow.time_zone.as_deref());
            parse_trigger_schedule(&expr)?;
            Some(expr.into_owned())
        } else {
            None
        };
        if let Some(path) = &path {
            let conflict: Option<String> = tx.query_row(
                    "SELECT id FROM trigger_registrations
                     WHERE webhook_path=?1 AND NOT (workspace_id=?2 AND workflow_id=?3 AND node_id=?4)",
                    params![path, workspace_id, workflow.id, node_id],
                    |row| row.get(0),
                )
                .optional()?;
            if conflict.is_some() {
                return Err(Error::Conflict("webhook path is already registered".into()));
            }
        }
        let next_run = match (&schedule, enabled) {
            // A one-shot time that is behind has nothing ahead. If it is
            // still waiting to fire (the server was down at its time), the
            // same line saved again leaves it waiting. `in:` counts from when
            // the line is first set here, not from each save of it.
            (Some(expr), true) => match upcoming_trigger_due_ms(
                &jitter_key(workspace_id, &workflow.id, node_id),
                expr,
                now,
            )? {
                Some(next) => Some(next),
                None => {
                    let kept = tx
                        .query_row(
                            "SELECT schedule_expr,next_run_at FROM trigger_registrations
                             WHERE workspace_id=?1 AND workflow_id=?2 AND node_id=?3
                               AND enabled=1 AND trigger_type='schedule'",
                            params![workspace_id, workflow.id, node_id],
                            |row| {
                                Ok((
                                    row.get::<_, Option<String>>(0)?,
                                    row.get::<_, Option<i64>>(1)?,
                                ))
                            },
                        )
                        .optional()?
                        .filter(|(line, _)| same_one_shot_schedule(line.as_deref(), expr))
                        .map(|(_, next)| next);
                    one_shot_due(expr, kept, now)
                }
            },
            _ => None,
        };
        let existing: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT id,publication_revision FROM trigger_registrations
                 WHERE workspace_id=?1 AND workflow_id=?2 AND node_id=?3",
                params![workspace_id, workflow.id, node_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((id, pinned)) = existing {
            if pinned.is_some() && publication_revision.is_none() {
                return Err(Error::Conflict(
                    "publish a saved revision to update this trigger".into(),
                ));
            }
            tx.execute(
                "UPDATE trigger_registrations SET
                    workflow_name=?2, trigger_type=?3, webhook_path=?4, http_method=?5,
                    auth_env_var=?6, schedule_expr=?7, enabled=?8, workflow_json=?9,
                    next_run_at=?10, updated_at=?11, publication_revision=?12
                 WHERE id=?1",
                params![
                    id,
                    workflow.name,
                    trigger_type,
                    path,
                    method,
                    auth,
                    schedule,
                    i64::from(enabled),
                    snapshot,
                    next_run,
                    now,
                    publication_revision
                ],
            )?;
            return Ok((id, false));
        }
        let id = new_id("trg", now);
        tx.execute(
            "INSERT INTO trigger_registrations(
                id,workspace_id,workflow_id,workflow_name,node_id,trigger_type,webhook_path,
                http_method,auth_env_var,schedule_expr,enabled,last_triggered_at,trigger_count,
                workflow_json,next_run_at,created_at,updated_at,publication_revision
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,NULL,0,?12,?13,?14,?14,?15)",
            params![
                id,
                workspace_id,
                workflow.id,
                workflow.name,
                node_id,
                trigger_type,
                path,
                method,
                auth,
                schedule,
                i64::from(enabled),
                snapshot,
                next_run,
                now,
                publication_revision
            ],
        )?;
        Ok((id, true))
    }

    pub fn patch_trigger(
        &mut self,
        id: &str,
        patch: TriggerPatch,
        now: i64,
    ) -> Result<TriggerRegistration> {
        // The scheduler can use a different connection. A consumed deadline
        // must be read after acquiring SQLite's write reservation.
        let tx = self.write()?;
        let current = Self::read_trigger_registration(&tx, id)?;
        if current.publication_revision.is_some()
            && (patch.webhook_path.is_some()
                || patch.http_method.is_some()
                || patch.auth_env_var.is_some()
                || patch.schedule_expr.is_some())
        {
            return Err(Error::Conflict(
                "publish the edited workflow revision to update this trigger".into(),
            ));
        }
        let enabled = patch.enabled.unwrap_or(current.enabled);
        let method = patch
            .http_method
            .as_deref()
            .unwrap_or(&current.http_method)
            .to_ascii_uppercase();
        if current.trigger_type == "webhook" && !valid_http_method(&method) {
            return Err(Error::Invalid("invalid webhook HTTP method".into()));
        }
        let path = if current.trigger_type == "webhook" {
            Some(validate_webhook_path(
                patch
                    .webhook_path
                    .as_deref()
                    .or(current.webhook_path.as_deref())
                    .unwrap_or(""),
            )?)
        } else {
            None
        };
        let auth = if current.trigger_type == "webhook" {
            if patch.auth_env_var.is_some() {
                validate_auth_env(patch.auth_env_var.as_deref())?
            } else {
                current.auth_env_var.clone()
            }
        } else {
            None
        };
        let schedule = if current.trigger_type == "schedule" {
            let expr = patch
                .schedule_expr
                .as_deref()
                .or(current.schedule_expr.as_deref())
                .ok_or_else(|| Error::Invalid("schedule triggers require an expression".into()))?;
            // A new line follows the zone the workflow had when it was registered.
            let zone = crate::workflow_zone::named(&Self::read_stored_workflow_json(&tx, id)?);
            let expr = crate::workflow_zone::scheduled(expr.trim(), zone.as_deref());
            parse_trigger_schedule(&expr)?;
            Some(expr.into_owned())
        } else {
            None
        };
        if let Some(path) = &path {
            let conflict: Option<String> = tx
                .query_row(
                    "SELECT id FROM trigger_registrations WHERE webhook_path=?1 AND id<>?2",
                    params![path, id],
                    |row| row.get(0),
                )
                .optional()?;
            if conflict.is_some() {
                return Err(Error::Conflict("webhook path is already registered".into()));
            }
        }
        let next_run = match (&schedule, enabled) {
            (Some(expr), true) => match upcoming_trigger_due_ms(
                &jitter_key(
                    &current.workspace_id,
                    &current.workflow_id,
                    &current.node_id,
                ),
                expr,
                now,
            )? {
                Some(next) => Some(next),
                // As when it is saved again: a one-shot time still waiting
                // stays so, and `in:` counts anew only for a line that is
                // new here or was off.
                None => {
                    let same = current.enabled
                        && same_one_shot_schedule(current.schedule_expr.as_deref(), expr);
                    one_shot_due(expr, same.then_some(current.next_run_at), now)
                }
            },
            _ => None,
        };
        tx.execute(
            "UPDATE trigger_registrations SET
                webhook_path=?2, http_method=?3, auth_env_var=?4, schedule_expr=?5,
                enabled=?6, next_run_at=?7, updated_at=?8
             WHERE id=?1",
            params![
                id,
                path,
                method,
                auth,
                schedule,
                i64::from(enabled),
                next_run,
                now.max(current.created_at)
            ],
        )?;
        tx.commit()?;
        let registration = self.trigger_registration(id)?;
        let action = if patch.enabled.is_some() {
            "toggle"
        } else {
            "update"
        };
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &registration.workspace_id,
                entity_type: "trigger",
                entity_id: &registration.id,
                entity_name: &registration.workflow_name,
                action,
                summary: if action == "toggle" {
                    "Toggled workflow trigger"
                } else {
                    "Updated workflow trigger"
                },
                metadata: serde_json::json!({
                    "trigger_type": registration.trigger_type,
                    "enabled": registration.enabled,
                }),
            },
            now,
        );
        Ok(registration)
    }

    pub fn delete_trigger(&mut self, id: &str) -> Result<()> {
        let _ = self.trigger_registration(id)?;
        let tx = self.write()?;
        tx.execute("DELETE FROM trigger_events WHERE registration_id=?1", [id])?;
        tx.execute("DELETE FROM trigger_registrations WHERE id=?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn list_trigger_events(&self, id: &str, limit: u32) -> Result<Vec<TriggerEvent>> {
        let _ = self.trigger_registration(id)?;
        let limit = limit.clamp(1, MAX_HISTORY);
        let mut statement = self.connection.prepare(
            "SELECT id,registration_id,workspace_id,trigger_type,status,run_id,payload_preview,
                    error_message,duration_ms,created_at
             FROM trigger_events WHERE registration_id=?1
             ORDER BY created_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(params![id, limit], event_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn prepare_webhook_fire(
        &self,
        path: &str,
        method: &str,
        headers: Map<String, Value>,
        query: Map<String, Value>,
        body: Value,
    ) -> Result<PreparedFire> {
        self.prepare_webhook_call(path, method, headers, query, body, false)
    }

    /// Whether the webhook at `path` is still what the caller was let into:
    /// the same registration, for the same workflow and step, asking for
    /// the same credential and options, with the workflow in the same
    /// workspace. A body takes time to arrive, and the webhook can be
    /// edited, moved or replaced meanwhile; a call is not handed to a
    /// webhook its caller was not checked against.
    pub fn webhook_still_admitted(
        &self,
        path: &str,
        admitted: &TriggerRegistration,
        options: &crate::webhook_options::WebhookOptions,
        workspace_id: &str,
    ) -> Result<()> {
        let changed = || Error::Conflict(WEBHOOK_CHANGED.into());
        let now = self
            .trigger_registration_by_path(path)
            .map_err(|_| changed())?;
        let same = now.id == admitted.id
            && now.workflow_id == admitted.workflow_id
            && now.node_id == admitted.node_id
            && now.trigger_type == admitted.trigger_type
            && now.http_method == admitted.http_method
            && now.auth_env_var == admitted.auth_env_var
            && now.publication_revision == admitted.publication_revision
            && now.workspace_id == admitted.workspace_id
            && self.webhook_options(&now).map_err(|_| changed())? == *options
            && self
                .workflow_workspace_id(&now.workflow_id)
                .map_err(|_| changed())?
                == workspace_id;
        if same { Ok(()) } else { Err(changed()) }
    }

    /// The file a webhook's reply hands over, with its bytes, if the reply
    /// may still have it. What allows it is the workflow: the step that
    /// answered, `node_id`, names this very file in the revision the run used.
    /// All of it is looked at here again, together with the read, since any of
    /// it can be taken back while the run goes on:
    ///
    /// - the webhook is the one that was called, as it was then, and is on
    ///   (one that was already paused takes test calls only);
    /// - the workflow is in the webhook's workspace, and so is the file;
    /// - the revision that ran and the one published now both name the file in
    ///   that step, and ask the same of the webhook's callers.
    ///
    /// The error says which it was, for a test or a log; a caller is told
    /// nothing of it.
    pub fn reply_file(
        &self,
        called: &TriggerRegistration,
        run_id: i64,
        node_id: &str,
        file_id: &str,
    ) -> Result<(crate::workspace_files::WorkspaceFile, Vec<u8>)> {
        let refused = |said: &str| Error::Conflict(format!("the file is not handed over: {said}"));
        let now = self
            .trigger_registration(&called.id)
            .map_err(|_| refused("the webhook is gone"))?;
        let same = now.trigger_type == "webhook"
            && now.workflow_id == called.workflow_id
            && now.node_id == called.node_id
            && now.webhook_path == called.webhook_path
            && now.http_method == called.http_method
            && now.auth_env_var == called.auth_env_var
            && now.publication_revision == called.publication_revision
            && now.workspace_id == called.workspace_id;
        if !same {
            return Err(refused("the webhook changed"));
        }
        if called.enabled && !now.enabled {
            return Err(refused("the webhook was paused"));
        }
        if self.workflow_workspace_id(&now.workflow_id)? != now.workspace_id {
            return Err(refused("the workflow is in another workspace"));
        }
        let run = ExecutionQueue::run(self, run_id)?;
        if run.workflow_id != now.workflow_id {
            return Err(refused("the run is another workflow's"));
        }
        let ran = WorkflowStore::revision(self, &run.workflow_id, Some(run.revision))?.workflow;
        let published = WorkflowStore::revision(self, &run.workflow_id, None)?.workflow;
        let names = |workflow: &Workflow| {
            workflow
                .node(node_id)
                .and_then(|node| node.transform.as_ref())
                .and_then(|binding| binding.reply_file_id())
                == Some(file_id)
        };
        if !names(&ran) {
            return Err(refused("the revision that ran does not name it"));
        }
        if !names(&published) {
            return Err(refused("the published revision does not name it any more"));
        }
        let asks = |workflow: &Workflow| {
            workflow
                .node(&now.node_id)
                .and_then(|node| node.trigger.clone())
        };
        if asks(&ran).is_none() || asks(&ran) != asks(&published) {
            return Err(refused("the webhook's step changed"));
        }
        self.workspace_file_bytes(file_id, Some(&now.workspace_id))
    }

    /// A test call an editor is listening for: prepared as a live call is,
    /// also while the trigger is paused.
    pub fn prepare_webhook_test_call(
        &self,
        path: &str,
        method: &str,
        headers: Map<String, Value>,
        query: Map<String, Value>,
        body: Value,
    ) -> Result<PreparedFire> {
        self.prepare_webhook_call(path, method, headers, query, body, true)
    }

    fn prepare_webhook_call(
        &self,
        path: &str,
        method: &str,
        headers: Map<String, Value>,
        query: Map<String, Value>,
        body: Value,
        while_paused: bool,
    ) -> Result<PreparedFire> {
        let registration = self.trigger_registration_by_path(path)?;
        if registration.trigger_type != "webhook" {
            return Err(Error::NotFound);
        }
        if !registration.enabled && !while_paused {
            return Err(Error::Conflict("trigger is paused".into()));
        }
        if registration.http_method != method {
            return Err(Error::Invalid(format!(
                "webhook expects HTTP {}",
                registration.http_method
            )));
        }
        let input = webhook_payload(
            registration.webhook_path.as_deref().unwrap_or(path),
            method,
            headers,
            query,
            body,
            None,
        )?;
        let (response_mode, respond_nodes) = self.webhook_response_plan(&registration);
        Ok(PreparedFire {
            workflow_id: registration.workflow_id.clone(),
            preview: preview_payload(&input),
            live: !while_paused,
            registration,
            input,
            response_mode,
            respond_nodes,
            held_files: Vec::new(),
        })
    }

    pub fn prepare_test_fire(
        &self,
        id: &str,
        payload: Option<Value>,
        now: i64,
    ) -> Result<PreparedFire> {
        let registration = self.trigger_registration(id)?;
        let extra = payload.unwrap_or_else(|| json!({ "test": true }));
        let input = match registration.trigger_type.as_str() {
            "webhook" => webhook_payload(
                registration.webhook_path.as_deref().unwrap_or("test"),
                &registration.http_method,
                Map::new(),
                Map::new(),
                extra.clone(),
                Some(extra),
            )?,
            "schedule" => schedule_payload(
                registration.schedule_expr.as_deref().unwrap_or("@every 5m"),
                now,
                Some(extra),
            )?,
            _ => {
                let mut input = Payload::new();
                input.insert("input".into(), extra);
                validate_payload(&input)?;
                input
            }
        };
        Ok(PreparedFire {
            workflow_id: registration.workflow_id.clone(),
            preview: preview_payload(&input),
            live: false,
            registration,
            input,
            response_mode: Default::default(),
            respond_nodes: Vec::new(),
            held_files: Vec::new(),
        })
    }

    /// What the webhook of a registration asks of its callers, read from the
    /// workflow as it is now. A workflow that cannot be read lets nobody in:
    /// what it asked of its callers is not known.
    pub fn webhook_options(&self, registration: &TriggerRegistration) -> Result<WebhookOptions> {
        let stored = WorkflowStore::revision(
            self,
            &registration.workflow_id,
            registration.publication_revision,
        )?;
        Ok(stored
            .workflow
            .node(&registration.node_id)
            .and_then(|node| node.trigger.as_ref())
            .and_then(|trigger| trigger.options.clone())
            .unwrap_or_default())
    }

    /// How the webhook of a registration answers, read from the workflow as it
    /// is now. A workflow that cannot be read answers as webhooks always did.
    fn webhook_response_plan(
        &self,
        registration: &TriggerRegistration,
    ) -> (crate::webhook_response::ResponseMode, Vec<String>) {
        let Ok(stored) = WorkflowStore::revision(
            self,
            &registration.workflow_id,
            registration.publication_revision,
        ) else {
            return Default::default();
        };
        let workflow = stored.workflow;
        let mode = workflow
            .node(&registration.node_id)
            .and_then(|node| node.trigger.as_ref())
            .and_then(|trigger| trigger.response_mode)
            .unwrap_or_default();
        let respond_nodes = workflow
            .nodes
            .iter()
            .filter(|node| {
                node.transform.as_ref().is_some_and(|binding| {
                    binding.operation == crate::workflow_transform::TransformOp::Respond
                })
            })
            .map(|node| node.id.clone())
            .collect();
        (mode, respond_nodes)
    }

    pub fn due_schedule_triggers(&self, now: i64) -> Result<Vec<TriggerRegistration>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {REGISTRATION_COLUMNS} FROM trigger_registrations
             WHERE enabled=1 AND trigger_type='schedule' AND next_run_at IS NOT NULL AND next_run_at<=?1
             ORDER BY next_run_at, id"
        ))?;
        let rows = statement.query_map([now], registration_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Moves a due schedule on before its run is queued. Done first, a
    /// restart while the run is awaited does not fire the same slot again,
    /// and the next slot is counted from when this one was due, not from
    /// when its run happened to end. Says whether this call was the one that
    /// moved it.
    pub fn advance_schedule_trigger(&mut self, id: &str, due_at: i64, now: i64) -> Result<bool> {
        let tx = self.write()?;
        let kept: Option<(Option<String>, String)> = tx
            .query_row(
                "SELECT schedule_expr, workspace_id, workflow_id, node_id FROM trigger_registrations
                 WHERE id=?1 AND enabled=1 AND trigger_type='schedule' AND next_run_at=?2",
                params![id, due_at],
                |row| {
                    let place: [String; 3] = [row.get(1)?, row.get(2)?, row.get(3)?];
                    Ok((row.get(0)?, jitter_key(&place[0], &place[1], &place[2])))
                },
            )
            .optional()?;
        let Some((Some(expression), key)) = kept else {
            return Ok(false);
        };
        // Counted from the slot itself when the clock is still before it, as
        // when a tick is asked for a time ahead: the slot used is never the next one.
        let next = next_trigger_due_ms(&key, &expression, now.max(due_at)).ok();
        tx.execute(
            "UPDATE trigger_registrations SET next_run_at=?2, updated_at=MAX(updated_at, ?3)
             WHERE id=?1",
            params![id, next, now],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn publication_still_admitted(
        connection: &Connection,
        registration: &TriggerRegistration,
        live: bool,
    ) -> Result<()> {
        let changed = || Error::Conflict(WEBHOOK_CHANGED.into());
        let current =
            Self::read_trigger_registration(connection, &registration.id).map_err(|_| changed())?;
        let workspace = Self::read_workflow_workspace_id(connection, &registration.workflow_id)
            .map_err(|_| changed())?;
        if current.publication_revision != registration.publication_revision
            || current.workflow_id != registration.workflow_id
            || current.node_id != registration.node_id
            || current.trigger_type != registration.trigger_type
            || current.webhook_path != registration.webhook_path
            || current.http_method != registration.http_method
            || current.auth_env_var != registration.auth_env_var
            || current.schedule_expr != registration.schedule_expr
            || current.workspace_id != registration.workspace_id
            || current.workspace_id != workspace
            || (live && !current.enabled)
        {
            return Err(changed());
        }
        Ok(())
    }

    pub fn submit_published_trigger(
        &mut self,
        registration: &TriggerRegistration,
        input: Payload,
        live: bool,
        now: i64,
    ) -> Result<i64> {
        validate_trigger_source(&registration.trigger_type)?;
        let admission = self.submit_registered_trigger(
            StartRun {
                stop_after: None,
                workflow_id: registration.workflow_id.clone(),
                input,
                idempotency_key: None,
                revision: registration.publication_revision,
            },
            &registration.trigger_type,
            live,
            Some(registration),
            now,
        )?;
        Ok(admission.run_id)
    }

    pub fn submit_trigger_run(
        &mut self,
        workflow_id: &str,
        input: Payload,
        source: &str,
        live: bool,
        now: i64,
    ) -> Result<i64> {
        validate_trigger_source(source)?;
        if WorkflowStore::revision(self, workflow_id, None).is_err() {
            return Err(Error::NotFound);
        }
        let admission = self.submit_registered_trigger(
            StartRun {
                stop_after: None,
                workflow_id: workflow_id.to_owned(),
                input,
                idempotency_key: None,
                revision: None,
            },
            source,
            live,
            None,
            now,
        )?;
        Ok(admission.run_id)
    }

    pub fn set_run_trigger_source(&mut self, run_id: i64, source: &str) -> Result<()> {
        validate_trigger_source(source)?;
        self.connection.execute(
            "UPDATE runs SET trigger_source=?2 WHERE id=?1",
            params![run_id, source],
        )?;
        Ok(())
    }

    pub fn record_trigger_event(
        &mut self,
        registration: &TriggerRegistration,
        event: TriggerEventDraft<'_>,
        now: i64,
        advance_schedule: bool,
    ) -> Result<TriggerEvent> {
        let status = event.status;
        let run_id = event.run_id;
        let preview = event.preview;
        let error = event.error;
        let duration_ms = event.duration_ms;
        if !matches!(status, "succeeded" | "failed" | "rejected") {
            return Err(Error::Invalid("invalid trigger event status".into()));
        }
        let id = new_id("tev", now);
        // A schedule with no further fire time stops: it is never left due,
        // which would fire it again every second.
        let advance = advance_schedule && registration.trigger_type == "schedule";
        let key = jitter_key(
            &registration.workspace_id,
            &registration.workflow_id,
            &registration.node_id,
        );
        let next_run = registration
            .schedule_expr
            .as_deref()
            .and_then(|expr| next_trigger_due_ms(&key, expr, now).ok());
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO trigger_events(
                id,registration_id,workspace_id,trigger_type,status,run_id,payload_preview,
                error_message,duration_ms,created_at
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                id,
                registration.id,
                registration.workspace_id,
                registration.trigger_type,
                status,
                run_id,
                preview.map(sanitize_text),
                error.map(sanitize_text),
                duration_ms,
                now
            ],
        )?;
        if status != "rejected" {
            // The next fire time is written only by a fire that moves it. The
            // copy this call was given may be minutes old by now.
            tx.execute(
                "UPDATE trigger_registrations SET
                    last_triggered_at=?2, trigger_count=trigger_count+1, updated_at=?2,
                    next_run_at=CASE WHEN ?4 THEN ?3 ELSE next_run_at END
                 WHERE id=?1",
                params![
                    registration.id,
                    now.max(registration.created_at),
                    next_run,
                    advance
                ],
            )?;
        }
        tx.commit()?;
        self.connection
            .query_row(
                "SELECT id,registration_id,workspace_id,trigger_type,status,run_id,payload_preview,
                        error_message,duration_ms,created_at
                 FROM trigger_events WHERE id=?1",
                [&id],
                event_from_row,
            )
            .map_err(Into::into)
    }

    pub fn run_history(&self, query: &HistoryQuery) -> Result<Vec<RunHistoryItem>> {
        Self::read_run_history(&self.connection, query)
    }

    pub(crate) fn read_run_history(
        connection: &rusqlite::Connection,
        query: &HistoryQuery,
    ) -> Result<Vec<RunHistoryItem>> {
        if query.metadata_key.is_none() && query.metadata_value.is_some() {
            return Err(Error::Invalid(
                "metadata_value requires metadata_key".into(),
            ));
        }
        let workspace_id = query
            .workspace_id
            .as_deref()
            .map(|value| resolve_workspace_id(Some(value)))
            .transpose()?;
        let limit = query.limit.unwrap_or(DEFAULT_HISTORY).clamp(1, MAX_HISTORY);
        let wanted = |value: &Option<String>| {
            value
                .as_deref()
                .filter(|value| !value.is_empty() && *value != "all")
                .map(str::to_owned)
        };
        let status = wanted(&query.status);
        if let Some(status) = status.as_deref()
            && !HISTORY_STATUSES.contains(&status)
        {
            return Err(Error::Invalid(format!(
                "status must be one of: {}",
                HISTORY_STATUSES.join(", ")
            )));
        }
        let trigger_type = wanted(&query.trigger_type);
        if let Some(source) = trigger_type.as_deref()
            && (source.len() > 40
                || !source
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'))
        {
            return Err(Error::Invalid("invalid trigger_type filter".into()));
        }
        // `failed` is how the list names the two states a run ends badly in.
        // The eighth value is bound in every form of the statement, so it is
        // named in every form too.
        let (state_clause, state) = match status.as_deref() {
            None => ("1", None),
            Some("failed") => ("r.state IN ('dead_letter','cancelled')", None),
            Some(state) => ("r.state=?8", Some(state.to_owned())),
        };
        let mut statement = connection.prepare(&format!(
            "SELECT r.id, r.workflow_id, w.name, COALESCE(r.trigger_source,'manual'), r.state,
                    r.created_ms, r.finished_ms, COALESCE(r.estimated_cost_usd,0),
                    (SELECT COUNT(*) FROM steps s WHERE s.run_id=r.id),
                    COALESCE(a.vote,0), COALESCE(a.note,''),
                    (SELECT json_group_array(tag) FROM
                        (SELECT tag FROM run_tags WHERE run_id=r.id ORDER BY tag)),
                    (SELECT json_group_object(field,value) FROM run_metadata WHERE run_id=r.id),
                    b.duration_ms
             FROM runs r
             JOIN workflows w ON w.id=r.workflow_id
             LEFT JOIN run_annotations a ON a.run_id=r.id
             LEFT JOIN run_manual_baselines b ON b.run_id=r.id
             WHERE (?1 IS NULL OR COALESCE(w.workspace_id,'default')=?1)
               AND NOT EXISTS (SELECT 1 FROM run_history_removed h WHERE h.run_id=r.id)
               AND (?2 IS NULL OR r.workflow_id=?2)
               AND (?3 IS NULL OR COALESCE(r.trigger_source,'manual')=?3)
               AND (?4 IS NULL OR r.created_ms>=?4)
               AND (?5 IS NULL OR r.created_ms<?5)
               AND (?6 IS NULL OR r.id<?6)
               AND (?8 IS NULL OR 1) AND {state_clause}
               AND (?9 IS NULL OR COALESCE(a.vote,0)=?9)
               AND (?10 IS NULL OR EXISTS
                    (SELECT 1 FROM run_tags t WHERE t.run_id=r.id AND t.tag=?10))
               AND (?11 IS NULL OR EXISTS (SELECT 1 FROM run_metadata m
                    WHERE m.run_id=r.id AND m.field=?11 AND (?12 IS NULL OR m.value=?12)))
             ORDER BY r.id DESC
             LIMIT ?7"
        ))?;
        let rows = statement.query_map(
            params![
                workspace_id,
                query.workflow_id.as_deref().filter(|id| !id.is_empty()),
                trigger_type,
                query.started_after,
                query.started_before,
                query.before,
                limit,
                state,
                query.vote.map(Vote::stored),
                query.tag,
                query.metadata_key,
                query.metadata_value,
            ],
            |row| {
                let tags: String = row.get(11)?;
                let metadata: String = row.get(12)?;
                let baseline: Option<i64> = row.get(13)?;
                let state: String = row.get(4)?;
                let created: i64 = row.get(5)?;
                let finished: Option<i64> = row.get(6)?;
                let time_saved =
                    baseline.map(|ms| RunTimeSaved::for_run(ms, &state, created, finished));
                let status = match state.as_str() {
                    "succeeded" => "succeeded",
                    "dead_letter" | "cancelled" => "failed",
                    other => other,
                };
                Ok(RunHistoryItem {
                    run_id: row.get(0)?,
                    workflow_id: row.get(1)?,
                    workflow_name: row.get(2)?,
                    trigger_type: row.get(3)?,
                    status: status.into(),
                    state,
                    duration_ms: finished.unwrap_or(created).saturating_sub(created),
                    total_cost_usd: row.get(7)?,
                    node_count: row.get(8)?,
                    created_at: created,
                    annotation: RunAnnotation {
                        vote: Vote::read(row.get(9)?),
                        note: row.get(10)?,
                        tags: serde_json::from_str(&tags).unwrap_or_default(),
                        metadata: serde_json::from_str(&metadata).unwrap_or_default(),
                        time_saved,
                    },
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn ensure_registered_workflow(&mut self, registration_id: &str) -> Result<()> {
        let registration = self.trigger_registration(registration_id)?;
        if WorkflowStore::revision(self, &registration.workflow_id, None).is_ok() {
            return Ok(());
        }
        if registration.publication_revision.is_some() {
            return Err(Error::NotFound);
        }
        let snapshot = self.stored_workflow_json(registration_id)?;
        let workflow: Workflow = serde_json::from_str(&snapshot)
            .map_err(|_| Error::Invalid("stored trigger workflow is invalid".into()))?;
        WorkflowStore::publish(
            self,
            crate::model::Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            },
        )?;
        self.assign_workflow_workspace(&registration.workflow_id, &registration.workspace_id)?;
        Ok(())
    }
}

pub fn fire_status(state: &str) -> &'static str {
    match state {
        "succeeded" => "succeeded",
        "dead_letter" | "cancelled" | "failed" => "failed",
        // Not over when the wait ended: it has neither succeeded nor failed.
        _ => "running",
    }
}

pub fn outputs_from_run(run: &crate::model::RunView) -> Value {
    crate::published_apps::run_output_value(run)
}

pub fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    let raw = raw?;
    for pair in raw.split('&') {
        if let Some((key, value)) = pair.split_once('=')
            && key == name
        {
            return Some(percent_decode(&value.replace('+', " ")));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (from_hex(bytes[index + 1]), from_hex(bytes[index + 2]))
        {
            out.push((hi << 4) | lo);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub fn query_workspace_optional(raw: Option<&str>) -> Result<Option<String>> {
    match query_value(raw, "workspace_id") {
        Some(value) if !value.is_empty() => Ok(Some(resolve_workspace_id(Some(&value))?)),
        _ => Ok(None),
    }
}

pub fn query_limit(raw: Option<&str>) -> Result<Option<u32>> {
    query_value(raw, "limit")
        .map(|value| {
            value
                .parse::<u32>()
                .ok()
                .filter(|limit| *limit > 0)
                .ok_or_else(|| Error::Invalid("limit must be a positive integer".into()))
        })
        .transpose()
}

/// An instant of a query: milliseconds, or a date and time as text
/// (`2027-01-05`, `2027-01-05T09:00`, with `Z` or an offset; UTC without one).
fn query_instant(raw: Option<&str>, name: &str) -> Result<Option<i64>> {
    let Some(value) = query_value(raw, name).filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    if let Ok(millis) = value.parse::<i64>() {
        return if millis >= 0 {
            Ok(Some(millis))
        } else {
            Err(Error::Invalid(format!("{name} must not be negative")))
        };
    }
    crate::datetime::parse_text(&value)
        .map(|moment| Some(moment.millis))
        .ok_or_else(|| {
            Error::Invalid(format!(
                "{name} must be milliseconds or a date and time such as 2027-01-05T09:00:00Z"
            ))
        })
}

pub fn history_filters(raw: Option<&str>) -> Result<HistoryQuery> {
    let given = |name| query_value(raw, name).filter(|value| !value.is_empty());
    let metadata_key = given("metadata_key")
        .as_deref()
        .map(clean_metadata_key)
        .transpose()?;
    let metadata_value = given("metadata_value")
        .as_deref()
        .map(clean_metadata_value)
        .transpose()?;
    let before = query_value(raw, "before")
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or_else(|| Error::Invalid("before must be a run id".into()))
        })
        .transpose()?;
    let query = HistoryQuery {
        workspace_id: query_workspace_optional(raw)?,
        status: query_value(raw, "status"),
        trigger_type: query_value(raw, "trigger_type"),
        workflow_id: query_value(raw, "workflow_id"),
        started_after: query_instant(raw, "started_after")?,
        started_before: query_instant(raw, "started_before")?,
        vote: given("vote")
            .filter(|value| value != "all")
            .as_deref()
            .map(Vote::parse)
            .transpose()?,
        tag: given("tag").as_deref().map(clean_tag).transpose()?,
        metadata_key,
        metadata_value,
        before,
        limit: query_limit(raw)?,
    };
    if let (Some(after), Some(before)) = (query.started_after, query.started_before)
        && after >= before
    {
        return Err(Error::Invalid(
            "started_after must be earlier than started_before".into(),
        ));
    }
    Ok(query)
}

pub fn webhook_triage_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 21,
        "id": "webhook-triage-smart-router",
        "name": "Webhook Triage & Smart Router",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{
                "trigger_type":"webhook",
                "path":"triage-hook",
                "method":"POST"
            },"position":{"x":40,"y":140}},
            {"id":"filter","kind":"guardrail","guardrail":{
                "redact_pii": true,
                "blocked_patterns": [],
                "required_patterns": [],
                "max_length": 4000,
                "action": "redact"
            },"position":{"x":260,"y":130}},
            {"id":"router","kind":"router","router":{
                "strategy":"content_route",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "default_provider_id":"llama-local",
                "prompt":"Triage this inbound webhook: {{input.prompt}}",
                "rules":[
                    {"match_type":"contains","pattern":"creative","provider_id":"llama-local","label":"abliterated"}
                ]
            },
            "pin_enabled":true,
            "pinned_output":{"reply":"Webhook triage routed through the standard to abliterated router."},
            "position":{"x":500,"y":130}},
            {"id":"result","kind":"set","fields":{"status":"triaged","route":"smart-router"},"position":{"x":760,"y":130}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"filter","to_port":"main"},
            {"from":"filter","from_port":"main","to":"router","to_port":"main"},
            {"from":"router","from_port":"main","to":"result","to_port":"main"}
        ]
    }))
    .expect("webhook triage template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "webhook-triage-smart-router".into(),
        name: "Webhook Triage & Smart Router".into(),
        summary: "Register a live webhook, redact PII, route standard to abliterated, and write a triage result.".into(),
        schema_version: 21,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interval_and_cron_schedules() {
        assert_eq!(parse_trigger_schedule("interval:60").unwrap(), 60_000);
        parse_trigger_schedule("@every 5m").unwrap();
        parse_trigger_schedule("*/15 * * * *").unwrap();
        let next = next_trigger_fire_ms("interval:60", 1_000).unwrap();
        assert_eq!(next, 61_000);
        let cron = next_trigger_fire_ms("0 9 * * *", 0).unwrap();
        assert!(cron > 0);
    }

    #[test]
    fn query_values_are_decoded() {
        let query = parse_query(Some(
            "name=Jo%C3%A3o+Silva&city%20name=S%C3%A3o%20Paulo&bad=%zz&flag",
        ));
        assert_eq!(query["name"], json!("João Silva"));
        assert_eq!(query["city name"], json!("São Paulo"));
        assert_eq!(query["bad"], json!("%zz"));
        assert_eq!(query["flag"], json!(""));
        // An encoded key is judged as it reads, not as it was sent.
        let query = parse_query(Some("api%5Fkey%3Dx=1&ok=Bearer%20abc"));
        assert!(query.get("api_key=x").is_none(), "{query:?}");
        assert_eq!(query["ok"], json!("[redacted]"));
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;
    use crate::file_receipts::testing::{publish, store};
    use crate::model::StartRun;
    use crate::ports::ExecutionQueue;

    const DAY: i64 = 86_400_000;
    const T0: i64 = 1_800_000_000_000;

    /// A run that started at `at` and has ended well (so that any number can be made).
    fn started(store: &mut SqliteStore, at: i64) -> i64 {
        let run = store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "keeper".into(),
                    input: Default::default(),
                    idempotency_key: None,
                    revision: None,
                },
                at,
            )
            .unwrap()
            .run_id;
        store
            .connection
            .execute(
                "UPDATE runs SET state='succeeded', finished_ms=?2 WHERE id=?1",
                params![run, at + 1_000],
            )
            .unwrap();
        run
    }

    fn ids(store: &SqliteStore, query: HistoryQuery) -> Vec<i64> {
        store
            .run_history(&query)
            .unwrap()
            .into_iter()
            .map(|item| item.run_id)
            .collect()
    }

    /// 130 runs, one a day; every tenth ended badly and every seventh came by webhook.
    fn ledger(name: &str) -> (crate::file_receipts::testing::Home, SqliteStore, Vec<i64>) {
        let (home, mut store) = store(name);
        publish(&mut store);
        let runs: Vec<i64> = (0..130)
            .map(|day| started(&mut store, T0 + day * DAY))
            .collect();
        for (n, run) in runs.iter().enumerate() {
            if n % 10 == 0 {
                let state = if n % 20 == 0 {
                    "dead_letter"
                } else {
                    "cancelled"
                };
                store
                    .connection
                    .execute("UPDATE runs SET state=?2 WHERE id=?1", params![run, state])
                    .unwrap();
            }
            if n % 7 == 0 {
                store.set_run_trigger_source(*run, "webhook").unwrap();
            }
        }
        (home, store, runs)
    }

    #[test]
    fn a_trigger_with_a_jitter_keeps_its_time_through_saves_and_fires_each_time_once() {
        const MINUTE: i64 = 60_000;
        const HOUR: i64 = 60 * MINUTE;
        let mut store = SqliteStore::open(":memory:").unwrap();
        let graph = |id: &str, line: &str| -> Workflow {
            serde_json::from_value(json!({
                "id":id, "name":"Spread", "schema_version":26,
                "permission_mode":"full_access",
                "nodes":[{"id":"start", "kind":"trigger",
                          "trigger":{"trigger_type":"schedule","schedule":line}},
                    {"id":"last", "kind":"set", "fields":{"done":true}}],
                "edges":[{"from":"start", "from_port":"main", "to":"last", "to_port":"main"}]
            }))
            .unwrap()
        };
        let line = "0 * * * * jitter:10m";
        for id in ["spread", "spread-too"] {
            store
                .publish(crate::model::Publication {
                    workflow: graph(id, line),
                    expected_revision: None,
                    version_note: None,
                })
                .unwrap();
        }
        let sync = |store: &mut SqliteStore, id: &str, line: &str, now: i64| {
            store
                .sync_workflow_triggers("default", &graph(id, line), now)
                .unwrap()
                .remove(0)
        };
        // 2027-06-01T00:30:00Z; the line's next time is 01:00.
        let start = 1_811_809_800_000;
        let slot = start + 30 * MINUTE;
        let first = sync(&mut store, "spread", line, start);
        let id = first.id.clone();
        let due = first.next_run_at.unwrap();
        assert!((slot..=slot + 10 * MINUTE).contains(&due), "{due}");
        assert_eq!(
            first.next_run_preview,
            Some(format!(
                "cron 0 * * * *, each time up to 10m later · next {}",
                iso_utc(due)
            ))
        );
        // Another trigger written alike runs at another moment of the same ten minutes.
        let other = sync(&mut store, "spread-too", line, start)
            .next_run_at
            .unwrap();
        assert!(
            (slot..=slot + 10 * MINUTE).contains(&other) && other != due,
            "{other}"
        );
        // Saved again and changed without a new line, also after the line's
        // own time has passed: the time stands, and that hour is not lost.
        assert!(due > slot + 2, "pick a trigger whose first time is moved");
        for now in [start + 5_000, slot - 1, slot, slot + 1, due - 1] {
            assert_eq!(sync(&mut store, "spread", line, now).next_run_at, Some(due));
            for change in [json!({"enabled": true}), json!({"schedule_expr": line})] {
                let patched = store
                    .patch_trigger(&id, serde_json::from_value(change).unwrap(), now)
                    .unwrap();
                assert_eq!(patched.next_run_at, Some(due), "{now}");
            }
        }
        // Not due a moment before; due at its time; then the next hour's.
        assert!(
            store
                .due_schedule_triggers(due - 1)
                .unwrap()
                .iter()
                .all(|trigger| trigger.id != id)
        );
        assert!(
            store
                .due_schedule_triggers(due)
                .unwrap()
                .iter()
                .any(|trigger| trigger.id == id)
        );
        assert!(store.advance_schedule_trigger(&id, due, due).unwrap());
        assert!(!store.advance_schedule_trigger(&id, due, due).unwrap());
        let second = store
            .trigger_registration(&id)
            .unwrap()
            .next_run_at
            .unwrap();
        assert!(
            (slot + HOUR..=slot + HOUR + 10 * MINUTE).contains(&second),
            "{second}"
        );
        // Found due long after its time (the server was down): the first one still ahead.
        let late = second + 5 * HOUR + 20 * MINUTE;
        assert!(store.advance_schedule_trigger(&id, second, late).unwrap());
        let third = store
            .trigger_registration(&id)
            .unwrap()
            .next_run_at
            .unwrap();
        assert!(
            third > late && third <= late + HOUR + 10 * MINUTE,
            "{third}"
        );
        // Fired, it is moved on with its jitter: each next time is the one
        // worked out for this trigger, and over twelve hours they are not
        // all at the same minute of their hour.
        let key = jitter_key("default", "spread", "start");
        assert_eq!(
            second,
            crate::workflow_nodes::next_due_ms(&key, line, due).unwrap()
        );
        let mut current = third;
        let mut past_the_hour = std::collections::BTreeSet::new();
        for _ in 0..12 {
            assert!(
                store
                    .advance_schedule_trigger(&id, current, current)
                    .unwrap()
            );
            let next = store
                .trigger_registration(&id)
                .unwrap()
                .next_run_at
                .unwrap();
            assert_eq!(
                next,
                crate::workflow_nodes::next_due_ms(&key, line, current).unwrap()
            );
            assert!(next > current && next % HOUR <= 10 * MINUTE, "{next}");
            past_the_hour.insert(next % HOUR);
            current = next;
        }
        assert!(past_the_hour.len() > 6, "{past_the_hour:?}");

        // An interval's wait is lengthened; without a jitter it is as it was.
        let every = sync(&mut store, "spread", "interval:60 jitter:10s", start);
        let wait = every.next_run_at.unwrap() - start;
        assert!((60_000..=70_000).contains(&wait), "{wait}");
        assert_eq!(
            every
                .next_run_preview
                .as_deref()
                .and_then(|preview| preview.split(" · ").next()),
            Some("every 60s, each time up to 10s later")
        );
        let plain = sync(&mut store, "spread", "0 * * * *", start);
        assert_eq!(plain.next_run_at, Some(slot));

        // What is refused, when saved and when changed on the trigger.
        for (refused, reason) in [
            ("0 * * * * jitter:2h", crate::workflow_nodes::JITTER_FORM),
            ("jitter:5m 0 * * * *", crate::workflow_nodes::JITTER_FORM),
            ("in:30m jitter:5m", crate::workflow_nodes::JITTER_ONCE),
            (
                "at:2031-03-10T12:00:00Z jitter:5m",
                crate::workflow_nodes::JITTER_ONCE,
            ),
        ] {
            let change = serde_json::from_value(json!({"schedule_expr": refused})).unwrap();
            let told = store.patch_trigger(&id, change, start).unwrap_err();
            assert_eq!(
                told.to_string(),
                Error::Invalid(reason.into()).to_string(),
                "{refused}"
            );
            assert!(
                serde_json::from_value::<Workflow>(json!({
                    "id":"refused", "name":"Refused", "schema_version":26,
                    "permission_mode":"full_access",
                    "nodes":[{"id":"start", "kind":"trigger",
                              "trigger":{"trigger_type":"schedule","schedule":refused}}],
                    "edges":[]
                }))
                .map_err(|error| error.to_string())
                .and_then(|workflow| workflow.validate().map_err(|error| error.to_string()))
                .is_err()
            );
        }
        assert_eq!(
            store.trigger_registration(&id).unwrap().next_run_at,
            Some(slot)
        );
    }

    #[test]
    fn a_trigger_set_for_a_length_of_time_counts_from_when_its_line_is_set() {
        const MINUTE: i64 = 60_000;
        let mut store = SqliteStore::open(":memory:").unwrap();
        let graph = |line: &str| -> Workflow {
            serde_json::from_value(json!({
                "id":"later", "name":"Later", "schema_version":26,
                "permission_mode":"full_access",
                "nodes":[{"id":"start", "kind":"trigger",
                          "trigger":{"trigger_type":"schedule","schedule":line}},
                    {"id":"last", "kind":"set", "fields":{"done":true}}],
                "edges":[{"from":"start", "from_port":"main", "to":"last", "to_port":"main"}]
            }))
            .unwrap()
        };
        store
            .publish(crate::model::Publication {
                workflow: graph("in:30m"),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let sync = |store: &mut SqliteStore, line: &str, now: i64| {
            store
                .sync_workflow_triggers("default", &graph(line), now)
                .unwrap()
                .remove(0)
        };
        let patch = |store: &mut SqliteStore, id: &str, change: serde_json::Value, now: i64| {
            store
                .patch_trigger(id, serde_json::from_value(change).unwrap(), now)
                .unwrap()
        };

        // Thirty minutes from when the line is first set.
        let first = sync(&mut store, "in:30m", 1_000);
        let id = first.id.clone();
        assert_eq!(first.next_run_at, Some(1_000 + 30 * MINUTE));
        // Saved again, and changed without changing the line: as it stands.
        assert_eq!(
            sync(&mut store, "in:30m", 5_000).next_run_at,
            first.next_run_at
        );
        for change in [json!({"enabled": true}), json!({"schedule_expr": "in:30m"})] {
            assert_eq!(
                patch(&mut store, &id, change, 9_000).next_run_at,
                first.next_run_at
            );
        }
        // Not due a moment before; due at its time; used up by its fire.
        let due = 1_000 + 30 * MINUTE;
        assert!(store.due_schedule_triggers(due - 1).unwrap().is_empty());
        assert_eq!(store.due_schedule_triggers(due).unwrap().len(), 1);
        assert!(store.advance_schedule_trigger(&id, due, due).unwrap());
        assert_eq!(store.trigger_registration(&id).unwrap().next_run_at, None);
        assert!(
            store
                .due_schedule_triggers(due + 365 * 24 * 60 * MINUTE)
                .unwrap()
                .is_empty()
        );
        // Fired, the same line saved again stays fired.
        assert_eq!(sync(&mut store, "in:30m", due + 1).next_run_at, None);
        assert_eq!(
            patch(&mut store, &id, json!({"schedule_expr": "in:30m"}), due + 2).next_run_at,
            None
        );
        assert_eq!(
            patch(&mut store, &id, json!({"enabled": true}), due + 3).next_run_at,
            None
        );
        // Another length is a new line, and counts from when it is set.
        let moved = sync(&mut store, "in:2h", due + 10);
        assert_eq!(moved.id, id);
        assert_eq!(moved.next_run_at, Some(due + 10 + 120 * MINUTE));
        // Off, nothing is ahead; on again, it counts from then.
        assert_eq!(
            patch(&mut store, &id, json!({"enabled": false}), due + 20).next_run_at,
            None
        );
        assert_eq!(
            patch(&mut store, &id, json!({"schedule_expr": "in:2h"}), due + 25).next_run_at,
            None
        );
        assert_eq!(
            patch(&mut store, &id, json!({"enabled": true}), due + 30).next_run_at,
            Some(due + 30 + 120 * MINUTE)
        );
        // A change by hand from one line to another, and back.
        assert_eq!(
            patch(
                &mut store,
                &id,
                json!({"schedule_expr": "in:45s"}),
                due + 40
            )
            .next_run_at,
            Some(due + 40 + 45_000)
        );
        assert_eq!(
            patch(
                &mut store,
                &id,
                json!({"schedule_expr": "@every 1m"}),
                due + 50
            )
            .next_run_at,
            Some(due + 50 + MINUTE)
        );
        assert_eq!(
            patch(
                &mut store,
                &id,
                json!({"schedule_expr": "in:45s"}),
                due + 60
            )
            .next_run_at,
            Some(due + 60 + 45_000)
        );
        // What the line reads as.
        assert_eq!(human_schedule("in:45s"), "once, 45s after it was set");
        assert_eq!(
            schedule_preview("in: 2h", Some(0)),
            "once, 2h after it was set · next 1970-01-01T00:00:00Z"
        );
    }

    #[test]
    fn a_filter_reaches_runs_that_are_not_among_the_newest() {
        let (_home, store, runs) = ledger("history-far");
        // The only failed runs among the newest 160 are far apart: the
        // filter is the database's, so the page is full of them.
        let failed = ids(
            &store,
            HistoryQuery {
                status: Some("failed".into()),
                limit: Some(10),
                ..Default::default()
            },
        );
        let expected: Vec<i64> = (0..130)
            .rev()
            .filter(|n| n % 10 == 0)
            .take(10)
            .map(|n| runs[n])
            .collect();
        assert_eq!(failed, expected);
        assert_eq!(failed.last(), Some(&runs[30]));
        // One of the two states by its own name.
        let dead = ids(
            &store,
            HistoryQuery {
                status: Some("dead_letter".into()),
                limit: Some(100),
                ..Default::default()
            },
        );
        assert_eq!(dead.len(), 7);
        assert!(dead.iter().all(|id| (id - runs[0]) % 20 == 0), "{dead:?}");
        // A source, as far back as it goes.
        let hooks = ids(
            &store,
            HistoryQuery {
                trigger_type: Some("webhook".into()),
                limit: Some(100),
                ..Default::default()
            },
        );
        assert_eq!(hooks.len(), 19);
        assert_eq!(hooks.last(), Some(&runs[0]));
        // Both at once: the runs that are a multiple of 70 days in.
        let both = ids(
            &store,
            HistoryQuery {
                status: Some("failed".into()),
                trigger_type: Some("webhook".into()),
                ..Default::default()
            },
        );
        assert_eq!(both, vec![runs[70], runs[0]]);
    }

    #[test]
    fn runs_are_listed_by_when_they_started_and_page_by_page() {
        let (_home, store, runs) = ledger("history-when");
        // From day 20 (included) to day 25 (not included).
        let window = HistoryQuery {
            started_after: Some(T0 + 20 * DAY),
            started_before: Some(T0 + 25 * DAY),
            ..Default::default()
        };
        assert_eq!(
            ids(&store, window.clone()),
            vec![runs[24], runs[23], runs[22], runs[21], runs[20]]
        );
        // Pages of two, each asked for with the last run of the one before.
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let page = ids(
                &store,
                HistoryQuery {
                    before,
                    limit: Some(2),
                    ..window.clone()
                },
            );
            if page.is_empty() {
                break;
            }
            before = page.last().copied();
            seen.extend(page);
        }
        assert_eq!(seen, vec![runs[24], runs[23], runs[22], runs[21], runs[20]]);
        // An open end on either side.
        let since = ids(
            &store,
            HistoryQuery {
                started_after: Some(T0 + 128 * DAY),
                ..Default::default()
            },
        );
        assert_eq!(since, vec![runs[129], runs[128]]);
        let until = ids(
            &store,
            HistoryQuery {
                started_before: Some(T0 + DAY),
                ..Default::default()
            },
        );
        assert_eq!(until, vec![runs[0]]);
        // Without a limit a page is forty runs; no more than a hundred are given at once.
        assert_eq!(ids(&store, HistoryQuery::default()).len(), 40);
        let many = HistoryQuery {
            limit: Some(5_000),
            ..Default::default()
        };
        assert_eq!(ids(&store, many).len(), 100);
    }

    #[test]
    fn a_workflow_and_a_workspace_narrow_the_list() {
        let (_home, store, runs) = ledger("history-whose");
        let mine = HistoryQuery {
            workflow_id: Some("keeper".into()),
            limit: Some(3),
            ..Default::default()
        };
        assert_eq!(ids(&store, mine), vec![runs[129], runs[128], runs[127]]);
        let other = HistoryQuery {
            workflow_id: Some("someone-else".into()),
            ..Default::default()
        };
        assert!(ids(&store, other).is_empty());
        // The workflow is in the default workspace: another workspace lists none of its runs.
        let listed = |store: &SqliteStore, workspace: &str| {
            ids(
                store,
                HistoryQuery {
                    workspace_id: Some(workspace.into()),
                    limit: Some(1),
                    ..Default::default()
                },
            )
        };
        assert_eq!(listed(&store, "default"), vec![runs[129]]);
        assert!(listed(&store, "p160-b").is_empty());
        // Moved to the other workspace, its runs are listed there and not here.
        store
            .connection
            .execute(
                "UPDATE workflows SET workspace_id='p160-b' WHERE id='keeper'",
                [],
            )
            .unwrap();
        assert_eq!(listed(&store, "p160-b"), vec![runs[129]]);
        assert!(listed(&store, "default").is_empty());
    }

    #[test]
    fn what_is_asked_for_is_read_from_the_query_or_refused() {
        let query = history_filters(Some(
            "status=failed&trigger_type=webhook&workflow_id=keeper&started_after=2027-01-05T09:00:00-03:00&started_before=1800000000000&before=77&limit=5",
        ))
        .unwrap();
        assert_eq!(query.status.as_deref(), Some("failed"));
        assert_eq!(query.workflow_id.as_deref(), Some("keeper"));
        // Noon UTC of that day, from the offset that was written.
        assert_eq!(query.started_after, Some(1_799_150_400_000));
        assert_eq!(query.started_before, Some(1_800_000_000_000));
        assert_eq!((query.before, query.limit), (Some(77), Some(5)));
        // A day alone is its first instant in UTC.
        let day = history_filters(Some("started_after=2027-01-05")).unwrap();
        assert_eq!(day.started_after, Some(1_799_107_200_000));
        // Nothing asked for narrows nothing.
        assert_eq!(history_filters(None).unwrap(), HistoryQuery::default());
        for refused in [
            "started_after=yesterday",
            "started_before=-5",
            "before=0",
            "before=abc",
            "started_after=2027-01-06&started_before=2027-01-05",
            "limit=0",
        ] {
            assert!(history_filters(Some(refused)).is_err(), "{refused}");
        }
        let (_home, store, _) = ledger("history-refused");
        for (status, source) in [
            (Some("done"), None),
            (None, Some("web hook")),
            (None, Some("x' OR 1=1 --")),
        ] {
            let refused = store.run_history(&HistoryQuery {
                status: status.map(str::to_owned),
                trigger_type: source.map(str::to_owned),
                ..Default::default()
            });
            assert!(
                matches!(refused, Err(Error::Invalid(_))),
                "{status:?} {source:?}"
            );
        }
        // A source nobody uses is not an error: it lists nothing.
        let unused = HistoryQuery {
            trigger_type: Some("mcp".into()),
            ..Default::default()
        };
        assert!(store.run_history(&unused).unwrap().is_empty());
    }
}

#[cfg(test)]
mod reply_file_tests {
    use super::*;
    use crate::file_receipts::testing::{Home, store};
    use crate::model::Publication;

    /// A webhook whose `reply` step answers with `file_id`.
    fn graph(file_id: &str) -> Value {
        json!({
            "schema_version": 29, "id": "hook", "name": "Hook", "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {
                    "trigger_type": "webhook", "path": "hook", "method": "POST",
                    "response_mode": "respond_node"}},
                {"id": "reply", "kind": "transform", "transform": {
                    "operation": "respond", "content_type": "file", "file_id": file_id}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "reply", "to_port": "main"}]
        })
    }

    struct Called {
        _home: Home,
        store: SqliteStore,
        trigger: TriggerRegistration,
        run: i64,
        file: String,
        /// A file of the same workspace that no workflow names.
        private: String,
    }

    impl Called {
        /// The webhook was called and its run is queued.
        fn new(name: &str) -> Self {
            let (home, mut store) = store(name);
            store
                .create_studio_workspace(
                    serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap(),
                    1_000,
                )
                .unwrap();
            let mut put = |name: &str, bytes: &[u8]| {
                store
                    .upload_workspace_file(Some("default"), name, None, bytes)
                    .unwrap()
                    .file
                    .id
            };
            let (file, private) = (put("prices.txt", b"prices"), put("payroll.txt", b"payroll"));
            let workflow = save(&mut store, graph(&file), None);
            let trigger = store
                .sync_workflow_triggers("default", &workflow, 1_000)
                .unwrap()
                .remove(0);
            let run = store
                .submit_trigger_run("hook", Payload::new(), "webhook", true, 1_000)
                .unwrap();
            Self {
                _home: home,
                store,
                trigger,
                run,
                file,
                private,
            }
        }

        fn handed_over(&self) -> std::result::Result<Vec<u8>, String> {
            self.asked("reply", &self.file)
        }

        fn asked(&self, node: &str, file: &str) -> std::result::Result<Vec<u8>, String> {
            self.store
                .reply_file(&self.trigger, self.run, node, file)
                .map(|(stored, bytes)| {
                    assert_eq!(stored.id, file);
                    bytes
                })
                .map_err(|error| error.to_string())
        }

        fn refused(&self, reason: &str) {
            let said = self.handed_over().unwrap_err();
            assert!(said.contains(reason), "{said}");
        }

        fn patch(&mut self, change: Value) {
            self.store
                .patch_trigger(
                    &self.trigger.id,
                    serde_json::from_value(change).unwrap(),
                    2_000,
                )
                .unwrap();
        }
    }

    fn save(store: &mut SqliteStore, document: Value, expected: Option<i64>) -> Workflow {
        store
            .publish(Publication {
                workflow: serde_json::from_value(document).unwrap(),
                expected_revision: expected,
                version_note: None,
            })
            .unwrap()
            .workflow
    }

    #[test]
    fn a_reply_has_the_file_its_step_names_and_no_other() {
        let called = Called::new("reply-named");
        assert_eq!(called.handed_over().unwrap(), b"prices");
        // A file of the same workspace the workflow does not name, a step
        // that names none, and a step that is not there.
        for (node, file) in [
            ("reply", called.private.as_str()),
            ("start", called.file.as_str()),
            ("nobody", called.file.as_str()),
        ] {
            let said = called.asked(node, file).unwrap_err();
            assert!(said.contains("does not name it"), "{node} {file}: {said}");
        }
    }

    #[test]
    fn a_file_taken_back_while_the_run_went_on_is_not_handed_over() {
        // The published workflow names another file now.
        let mut called = Called::new("reply-renamed");
        let other = called.private.clone();
        save(&mut called.store, graph(&other), Some(1));
        called.refused("the published revision does not name it any more");
        // And the file it names now is not the one the run's revision named.
        let said = called.asked("reply", &other).unwrap_err();
        assert!(
            said.contains("the revision that ran does not name it"),
            "{said}"
        );
        // Saved back as it was, it is allowed again.
        let file = called.file.clone();
        save(&mut called.store, graph(&file), Some(2));
        assert_eq!(called.handed_over().unwrap(), b"prices");
        // The webhook asks more of its callers now than it asked this one.
        let mut stricter = graph(&file);
        stricter["nodes"][0]["trigger"]["secret_env"] = json!("P182_KEY");
        save(&mut called.store, stricter, Some(3));
        called.refused("the webhook's step changed");

        // The file is deleted.
        let mut called = Called::new("reply-deleted");
        let file = called.file.clone();
        called
            .store
            .delete_workspace_file(&file, Some("default"))
            .unwrap();
        assert!(called.handed_over().is_err());
    }

    #[test]
    fn a_webhook_that_changed_hands_no_file_over() {
        let mut called = Called::new("reply-paused");
        called.patch(json!({"enabled": false}));
        called.refused("the webhook was paused");
        // A test call of a webhook that was paused when it was called.
        called.trigger.enabled = false;
        assert_eq!(called.handed_over().unwrap(), b"prices");

        for (name, change) in [
            ("path", json!({"webhook_path": "elsewhere"})),
            ("method", json!({"http_method": "PUT"})),
            ("auth", json!({"auth_env_var": "P182_KEY"})),
        ] {
            let mut called = Called::new(&format!("reply-{name}"));
            called.patch(change);
            called.refused("the webhook changed");
        }

        // The same registration, and no webhook any more.
        let called = Called::new("reply-kind");
        called
            .store
            .connection
            .execute(
                "UPDATE trigger_registrations SET trigger_type='schedule' WHERE id=?1",
                [&called.trigger.id],
            )
            .unwrap();
        called.refused("the webhook changed");

        let mut called = Called::new("reply-gone");
        called.store.delete_trigger(&called.trigger.id).unwrap();
        called.refused("the webhook is gone");
    }

    #[test]
    fn a_workflow_moved_to_another_workspace_hands_no_file_over() {
        let mut called = Called::new("reply-moved");
        called
            .store
            .assign_workflow_workspace("hook", "other")
            .unwrap();
        called.refused("the workflow is in another workspace");
        // Its webhook registered there anew: that is not the one that was
        // called, and the file is not in that workspace either.
        called.store.delete_trigger(&called.trigger.id).unwrap();
        let workflow = WorkflowStore::revision(&called.store, "hook", None)
            .unwrap()
            .workflow;
        let moved = called
            .store
            .sync_workflow_triggers("other", &workflow, 3_000)
            .unwrap()
            .remove(0);
        called.refused("the webhook is gone");
        called.trigger = moved;
        assert_eq!(called.handed_over(), Err(Error::NotFound.to_string()));
    }

    #[test]
    fn the_run_of_another_workflow_allows_nothing() {
        let mut called = Called::new("reply-foreign");
        let mut document = graph(&called.file);
        document["id"] = json!("second");
        document["nodes"][0]["trigger"]["path"] = json!("second");
        save(&mut called.store, document, None);
        called.run = called
            .store
            .submit_trigger_run("second", Payload::new(), "webhook", true, 2_000)
            .unwrap();
        called.refused("the run is another workflow's");
    }
}
