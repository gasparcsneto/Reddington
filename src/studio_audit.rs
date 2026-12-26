//! Workspace audit log for Studio mutations. Secret values are never persisted.
use crate::model::{Error, Result, valid_id};
use crate::model_providers::contains_secret_material;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_nodes::redact_value;
use crate::workflow_resilience::redact_summary;
use rusqlite::{Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(i64::MAX)
}

pub(crate) const SCHEMA_VERSION: i64 = 51;
const _: () = assert!(SCHEMA_VERSION > crate::run_agent_steps::SCHEMA_VERSION);

const MAX_SUMMARY: usize = 400;
const MAX_LIST: usize = 500;
const DEFAULT_LIST: usize = 100;

const ENTITY_TYPES: &[&str] = &[
    "workflow",
    "credential",
    "trigger",
    "dlq",
    "variable",
    "budget",
    "published_api",
    "workspace",
    "test_suite",
    "arena",
];
const ACTIONS: &[&str] = &[
    "create", "update", "delete", "restore", "replay", "dismiss", "toggle", "publish", "vote",
];

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS audit_events (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    entity_type TEXT NOT NULL CHECK(entity_type IN ('workflow','credential','trigger','dlq','variable','budget','published_api','workspace','test_suite','arena')),
    entity_id TEXT NOT NULL,
    entity_name TEXT NOT NULL,
    action TEXT NOT NULL CHECK(action IN ('create','update','delete','restore','replay','dismiss','toggle','publish','vote')),
    summary TEXT NOT NULL,
    metadata_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS audit_events_workspace
    ON audit_events(workspace_id, created_at DESC, id);
CREATE INDEX IF NOT EXISTS audit_events_entity
    ON audit_events(entity_type, action, created_at DESC);
PRAGMA user_version=51;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuditEvent {
    pub id: String,
    pub workspace_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub entity_name: String,
    pub action: String,
    pub summary: String,
    pub metadata_json: Value,
    pub created_at: i64,
    /// Who made the change: a signed-in principal, `local-operator`, or `system`.
    pub actor: String,
    pub actor_role: String,
}

#[derive(Clone, Debug, Default)]
pub struct AuditQuery {
    pub workspace_id: Option<String>,
    pub entity_type: Option<String>,
    pub action: Option<String>,
    pub q: Option<String>,
    pub actor: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct AuditDraft<'a> {
    pub workspace_id: &'a str,
    pub entity_type: &'a str,
    pub entity_id: &'a str,
    pub entity_name: &'a str,
    pub action: &'a str,
    pub summary: &'a str,
    pub metadata: Value,
}

fn valid_entity_type(value: &str) -> bool {
    ENTITY_TYPES.contains(&value)
}

fn valid_action(value: &str) -> bool {
    ACTIONS.contains(&value)
}

fn sanitize_text(value: &str) -> String {
    let redacted = redact_summary(value);
    if contains_secret_material(&redacted) {
        "[redacted]".into()
    } else {
        redacted.chars().take(MAX_SUMMARY).collect()
    }
}

fn sanitize_metadata(value: &Value) -> Value {
    let redacted = redact_value(value);
    strip_secret_fields(&redacted)
}

fn strip_secret_fields(value: &Value) -> Value {
    match value {
        Value::String(text) if contains_secret_material(text) => json!("[redacted]"),
        Value::Array(items) => Value::Array(items.iter().map(strip_secret_fields).collect()),
        Value::Object(map) => {
            let mut cleaned = serde_json::Map::new();
            for (key, item) in map {
                let lowered = key.to_ascii_lowercase();
                if lowered == "value"
                    || lowered.contains("secret")
                    || lowered.contains("token")
                    || lowered.contains("password")
                    || lowered.contains("authorization")
                    || lowered.contains("api_key")
                {
                    cleaned.insert(key.clone(), json!("[redacted]"));
                } else {
                    cleaned.insert(key.clone(), strip_secret_fields(item));
                }
            }
            Value::Object(cleaned)
        }
        other => other.clone(),
    }
}

fn read_event(row: &Row<'_>) -> rusqlite::Result<AuditEvent> {
    let metadata: String = row.get(7)?;
    Ok(AuditEvent {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        entity_type: row.get(2)?,
        entity_id: row.get(3)?,
        entity_name: row.get(4)?,
        action: row.get(5)?,
        summary: row.get(6)?,
        metadata_json: decode(&metadata).unwrap_or(Value::Null),
        created_at: row.get(8)?,
        actor: row.get(9)?,
        actor_role: row.get(10)?,
    })
}

fn csv_escape(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

pub fn events_to_csv(events: &[AuditEvent]) -> String {
    let mut out = String::from(
        "id,workspace_id,entity_type,entity_id,entity_name,action,summary,created_at,actor,actor_role\n",
    );
    for event in events {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{}\n",
            csv_escape(&event.id),
            csv_escape(&event.workspace_id),
            csv_escape(&event.entity_type),
            csv_escape(&event.entity_id),
            csv_escape(&event.entity_name),
            csv_escape(&event.action),
            csv_escape(&event.summary),
            event.created_at,
            csv_escape(&event.actor),
            csv_escape(&event.actor_role)
        ));
    }
    out
}

