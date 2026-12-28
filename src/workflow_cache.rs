//! Schema-24 visual `cache` nodes and the workspace SQLite TTL cache store.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::workspace_vars::interpolate_with;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const IR_VERSION: u32 = 24;
pub(crate) const SCHEMA_VERSION: i64 = 45;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_notify::SCHEMA_VERSION);

const MAX_NAMESPACE: usize = 64;
const MAX_TEMPLATE: usize = 4_096;
const MAX_LIST: u32 = 80;
const DEFAULT_LIST: u32 = 40;
const DEFAULT_TTL: i64 = 3_600;
const PREVIEW_CHARS: usize = 160;
static ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspace_cache (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    namespace TEXT NOT NULL,
    cache_key TEXT NOT NULL,
    key_hash TEXT NOT NULL,
    value_json TEXT NOT NULL,
    ttl_seconds INTEGER NOT NULL,
    expires_at INTEGER,
    hit_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(workspace_id, namespace, key_hash)
);
CREATE INDEX IF NOT EXISTS workspace_cache_workspace
    ON workspace_cache(workspace_id, namespace, updated_at DESC, id);
CREATE INDEX IF NOT EXISTS workspace_cache_expiry
    ON workspace_cache(workspace_id, expires_at);
PRAGMA user_version=45;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

fn default_mode() -> CacheMode {
    CacheMode::Get
}

fn default_namespace() -> String {
    "default".into()
}

fn default_key_template() -> String {
    "{{input.query}}".into()
}

fn default_value_template() -> String {
    "{{input.reply}}".into()
}