impl SqliteStore {
    /// Names who is acting for the audit events recorded until it is cleared.
    pub fn set_audit_actor(&mut self, actor: Option<(String, String)>) {
        self.audit_actor = actor.filter(|(id, role)| valid_id(id) && valid_id(role));
    }

    pub fn record_audit(&mut self, draft: AuditDraft<'_>, now: i64) -> Result<AuditEvent> {
        let workspace_id = resolve_workspace_id(Some(draft.workspace_id))?;
        if !valid_entity_type(draft.entity_type) {
            return Err(Error::Invalid("invalid audit entity type".into()));
        }
        if !valid_action(draft.action) {
            return Err(Error::Invalid("invalid audit action".into()));
        }
        if draft.entity_id.is_empty() || draft.entity_id.len() > 120 {
            return Err(Error::Invalid("invalid audit entity id".into()));
        }
        let entity_name = sanitize_text(draft.entity_name);
        let summary = sanitize_text(draft.summary);
        let metadata = sanitize_metadata(&draft.metadata);
        let encoded = encode(&metadata)?;
        if contains_secret_material(&encoded)
            || contains_secret_material(&summary)
            || contains_secret_material(&entity_name)
        {
            return Err(Error::Invalid(
                "audit events cannot include secret material".into(),
            ));
        }
        let (actor, actor_role) = self.audit_actor.clone().unwrap_or_else(|| {
            (
                crate::access_roles::SYSTEM_ACTOR.to_owned(),
                crate::access_roles::SYSTEM_ACTOR.to_owned(),
            )
        });
        let id = format!(
            "aud-{}-{}",
            now,
            self.connection
                // Not a row count: with a keep time on the audit log, old rows
                // leave and a count could repeat an id within one millisecond.
                .query_row(
                    "SELECT COALESCE(MAX(rowid), 0) FROM audit_events",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap_or(0)
                + 1
        );
        self.connection.execute(
            "INSERT INTO audit_events(
                id, workspace_id, entity_type, entity_id, entity_name, action, summary, metadata_json, created_at, actor, actor_role
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                id,
                workspace_id,
                draft.entity_type,
                draft.entity_id,
                entity_name,
                draft.action,
                summary,
                encoded,
                now,
                actor,
                actor_role
            ],
        )?;
        self.audit_event(&id)
    }

    pub fn try_record_audit(&mut self, draft: AuditDraft<'_>, now: i64) {
        let _ = self.record_audit(draft, now);
    }

    pub fn rehome_workflow_audit(&self, workflow_id: &str, workspace_id: &str) -> Result<()> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection.execute(
            "UPDATE audit_events SET workspace_id=?2
             WHERE entity_type='workflow' AND entity_id=?1",
            params![workflow_id, workspace_id],
        )?;
        Ok(())
    }

    pub fn audit_event(&self, id: &str) -> Result<AuditEvent> {
        self.connection
            .query_row(
                "SELECT id, workspace_id, entity_type, entity_id, entity_name, action, summary, metadata_json, created_at, actor, actor_role
                 FROM audit_events WHERE id=?1",
                [id],
                read_event,
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Error::NotFound,
                other => other.into(),
            })
    }

    pub fn list_audit_events(&self, query: &AuditQuery) -> Result<Vec<AuditEvent>> {
        let workspace_id = query
            .workspace_id
            .as_deref()
            .map(|value| resolve_workspace_id(Some(value)))
            .transpose()?;
        if let Some(entity_type) = query.entity_type.as_deref()
            && !valid_entity_type(entity_type)
        {
            return Err(Error::Invalid("invalid audit entity type".into()));
        }
        if let Some(action) = query.action.as_deref()
            && !valid_action(action)
        {
            return Err(Error::Invalid("invalid audit action".into()));
        }
        let limit = query.limit.unwrap_or(DEFAULT_LIST).clamp(1, MAX_LIST);
        let mut statement = self.connection.prepare(
            "SELECT id, workspace_id, entity_type, entity_id, entity_name, action, summary, metadata_json, created_at, actor, actor_role
             FROM audit_events
             WHERE (?1 IS NULL OR workspace_id=?1)
               AND (?2 IS NULL OR entity_type=?2)
               AND (?3 IS NULL OR action=?3)
               AND (?5 IS NULL OR actor=?5)
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                workspace_id,
                query.entity_type.as_deref(),
                query.action.as_deref(),
                (limit * 4) as i64,
                query.actor.as_deref()
            ],
            read_event,
        )?;
        let needle = query
            .q
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.to_ascii_lowercase());
        let mut events = Vec::new();
        for row in rows {
            let event = row?;
            if let Some(needle) = &needle {
                let haystack = format!(
                    "{} {} {} {} {} {}",
                    event.entity_type,
                    event.entity_id,
                    event.entity_name,
                    event.action,
                    event.summary,
                    event.actor
                )
                .to_ascii_lowercase();
                if !haystack.contains(needle) {
                    continue;
                }
            }
            events.push(event);
            if events.len() >= limit {
                break;
            }
        }
        Ok(events)
    }
}