fn default_ttl() -> i64 {
    DEFAULT_TTL
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheMode {
    #[default]
    Get,
    Set,
    GetOrPass,
    Invalidate,
}

impl CacheMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "get",
            Self::Set => "set",
            Self::GetOrPass => "get_or_pass",
            Self::Invalidate => "invalidate",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Get | Self::GetOrPass => "GET",
            Self::Set => "SET",
            Self::Invalidate => "INVALIDATE",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheBinding {
    #[serde(default = "default_mode")]
    pub mode: CacheMode,
    #[serde(default = "default_namespace")]
    pub namespace: String,
    #[serde(default = "default_key_template")]
    pub key_template: String,
    #[serde(default = "default_value_template")]
    pub value_template: String,
    #[serde(default = "default_ttl")]
    pub ttl_seconds: i64,
}

impl Default for CacheBinding {
    fn default() -> Self {
        Self {
            mode: default_mode(),
            namespace: default_namespace(),
            key_template: default_key_template(),
            value_template: default_value_template(),
            ttl_seconds: default_ttl(),
        }
    }
}

impl CacheBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_namespace(&self.namespace) {
            return Err(Error::Invalid(
                "cache namespace must be 1 to 64 letters, digits, hyphen, or underscore".into(),
            ));
        }
        if self.mode != CacheMode::Invalidate
            && (!valid_text(&self.key_template, MAX_TEMPLATE, true)
                || contains_secret_material(&self.key_template))
        {
            return Err(Error::Invalid(
                "cache key_template is empty, too large, or contains secret material".into(),
            ));
        }
        if self.key_template.len() > MAX_TEMPLATE || contains_secret_material(&self.key_template) {
            return Err(Error::Invalid(
                "cache key_template is too large or contains secret material".into(),
            ));
        }
        if self.mode == CacheMode::Set
            && (!valid_text(&self.value_template, MAX_TEMPLATE, true)
                || contains_secret_material(&self.value_template))
        {
            return Err(Error::Invalid(
                "cache value_template is empty, too large, or contains secret material".into(),
            ));
        }
        if self.value_template.len() > MAX_TEMPLATE
            || contains_secret_material(&self.value_template)
        {
            return Err(Error::Invalid(
                "cache value_template is too large or contains secret material".into(),
            ));
        }
        if self.ttl_seconds < 0 || self.ttl_seconds > 31_536_000 {
            return Err(Error::Invalid(
                "cache ttl_seconds must be between 0 and 31536000".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheEntry {
    pub id: String,
    pub workspace_id: String,
    pub namespace: String,
    pub cache_key: String,
    pub key_hash: String,
    pub value: Value,
    pub value_preview: String,
    pub ttl_seconds: i64,
    pub expires_at: Option<i64>,
    pub ttl_remaining_s: Option<i64>,
    pub hit_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheList {
    pub entries: Vec<CacheEntry>,
    pub total_entries: u32,
    pub total_hits: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CacheTestRequest {
    /// Explicitly apply the action instead of rolling back the preview.
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub mode: CacheMode,
    #[serde(default = "default_namespace")]
    pub namespace: String,
    #[serde(default = "default_key_template")]
    pub key_template: String,
    #[serde(default = "default_value_template")]
    pub value_template: String,
    #[serde(default = "default_ttl")]
    pub ttl_seconds: i64,
    #[serde(default)]
    pub input: Payload,
}

impl CacheTestRequest {
    fn binding(&self) -> CacheBinding {
        CacheBinding {
            mode: self.mode,
            namespace: self.namespace.clone(),
            key_template: self.key_template.clone(),
            value_template: self.value_template.clone(),
            ttl_seconds: self.ttl_seconds,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct CacheClearRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub namespace: Option<String>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id() -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("cch-{}-{seq}", now_ms())
}

fn valid_namespace(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAMESPACE
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn key_hash(cache_key: &str) -> String {
    format!("{:x}", Sha256::digest(cache_key.as_bytes()))
}

fn payload_lookup<'a>(input: &'a Payload, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut current = input.get(first)?;
    for part in parts {
        current = current.as_object()?.get(part)?;
    }
    Some(current)
}

fn stringify(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn interpolate_cache(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<String> {
    if template.len() > MAX_TEMPLATE {
        return Err(Error::Invalid("cache template exceeds 4 KiB".into()));
    }
    // Resolve cache-specific trigger aliases in the same pass as ordinary
    // tokens; returned data must never be scanned for another expression.
    interpolate_with(template, vars, input, |raw| {
        let path = raw
            .strip_prefix("trigger.")
            .filter(|_| !raw.contains('|'))?;
        Some(
            payload_lookup(input, &format!("trigger.{path}"))
                .or_else(|| payload_lookup(input, &format!("webhook.{path}")))
                .or_else(|| payload_lookup(input, path))
                .or_else(|| {
                    path.strip_prefix("body.")
                        .and_then(|body| payload_lookup(input, body).or_else(|| input.get(body)))
                })
                .map(stringify)
                .unwrap_or_default(),
        )
    })
}

fn parse_cached_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()))
}

fn cache_value_has_secret(raw: &str, value: &Value) -> bool {
    contains_secret_material(raw) || contains_secret_material(&value.to_string())
}

fn preview_value(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    if text.chars().count() <= PREVIEW_CHARS {
        text
    } else {
        format!("{}…", text.chars().take(PREVIEW_CHARS).collect::<String>())
    }
}

fn expires_at(now: i64, ttl_seconds: i64) -> Option<i64> {
    if ttl_seconds == 0 {
        None
    } else {
        Some(now.saturating_add(ttl_seconds.saturating_mul(1_000)))
    }
}

fn is_live(expires_at: Option<i64>, ttl_seconds: i64, now: i64) -> bool {
    ttl_seconds == 0 || expires_at.is_some_and(|expiry| expiry > now)
}

fn ttl_remaining(expires_at: Option<i64>, ttl_seconds: i64, now: i64) -> Option<i64> {
    if ttl_seconds == 0 {
        None
    } else {
        expires_at.map(|expiry| expiry.saturating_sub(now).max(0) / 1_000)
    }
}

fn entry_from_row(row: &Row<'_>, now: i64) -> rusqlite::Result<CacheEntry> {
    let value_json: String = row.get(5)?;
    let value = parse_cached_value(&value_json);
    // Historical rows can predate the content check; do not disclose them.
    let value = if cache_value_has_secret(&value_json, &value) {
        json!("***")
    } else {
        value
    };
    let cache_key: String = row.get(3)?;
    let (cache_key, key_hash) = if contains_secret_material(&cache_key) {
        ("***".into(), "***".into())
    } else {
        (cache_key, row.get(4)?)
    };
    let ttl_seconds: i64 = row.get(6)?;
    let expires_at: Option<i64> = row.get(7)?;
    Ok(CacheEntry {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        namespace: row.get(2)?,
        cache_key,
        key_hash,
        value_preview: preview_value(&value),
        value,
        ttl_seconds,
        expires_at,
        ttl_remaining_s: ttl_remaining(expires_at, ttl_seconds, now),
        hit_count: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

const CACHE_SELECT: &str = "SELECT id,workspace_id,namespace,cache_key,key_hash,value_json,ttl_seconds,expires_at,hit_count,created_at,updated_at FROM workspace_cache";

struct CacheLookup {
    id: String,
    value_json: String,
    ttl_seconds: i64,
    expires_at: Option<i64>,
    hit_count: i64,
}

fn merge_output(input: &Payload, extra: Payload) -> Result<Payload> {
    let mut output = input.clone();
    output.extend(extra);
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn apply_cache(
    store: &mut SqliteStore,
    binding: &CacheBinding,
    input: &Payload,
    workspace_id: &str,
    workflow_id: Option<&str>,
    plan: bool,
) -> Result<Payload> {
    let vars = workflow_id
        .map(|id| store.vars_for_workflow(id).unwrap_or_default())
        .unwrap_or_default();
    let scoped_owned = workflow_id.map(|id| store.scoped_input_for_workflow(id, input));
    let scoped = scoped_owned.as_ref().unwrap_or(input);
    apply_cache_scoped(store, binding, input, workspace_id, scoped, &vars, plan)
}

// The runtime supplies the actual run's scope; the editor-only wrapper above
// may supply a preview scope. Only the original input is forwarded downstream.
fn apply_cache_scoped(
    store: &mut SqliteStore,
    binding: &CacheBinding,
    input: &Payload,
    workspace_id: &str,
    scoped: &Payload,
    vars: &BTreeMap<String, String>,
    plan: bool,
) -> Result<Payload> {
    binding.validate()?;
    if plan {
        let mut extra = Payload::new();
        extra.insert("planned".into(), Value::Bool(true));
        extra.insert("status".into(), json!(binding.mode.as_str()));
        extra.insert("namespace".into(), json!(binding.namespace));
        extra.insert("cache_mode".into(), json!(binding.mode.as_str()));
        extra.insert("cost_usd".into(), json!(0.0));
        return merge_output(input, extra);
    }
    match binding.mode {
        CacheMode::Get | CacheMode::GetOrPass => {
            store.cache_get(workspace_id, binding, input, scoped, vars)
        }
        CacheMode::Set => store.cache_set(workspace_id, binding, input, scoped, vars),
        CacheMode::Invalidate => store.cache_invalidate(workspace_id, binding, input, scoped, vars),
    }
}

pub fn planned_cache_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let _ = (tx, run);
    let binding = node
        .cache
        .as_ref()
        .ok_or_else(|| Error::Invalid("cache nodes require a cache binding".into()))?;
    binding.validate()?;
    let mut extra = Payload::new();
    extra.insert("planned".into(), Value::Bool(true));
    extra.insert("status".into(), json!(binding.mode.as_str()));
    extra.insert("namespace".into(), json!(binding.namespace));
    extra.insert("cache_mode".into(), json!(binding.mode.as_str()));
    extra.insert("cost_usd".into(), json!(0.0));
    merge_output(&input, extra)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_cache(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Cache || node.cache.is_some())
            {
                return Err(Error::Invalid(
                    "cache nodes require workflow schema_version 24".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Cache {
                continue;
            }
            let binding = node
                .cache
                .as_ref()
                .ok_or_else(|| Error::Invalid("cache nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    /// Deletes every expired cache entry, in every workspace. Entries used to
    /// leave only when their workspace's cache was next used; the janitor
    /// calls this on a timer, so an idle system honours the TTL as well.
    pub fn purge_expired_cache_everywhere(&mut self, now: i64) -> Result<usize> {
        Ok(self.connection.execute(
            "DELETE FROM workspace_cache
             WHERE ttl_seconds != 0 AND expires_at IS NOT NULL AND expires_at <= ?1",
            [now],
        )?)
    }

    fn purge_expired_cache(&mut self, workspace_id: &str, now: i64) -> Result<()> {
        self.connection.execute(
            "DELETE FROM workspace_cache
             WHERE workspace_id=?1 AND ttl_seconds != 0 AND expires_at IS NOT NULL AND expires_at <= ?2",
            params![workspace_id, now],
        )?;
        Ok(())
    }

    fn lookup_cache_row(
        &self,
        workspace_id: &str,
        namespace: &str,
        hash: &str,
    ) -> Result<Option<CacheLookup>> {
        Ok(self
            .connection
            .query_row(
                "SELECT id, value_json, ttl_seconds, expires_at, hit_count
                 FROM workspace_cache
                 WHERE workspace_id=?1 AND namespace=?2 AND key_hash=?3",
                params![workspace_id, namespace, hash],
                |row| {
                    Ok(CacheLookup {
                        id: row.get(0)?,
                        value_json: row.get(1)?,
                        ttl_seconds: row.get(2)?,
                        expires_at: row.get(3)?,
                        hit_count: row.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    fn cache_get(
        &mut self,
        workspace_id: &str,
        binding: &CacheBinding,
        input: &Payload,
        scoped: &Payload,
        vars: &BTreeMap<String, String>,
    ) -> Result<Payload> {
        let now = now_ms();
        self.purge_expired_cache(workspace_id, now)?;
        let cache_key = interpolate_cache(&binding.key_template, vars, scoped)?;
        if cache_key.trim().is_empty() {
            return Err(Error::Invalid(
                "cache key resolved to an empty value".into(),
            ));
        }
        if contains_secret_material(&cache_key) {
            return Err(Error::Invalid(
                "cache keys cannot include secret material".into(),
            ));
        }
        let hash = key_hash(&cache_key);
        let mut extra = Payload::new();
        extra.insert("cache_key".into(), json!(cache_key));
        extra.insert("namespace".into(), json!(binding.namespace));
        extra.insert("cache_mode".into(), json!(binding.mode.as_str()));
        extra.insert("cost_usd".into(), json!(0.0));
        match self.lookup_cache_row(workspace_id, &binding.namespace, &hash)? {
            Some(row) if is_live(row.expires_at, row.ttl_seconds, now) => {
                let value = parse_cached_value(&row.value_json);
                if cache_value_has_secret(&row.value_json, &value) {
                    return Err(Error::Invalid(
                        "cached value contains secret material".into(),
                    ));
                }
                let next_hits = row.hit_count.saturating_add(1);
                self.connection.execute(
                    "UPDATE workspace_cache SET hit_count=?2, updated_at=?3 WHERE id=?1",
                    params![row.id, next_hits, now],
                )?;
                extra.insert("hit".into(), Value::Bool(true));
                extra.insert("status".into(), json!("hit"));
                extra.insert("value".into(), value.clone());
                extra.insert("hit_count".into(), json!(next_hits));
                if let Value::Object(map) = value {
                    for (key, item) in map {
                        extra.entry(key).or_insert(item);
                    }
                }
                merge_output(input, extra)
            }
            _ => {
                extra.insert("hit".into(), Value::Bool(false));
                extra.insert("status".into(), json!("miss"));
                extra.insert("value".into(), Value::Null);
                merge_output(input, extra)
            }
        }
    }

    fn cache_set(
        &mut self,
        workspace_id: &str,
        binding: &CacheBinding,
        input: &Payload,
        scoped: &Payload,
        vars: &BTreeMap<String, String>,
    ) -> Result<Payload> {
        let now = now_ms();
        self.purge_expired_cache(workspace_id, now)?;
        let cache_key = interpolate_cache(&binding.key_template, vars, scoped)?;
        if cache_key.trim().is_empty() {
            return Err(Error::Invalid(
                "cache key resolved to an empty value".into(),
            ));
        }
        let rendered = interpolate_cache(&binding.value_template, vars, scoped)?;
        if contains_secret_material(&rendered) || contains_secret_material(&cache_key) {
            return Err(Error::Invalid(
                "cache entries cannot include secret material".into(),
            ));
        }
        let value = if rendered.trim().is_empty() {
            Value::Object(input.clone())
        } else {
            parse_cached_value(&rendered)
        };
        let value_json = serde_json::to_string(&value)
            .map_err(|_| Error::Invalid("invalid cache value".into()))?;
        if cache_value_has_secret(&value_json, &value) {
            return Err(Error::Invalid(
                "cache entries cannot include secret material".into(),
            ));
        }
        if value_json.len() > crate::model::MAX_PAYLOAD_BYTES {
            return Err(Error::Invalid("cache value exceeds 64 KiB".into()));
        }
        let hash = key_hash(&cache_key);
        let expiry = expires_at(now, binding.ttl_seconds);
        let existing = self.lookup_cache_row(workspace_id, &binding.namespace, &hash)?;
        if let Some(row) = existing {
            self.connection.execute(
                "UPDATE workspace_cache
                 SET cache_key=?2, value_json=?3, ttl_seconds=?4, expires_at=?5, hit_count=?6, updated_at=?7
                 WHERE id=?1",
                params![
                    row.id,
                    cache_key,
                    value_json,
                    binding.ttl_seconds,
                    expiry,
                    row.hit_count,
                    now
                ],
            )?;
        } else {
            self.connection.execute(
                "INSERT INTO workspace_cache(
                    id,workspace_id,namespace,cache_key,key_hash,value_json,ttl_seconds,expires_at,hit_count,created_at,updated_at
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,0,?9,?9)",
                params![
                    next_id(),
                    workspace_id,
                    binding.namespace,
                    cache_key,
                    hash,
                    value_json,
                    binding.ttl_seconds,
                    expiry,
                    now
                ],
            )?;
        }
        let mut extra = Payload::new();
        extra.insert("stored".into(), Value::Bool(true));
        extra.insert("status".into(), json!("stored"));
        extra.insert("cache_key".into(), json!(cache_key));
        extra.insert("namespace".into(), json!(binding.namespace));
        extra.insert("ttl_seconds".into(), json!(binding.ttl_seconds));
        extra.insert("cache_mode".into(), json!("set"));
        extra.insert("cost_usd".into(), json!(0.0));
        merge_output(input, extra)
    }

    fn cache_invalidate(
        &mut self,
        workspace_id: &str,
        binding: &CacheBinding,
        input: &Payload,
        scoped: &Payload,
        vars: &BTreeMap<String, String>,
    ) -> Result<Payload> {
        let now = now_ms();
        self.purge_expired_cache(workspace_id, now)?;
        let template = binding.key_template.trim();
        let count = if template.is_empty() || template == "*" {
            self.connection.execute(
                "DELETE FROM workspace_cache WHERE workspace_id=?1 AND namespace=?2",
                params![workspace_id, binding.namespace],
            )?
        } else {
            let cache_key = interpolate_cache(&binding.key_template, vars, scoped)?;
            if contains_secret_material(&cache_key) {
                return Err(Error::Invalid(
                    "cache keys cannot include secret material".into(),
                ));
            }
            let hash = key_hash(&cache_key);
            self.connection.execute(
                "DELETE FROM workspace_cache WHERE workspace_id=?1 AND namespace=?2 AND key_hash=?3",
                params![workspace_id, binding.namespace, hash],
            )?
        };
        let mut extra = Payload::new();
        extra.insert("invalidated".into(), json!(count as u32));
        extra.insert("status".into(), json!("invalidated"));
        extra.insert("namespace".into(), json!(binding.namespace));
        extra.insert("cache_mode".into(), json!("invalidate"));
        extra.insert("cost_usd".into(), json!(0.0));
        merge_output(input, extra)
    }

    pub fn list_cache(
        &self,
        workspace_id: Option<&str>,
        namespace: Option<&str>,
        query: Option<&str>,
        limit: Option<u32>,
    ) -> Result<CacheList> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        if let Some(namespace) = namespace
            && !valid_namespace(namespace)
        {
            return Err(Error::Invalid("invalid cache namespace".into()));
        }
        let now = now_ms();
        let limit = limit.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let mut sql = format!(
            "{CACHE_SELECT} WHERE workspace_id=?1 AND (ttl_seconds=0 OR expires_at IS NULL OR expires_at>?2)"
        );
        if namespace.is_some() {
            sql.push_str(" AND namespace=?3");
        }
        if query.is_some() {
            sql.push_str(if namespace.is_some() {
                " AND (cache_key LIKE ?4 OR value_json LIKE ?4 OR namespace LIKE ?4)"
            } else {
                " AND (cache_key LIKE ?3 OR value_json LIKE ?3 OR namespace LIKE ?3)"
            });
        }
        sql.push_str(" ORDER BY updated_at DESC, id DESC LIMIT ?");
        let like = query.map(|value| format!("%{value}%"));
        let mut statement = self.connection.prepare(&sql)?;
        let entries = match (namespace, like.as_deref()) {
            (Some(namespace), Some(like)) => statement
                .query_map(params![workspace_id, now, namespace, like, limit], |row| {
                    entry_from_row(row, now)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            (Some(namespace), None) => statement
                .query_map(params![workspace_id, now, namespace, limit], |row| {
                    entry_from_row(row, now)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            (None, Some(like)) => statement
                .query_map(params![workspace_id, now, like, limit], |row| {
                    entry_from_row(row, now)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
            (None, None) => statement
                .query_map(params![workspace_id, now, limit], |row| {
                    entry_from_row(row, now)
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?,
        };
        let total_entries: u32 = self.connection.query_row(
            "SELECT COUNT(*) FROM workspace_cache
             WHERE workspace_id=?1 AND (ttl_seconds=0 OR expires_at IS NULL OR expires_at>?2)",
            params![workspace_id, now],
            |row| row.get(0),
        )?;
        let total_hits: i64 = self.connection.query_row(
            "SELECT COALESCE(SUM(hit_count),0) FROM workspace_cache WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        Ok(CacheList {
            entries,
            total_entries,
            total_hits,
        })
    }

    pub fn cache_entry(&self, id: &str) -> Result<CacheEntry> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid cache id".into()));
        }
        let now = now_ms();
        self.connection
            .query_row(&format!("{CACHE_SELECT} WHERE id=?1"), [id], |row| {
                entry_from_row(row, now)
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn delete_cache_entry(&mut self, id: &str) -> Result<CacheEntry> {
        let entry = self.cache_entry(id)?;
        self.connection
            .execute("DELETE FROM workspace_cache WHERE id=?1", [id])?;
        Ok(entry)
    }

    pub fn clear_cache(
        &mut self,
        workspace_id: Option<&str>,
        namespace: Option<&str>,
    ) -> Result<u32> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let deleted = if let Some(namespace) = namespace {
            if !valid_namespace(namespace) {
                return Err(Error::Invalid("invalid cache namespace".into()));
            }
            self.connection.execute(
                "DELETE FROM workspace_cache WHERE workspace_id=?1 AND namespace=?2",
                params![workspace_id, namespace],
            )?
        } else {
            self.connection.execute(
                "DELETE FROM workspace_cache WHERE workspace_id=?1",
                [&workspace_id],
            )?
        };
        Ok(deleted as u32)
    }

    pub fn test_cache_node(&mut self, request: &CacheTestRequest) -> Result<Payload> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        crate::model::validate_payload(&request.input)?;
        let action = |store: &mut Self| {
            let mut output = apply_cache(
                store,
                &request.binding(),
                &request.input,
                &workspace_id,
                None,
                false,
            )?;
            output.insert(
                "test_mode".into(),
                json!(if request.apply { "apply" } else { "preview" }),
            );
            crate::model::validate_payload(&output)?;
            Ok(output)
        };
        if request.apply {
            action(self)
        } else {
            self.preview_node(action)
        }
    }

    pub fn execute_cache_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding = claim
            .node
            .cache
            .clone()
            .ok_or_else(|| Error::Invalid("cache nodes require a cache binding".into()))?;
        let workspace_id = self
            .workflow_workspace_id(&view.workflow_id)
            .unwrap_or_else(|_| crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
        let vars = self
            .vars_for_workflow(&view.workflow_id)
            .unwrap_or_default();
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        match apply_cache_scoped(
            self,
            &binding,
            &claim.input,
            &workspace_id,
            &scoped,
            &vars,
            dry_run,
        ) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }
}

pub fn cached_smart_pipeline_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 24,
        "id": "cached-smart-ai-pipeline",
        "name": "Cached Smart AI Pipeline",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":160}},
            {"id":"lookup","kind":"cache","cache":{
                "mode":"get",
                "namespace":"smart-ai",
                "key_template":"smart-ai-pipeline",
                "value_template":"{{input.reply}}",
                "ttl_seconds":3600
            },"position":{"x":250,"y":150}},
            {"id":"cached","kind":"condition","predicate":{"op":"eq","path":["hit"],"value":true},"position":{"x":490,"y":150}},
            {"id":"reuse","kind":"set","fields":{"cached":true,"source":"cache"},"position":{"x":740,"y":40}},
            {"id":"route","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"Answer briefly: {{query}}"
            },
            "pin_enabled":true,
            "pinned_output":{"reply":"Cached smart pipeline reply.","model":"standard"},
            "position":{"x":740,"y":250}},
            {"id":"store","kind":"cache","cache":{
                "mode":"set",
                "namespace":"smart-ai",
                "key_template":"smart-ai-pipeline",
                "value_template":"{{reply}}",
                "ttl_seconds":3600
            },"position":{"x":980,"y":250}},
            {"id":"alert","kind":"notify","notify":{
                "channel":"in_app",
                "title":"Cached pipeline stored a fresh reply",
                "message":"{{reply}}",
                "severity":"success",
                "dry_run": true
            },"position":{"x":1220,"y":250}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"lookup","to_port":"main"},
            {"from":"lookup","from_port":"main","to":"cached","to_port":"main"},
            {"from":"cached","from_port":"true","to":"reuse","to_port":"main"},
            {"from":"cached","from_port":"false","to":"route","to_port":"main"},
            {"from":"route","from_port":"main","to":"store","to_port":"main"},
            {"from":"store","from_port":"main","to":"alert","to_port":"main"}
        ]
    }))
    .expect("cached smart pipeline template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "cached-smart-ai-pipeline".into(),
        name: "Cached Smart AI Pipeline".into(),
        summary: "Look up a TTL cache, reuse hits at $0, otherwise route through the model router, store the reply, and notify. Run twice to see CACHE HIT and the profiler heatmap.".into(),
        schema_version: 24,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_cache_does_not_read_a_future_nodes_previous_output() {
        let mut db = SqliteStore::open(":memory:").unwrap();
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":24, "id":"cache-scope", "name":"Cache scope",
            "permission_mode":"full_access",
            "nodes":[
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"cache","kind":"cache","cache":{
                    "mode":"set","namespace":"scope-test","key_template":"before={{later.marker}}",
                    "value_template":"seen={{later.marker}}","ttl_seconds":3600}},
                {"id":"later","kind":"set","fields":{"marker":"previous-run-only"}}
            ],
            "edges":[
                {"from":"start","from_port":"main","to":"cache","to_port":"main"},
                {"from":"cache","from_port":"main","to":"later","to_port":"main"}
            ]
        }))
        .unwrap();
        db.publish(crate::model::Publication {
            workflow,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
        for start in [10, 100] {
            let run = db
                .submit(
                    crate::model::StartRun {
                        workflow_id: "cache-scope".into(),
                        input: Payload::new(),
                        idempotency_key: None,
                        revision: None,
                        stop_after: None,
                    },
                    start,
                )
                .unwrap();
            for now in start + 1..start + 20 {
                let Some(claim) = db.claim("scope-worker", now).unwrap() else {
                    break;
                };
                if claim.node.id == "cache" {
                    db.execute_cache_claim(&claim, now).unwrap();
                } else {
                    let mut output = claim.input.clone();
                    if claim.node.id == "later" {
                        output.insert("marker".into(), json!("previous-run-only"));
                    }
                    db.finish(&claim, &output, now).unwrap();
                }
            }
            let view = db.run(run.run_id).unwrap();
            assert_eq!(view.state, "succeeded");
            let cache = view
                .steps
                .iter()
                .find(|step| step.node_id == "cache")
                .unwrap();
            let output = cache.output.as_ref().unwrap();
            assert_eq!(output["cache_key"], "before={{later.marker}}");
        }
    }

    #[test]
    fn cache_binding_defaults_and_rejects_secrets() {
        let binding = CacheBinding::default();
        binding.validate().unwrap();
        let mut secret = binding.clone();
        secret.key_template = "sk-secretvalue".into();
        assert!(secret.validate().is_err());
    }

    #[test]
    fn cache_secret_check_covers_serialized_values_and_object_keys() {
        let secret = format!("{}{}", "sk-", "example".repeat(4));
        let key = Value::Object(serde_json::Map::from_iter([(
            secret.clone(),
            json!("value"),
        )]));
        let nested = json!({"items":[{"note":secret}]});
        assert!(cache_value_has_secret(&key.to_string(), &key));
        assert!(cache_value_has_secret(&nested.to_string(), &nested));
        assert!(!cache_value_has_secret(
            r#"{"task":"risk-assessment"}"#,
            &json!({"task":"risk-assessment"})
        ));
    }

    #[test]
    fn trigger_templates_resolve_webhook_body() {
        let mut input = Payload::new();
        input.insert("webhook".into(), json!({"body": {"topic": "billing"}}));
        let vars = BTreeMap::new();
        let rendered = interpolate_cache("{{trigger.body.topic}}", &vars, &input).unwrap();
        assert_eq!(rendered, "billing");
    }

    #[test]
    fn cache_trigger_data_is_never_interpreted_as_a_second_template() {
        let input = Payload::from_iter([
            (
                "webhook".into(),
                json!({"body":{"topic":"{{input.marker}}"}}),
            ),
            ("marker".into(), json!("actual")),
        ]);
        let vars = BTreeMap::new();
        assert_eq!(
            interpolate_cache("{{trigger.body.topic}}/{{input.marker}}", &vars, &input).unwrap(),
            "{{input.marker}}/actual"
        );
        assert_eq!(
            interpolate_cache("{{input.marker | upper}}", &vars, &input).unwrap(),
            "ACTUAL"
        );
    }
}
