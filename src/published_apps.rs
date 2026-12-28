//! Workspace-scoped published workflow apps, OpenAI-compatible invocation, and secret hygiene.
use crate::model::{Error, Payload, Result, RunView, valid_id, valid_text, validate_payload};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::resolve_workspace_id;
use crate::workspace_knowledge::redact_secrets;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub(crate) const SCHEMA_VERSION: i64 = 39;
const _: () = assert!(SCHEMA_VERSION > crate::workspace_knowledge::SCHEMA_VERSION);
pub const MAX_APPS: i64 = 128;
const MAX_SLUG: usize = 64;
const MAX_TITLE: usize = 160;
const MAX_DESCRIPTION: usize = 512;
const MAX_SCHEMA: usize = 16_384;
const MAX_OUTPUT: usize = 24_000;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS published_apps (
    id TEXT PRIMARY KEY,
    workflow_id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    mode TEXT NOT NULL CHECK(mode IN ('chat','form')),
    input_schema_json TEXT NOT NULL,
    auth_env_var TEXT,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    invocation_count INTEGER NOT NULL CHECK(invocation_count >= 0),
    last_invoked_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS published_apps_workspace
    ON published_apps(workspace_id, updated_at DESC, slug);
CREATE INDEX IF NOT EXISTS published_apps_slug
    ON published_apps(slug, enabled);
PRAGMA user_version=39;
";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishDraft {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub input_schema: Option<Value>,
    #[serde(default)]
    pub auth_env_var: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Hold the published app to the workflow's tests. Omitted keeps the current setting.
    #[serde(default)]
    pub require_tests: Option<bool>,
}

fn default_mode() -> String {
    "chat".into()
}

fn default_enabled() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PublishedApp {
    pub id: String,
    pub workflow_id: String,
    pub workspace_id: String,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub mode: String,
    pub input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_env_var: Option<String>,
    pub auth_required: bool,
    pub enabled: bool,
    /// Calls run the newest revision whose whole test suite passed.
    pub require_tests: bool,
    pub invocation_count: i64,
    pub last_invoked_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PublishedAppPublic {
    pub slug: String,
    pub title: String,
    pub description: String,
    pub mode: String,
    pub input_schema: Value,
    pub auth_required: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RunAppResponse {
    pub ok: bool,
    pub slug: String,
    pub run_id: i64,
    pub status: String,
    pub output: Value,
    pub duration_ms: i64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChatCompletionsRequest {
    pub model: String,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub stream: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChatMessage {
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub content: Value,
}

const APP_SELECT: &str = "SELECT id,workflow_id,workspace_id,slug,title,description,mode,input_schema_json,auth_env_var,enabled,invocation_count,last_invoked_at,created_at,updated_at,require_tests FROM published_apps";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

pub fn valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (1..=MAX_SLUG).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && (bytes[bytes.len() - 1].is_ascii_lowercase() || bytes[bytes.len() - 1].is_ascii_digit())
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
        && !slug.contains("--")
}

fn reject_secret_text(value: &str, field: &str) -> Result<()> {
    if contains_secret_material(value) {
        return Err(Error::Invalid(format!(
            "{field} cannot contain raw secret material"
        )));
    }
    Ok(())
}

fn normalize_auth_env(value: Option<String>) -> Result<Option<String>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let name = raw.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if contains_secret_material(name) || name.contains(' ') || name.contains('=') {
        return Err(Error::Invalid(
            "auth_env_var must be an environment variable name, not a raw token".into(),
        ));
    }
    if !valid_env_name(name) {
        return Err(Error::Invalid(
            "auth_env_var must be an uppercase environment variable name".into(),
        ));
    }
    Ok(Some(name.to_owned()))
}

fn normalize_mode(mode: &str) -> Result<String> {
    match mode.trim() {
        "chat" | "form" => Ok(mode.trim().to_owned()),
        _ => Err(Error::Invalid("mode must be chat or form".into())),
    }
}

fn normalize_schema(schema: Option<Value>) -> Result<String> {
    let value = schema.unwrap_or_else(|| json!({}));
    if !value.is_object() && !value.is_array() {
        return Err(Error::Invalid(
            "input_schema must be a JSON object or array".into(),
        ));
    }
    let encoded = encode(&value)?;
    if encoded.len() > MAX_SCHEMA {
        return Err(Error::Invalid("input_schema is too large".into()));
    }
    reject_secret_text(&encoded, "input_schema")?;
    Ok(encoded)
}

fn validate_draft(
    draft: &PublishDraft,
) -> Result<(String, String, String, String, String, Option<String>)> {
    let slug = draft.slug.trim().to_ascii_lowercase();
    if !valid_slug(&slug) {
        return Err(Error::Invalid(
            "slug must be unique URL-safe kebab-case".into(),
        ));
    }
    if !valid_text(draft.title.trim(), MAX_TITLE, false) {
        return Err(Error::Invalid("title is required".into()));
    }
    reject_secret_text(draft.title.trim(), "title")?;
    if draft.description.len() > MAX_DESCRIPTION {
        return Err(Error::Invalid("description is too large".into()));
    }
    reject_secret_text(&draft.description, "description")?;
    let mode = normalize_mode(&draft.mode)?;
    let schema = normalize_schema(draft.input_schema.clone())?;
    let auth = normalize_auth_env(draft.auth_env_var.clone())?;
    Ok((
        slug,
        draft.title.trim().to_owned(),
        draft.description.trim().to_owned(),
        mode,
        schema,
        auth,
    ))
}

fn row_app(row: &Row<'_>) -> rusqlite::Result<PublishedApp> {
    let schema_json: String = row.get(7)?;
    let auth_env_var: Option<String> = row.get(8)?;
    Ok(PublishedApp {
        id: row.get(0)?,
        workflow_id: row.get(1)?,
        workspace_id: row.get(2)?,
        slug: row.get(3)?,
        title: row.get(4)?,
        description: row.get(5)?,
        mode: row.get(6)?,
        input_schema: decode(&schema_json).unwrap_or_else(|_| json!({})),
        auth_required: auth_env_var.as_ref().is_some_and(|name| !name.is_empty()),
        auth_env_var,
        enabled: row.get::<_, i64>(9)? == 1,
        invocation_count: row.get(10)?,
        last_invoked_at: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        require_tests: row.get::<_, i64>(14)? == 1,
    })
}

impl PublishedApp {
    pub fn public_view(&self) -> PublishedAppPublic {
        PublishedAppPublic {
            slug: self.slug.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            mode: self.mode.clone(),
            input_schema: self.input_schema.clone(),
            auth_required: self.auth_required,
        }
    }
}

impl SqliteStore {
    pub fn list_published_apps(&self, workspace_id: &str) -> Result<Vec<PublishedApp>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(&format!(
            "{APP_SELECT} WHERE workspace_id=?1 AND enabled=1 ORDER BY updated_at DESC, slug"
        ))?;
        let rows = statement.query_map([&workspace_id], row_app)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn list_enabled_published_apps(&self) -> Result<Vec<PublishedApp>> {
        let mut statement = self
            .connection
            .prepare(&format!("{APP_SELECT} WHERE enabled=1 ORDER BY slug"))?;
        let rows = statement.query_map([], row_app)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn published_app_for_workflow(
        &self,
        workflow_id: &str,
        workspace_id: &str,
    ) -> Result<PublishedApp> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{APP_SELECT} WHERE workflow_id=?1 AND workspace_id=?2"),
                params![workflow_id, workspace_id],
                row_app,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn enabled_published_app_by_slug(&self, slug: &str) -> Result<PublishedApp> {
        let slug = slug.trim().to_ascii_lowercase();
        if !valid_slug(&slug) {
            return Err(Error::NotFound);
        }
        self.connection
            .query_row(
                &format!("{APP_SELECT} WHERE slug=?1 AND enabled=1"),
                [&slug],
                row_app,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn publish_workflow_app(
        &mut self,
        workflow_id: &str,
        draft: PublishDraft,
        now: i64,
    ) -> Result<PublishedApp> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let workspace_id = resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let assigned = self.workflow_workspace_id(workflow_id)?;
        if assigned != workspace_id {
            return Err(Error::NotFound);
        }
        let _ = self.revision(workflow_id, None)?;
        let (slug, title, description, mode, schema, auth) = validate_draft(&draft)?;
        let tx = self.write()?;
        if let Some(existing) = tx
            .query_row(
                &format!("{APP_SELECT} WHERE workflow_id=?1"),
                [workflow_id],
                row_app,
            )
            .optional()?
        {
            if existing.workspace_id != workspace_id {
                return Err(Error::NotFound);
            }
            let taken: Option<String> = tx
                .query_row(
                    "SELECT workflow_id FROM published_apps WHERE slug=?1 AND workflow_id!=?2",
                    params![slug, workflow_id],
                    |row| row.get(0),
                )
                .optional()?;
            if taken.is_some() {
                return Err(Error::Conflict("slug is already published".into()));
            }
            let require_tests = draft.require_tests.unwrap_or(existing.require_tests);
            require_passing_revision(
                &tx,
                &workspace_id,
                workflow_id,
                require_tests,
                draft.enabled,
            )?;
            tx.execute(
                "UPDATE published_apps SET slug=?2, title=?3, description=?4, mode=?5,
                 input_schema_json=?6, auth_env_var=?7, enabled=?8, updated_at=?9, require_tests=?10
                 WHERE workflow_id=?1",
                params![
                    workflow_id,
                    slug,
                    title,
                    description,
                    mode,
                    schema,
                    auth,
                    i64::from(draft.enabled),
                    now.max(existing.created_at),
                    i64::from(require_tests)
                ],
            )?;
            tx.commit()?;
            let app = self.published_app_for_workflow(workflow_id, &workspace_id)?;
            self.try_record_audit(
                crate::studio_audit::AuditDraft {
                    workspace_id: &app.workspace_id,
                    entity_type: "published_api",
                    entity_id: &app.id,
                    entity_name: &app.title,
                    action: "publish",
                    summary: "Updated published workflow app",
                    metadata: serde_json::json!({
                        "slug": app.slug,
                        "mode": app.mode,
                        "require_tests": app.require_tests,
                    }),
                },
                now,
            );
            return Ok(app);
        }
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM published_apps WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_APPS {
            return Err(Error::Invalid("published app limit reached".into()));
        }
        let taken: Option<String> = tx
            .query_row(
                "SELECT workflow_id FROM published_apps WHERE slug=?1",
                [&slug],
                |row| row.get(0),
            )
            .optional()?;
        if taken.is_some() {
            return Err(Error::Conflict("slug is already published".into()));
        }
        let require_tests = draft.require_tests.unwrap_or(false);
        require_passing_revision(
            &tx,
            &workspace_id,
            workflow_id,
            require_tests,
            draft.enabled,
        )?;
        let id = format!("app-{slug}");
        let id = if valid_id(&id) {
            id
        } else {
            format!("app-{}", &slug[..slug.len().min(60)])
        };
        tx.execute(
            "INSERT INTO published_apps(
                id,workflow_id,workspace_id,slug,title,description,mode,input_schema_json,
                auth_env_var,enabled,invocation_count,last_invoked_at,created_at,updated_at,require_tests
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,NULL,?11,?11,?12)",
            params![
                id,
                workflow_id,
                workspace_id,
                slug,
                title,
                description,
                mode,
                schema,
                auth,
                i64::from(draft.enabled),
                now,
                i64::from(require_tests)
            ],
        )?;
        tx.commit()?;
        let app = self.published_app_for_workflow(workflow_id, &workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &app.workspace_id,
                entity_type: "published_api",
                entity_id: &app.id,
                entity_name: &app.title,
                action: "publish",
                summary: "Published workflow app",
                metadata: serde_json::json!({
                    "slug": app.slug,
                    "mode": app.mode,
                    "require_tests": app.require_tests,
                }),
            },
            now,
        );
        Ok(app)
    }

    pub fn unpublish_workflow_app(
        &mut self,
        workflow_id: &str,
        workspace_id: &str,
        now: i64,
    ) -> Result<()> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let existing = self.published_app_for_workflow(workflow_id, &workspace_id)?;
        let tx = self.write()?;
        tx.execute(
            "UPDATE published_apps SET enabled=0, updated_at=?2 WHERE workflow_id=?1 AND workspace_id=?3",
            params![workflow_id, now.max(existing.created_at), workspace_id],
        )?;
        tx.commit()?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &existing.workspace_id,
                entity_type: "published_api",
                entity_id: &existing.id,
                entity_name: &existing.title,
                action: "delete",
                summary: "Unpublished workflow app",
                metadata: serde_json::json!({ "slug": existing.slug }),
            },
            now,
        );
        Ok(())
    }

    pub fn record_published_invocation(&mut self, slug: &str, now: i64) -> Result<PublishedApp> {
        let app = self.enabled_published_app_by_slug(slug)?;
        let tx = self.write()?;
        tx.execute(
            "UPDATE published_apps SET invocation_count=invocation_count+1, last_invoked_at=?2, updated_at=?2
             WHERE slug=?1 AND enabled=1",
            params![app.slug, now.max(app.created_at)],
        )?;
        tx.commit()?;
        self.enabled_published_app_by_slug(slug)
    }

    pub fn submit_published_run(
        &mut self,
        app: &PublishedApp,
        input: Payload,
        now: i64,
    ) -> Result<crate::model::Admission> {
        validate_payload(&input)?;
        let revision = self.published_revision(app)?;
        let admission = self.submit(
            crate::model::StartRun {
                stop_after: None,
                workflow_id: app.workflow_id.clone(),
                input,
                idempotency_key: None,
                revision,
            },
            now,
        )?;
        self.set_run_trigger_source(admission.run_id, "api")?;
        Ok(admission)
    }

    pub fn submit_published_run_from(
        &mut self,
        app: &PublishedApp,
        input: Payload,
        now: i64,
        source: &str,
    ) -> Result<crate::model::Admission> {
        self.submit_published_request(app, input, now, source, None)
    }

    /// Admits a run for a published endpoint. With the caller's
    /// `Idempotency-Key`, a request sent again is the run it started the
    /// first time: nothing is started, and `reused` says so.
    pub fn submit_published_request(
        &mut self,
        app: &PublishedApp,
        input: Payload,
        now: i64,
        source: &str,
        key: Option<&str>,
    ) -> Result<crate::model::Admission> {
        validate_payload(&input)?;
        let stored = key
            .map(|key| published_idempotency_key(app, key))
            .transpose()?;
        let domain = idempotency_domain(app);
        // A request sent again names the run it started, on the revision
        // that run has: what the endpoint serves by now, and whether its
        // tests still pass, is a matter for new requests. Only a run this
        // publication admitted under the key is that run.
        let earlier = match &stored {
            Some(stored) => self
                .connection
                .query_row(
                    "SELECT revision FROM runs
                     WHERE workflow_id=?1 AND idempotency_key=?2 AND idempotency_domain=?3",
                    params![app.workflow_id, stored, domain],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?,
            None => None,
        };
        let revision = match earlier {
            Some(revision) => Some(revision),
            None => self.published_revision(app)?,
        };
        let request = crate::model::StartRun {
            stop_after: None,
            workflow_id: app.workflow_id.clone(),
            input,
            idempotency_key: stored,
            revision,
        };
        let admission = if request.idempotency_key.is_some() {
            self.submit_in_domain(request, &domain, now)?
        } else {
            self.submit(request, now)?
        };
        if !admission.reused {
            self.set_run_trigger_source(admission.run_id, source)?;
        }
        Ok(admission)
    }
}

/// The header a caller of a published endpoint may send so that a request
/// can be sent again without starting a second run.
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
/// The header that marks an answer as the run of an earlier request.
pub const REPLAYED_HEADER: &str = "idempotent-replayed";
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 255;

/// What a stored key of a publication begins with. An id, which is what
/// every other way of starting a run uses as its key, holds no colon: the
/// two can never be the same text.
pub const STORED_KEY_PREFIX: &str = "p:";
const STORED_KEY_HEX: usize = 40;

/// Adds the column that says which way of starting runs holds a run's
/// idempotency key: empty for the run API, triggers and everything that
/// was there before; a publication's name for a published request.
pub(crate) fn migrate_idempotency(tx: &Transaction<'_>) -> Result<()> {
    let present: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name='idempotency_domain')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        tx.execute_batch("ALTER TABLE runs ADD COLUMN idempotency_domain TEXT;")?;
    }
    Ok(())
}

/// Which publication a key belongs to: this row of `published_apps` since
/// it was first published. Renaming its slug, or switching it off and on,
/// keeps it the same publication; one removed and made again is another.
pub fn idempotency_domain(app: &PublishedApp) -> String {
    format!("published:{}:{}", app.id, app.created_at)
}

/// Whether a stored key has the shape only a publication's key has.
pub fn is_published_key(stored: &str) -> bool {
    stored.strip_prefix(STORED_KEY_PREFIX).is_some_and(|hex| {
        hex.len() == STORED_KEY_HEX
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// The key a published request is stored under: never the caller's own
/// text, which may be anything a client library generates, and one space
/// per publication and per sign-in it asks for (the name of the variable
/// that holds its token, or none), so that a key used before the endpoint
/// asked for another sign-in names nothing afterwards.
pub fn published_idempotency_key(app: &PublishedApp, key: &str) -> Result<String> {
    if key.is_empty()
        || key.len() > MAX_IDEMPOTENCY_KEY_BYTES
        || !key.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(Error::Invalid(
            "Idempotency-Key must be 1 to 255 visible ASCII characters without spaces".into(),
        ));
    }
    let mut hash = Sha256::new();
    for part in [
        "reddington published idempotency v1",
        &idempotency_domain(app),
        app.auth_env_var.as_deref().unwrap_or(""),
    ] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.update(key.as_bytes());
    let digest = hash.finalize();
    let mut stored = String::with_capacity(STORED_KEY_PREFIX.len() + STORED_KEY_HEX);
    stored.push_str(STORED_KEY_PREFIX);
    for byte in &digest[..STORED_KEY_HEX / 2] {
        stored.push_str(&format!("{byte:02x}"));
    }
    Ok(stored)
}

/// Refuses to enable a published app held to its tests while no revision has passed them.
fn require_passing_revision(
    tx: &Transaction<'_>,
    workspace_id: &str,
    workflow_id: &str,
    require_tests: bool,
    enabled: bool,
) -> Result<()> {
    if !require_tests || !enabled {
        return Ok(());
    }
    let status = crate::release_gate::status(tx, workspace_id, workflow_id, true)?;
    if status.served_revision.is_none() {
        return Err(crate::release_gate::refusal(&status));
    }
    Ok(())
}

impl SqliteStore {
    /// The revision a call to `app` runs: `None` is the newest one. An app
    /// held to its tests runs the newest revision that passed them, and is
    /// refused while there is none.
    pub fn published_revision(&mut self, app: &PublishedApp) -> Result<Option<i64>> {
        if !app.require_tests {
            return Ok(None);
        }
        let tx = self.write()?;
        let status = crate::release_gate::status(&tx, &app.workspace_id, &app.workflow_id, true)?;
        tx.commit()?;
        match status.served_revision {
            Some(revision) => Ok(Some(revision)),
            None => Err(crate::release_gate::refusal(&status)),
        }
    }
}

pub fn tokens_match(expected: &str, provided: &str) -> bool {
    let left = Sha256::digest(expected.as_bytes());
    let right = Sha256::digest(provided.as_bytes());
    bool::from(left.ct_eq(&right))
}

pub fn bearer_token(header: Option<&str>) -> Option<&str> {
    let value = header?.trim();
    value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

pub fn authorize_published_app(app: &PublishedApp, authorization: Option<&str>) -> Result<()> {
    let Some(name) = app.auth_env_var.as_deref().filter(|name| !name.is_empty()) else {
        return Ok(());
    };
    let expected = std::env::var(name).unwrap_or_default();
    if expected.is_empty() {
        return Err(Error::Forbidden);
    }
    let Some(provided) = bearer_token(authorization) else {
        return Err(Error::Forbidden);
    };
    if tokens_match(&expected, provided) {
        Ok(())
    } else {
        Err(Error::Forbidden)
    }
}

fn value_as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn message_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| {
                part.get("text")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
                    .or_else(|| part.as_str().map(ToOwned::to_owned))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        other => value_as_text(other),
    }
}

/// An attachment submission is a whole, authenticated call, never a general
/// upload. Only small UTF-8 text files are handled here: extraction stays
/// bounded and does not start an external process while holding the store.
pub const APP_FILE_BYTES: usize = 256 * 1024;
pub const APP_FILE_BODY_BYTES: usize = 4 * APP_FILE_BYTES + 64 * 1024;

pub fn app_file_payload(
    content_type: &str,
    body: &[u8],
) -> Result<(Payload, Vec<crate::webhook_files::Incoming>)> {
    use crate::webhook_files::{RESERVED, Read, read};
    let invalid = || Error::Invalid("expected multipart payload and one to four text files".into());
    if !content_type
        .split(';')
        .next()
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("multipart/form-data"))
        || body.len() > APP_FILE_BODY_BYTES
    {
        return Err(invalid());
    }
    let Read::Files(mut fields, mut files) = read(Some(content_type), None, body)? else {
        return Err(invalid());
    };
    let value = fields.remove("payload").ok_or_else(invalid)?;
    let value: Value =
        serde_json::from_str(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if !fields.is_empty() || files.is_empty() {
        return Err(invalid());
    }
    let payload = normalize_run_payload(value)?;
    if RESERVED.iter().any(|key| payload.contains_key(*key)) {
        return Err(Error::Invalid(
            "attachment references are assigned by the server".into(),
        ));
    }
    for file in &mut files {
        let ext = file
            .filename
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        if file.field != "files"
            || file.bytes.is_empty()
            || file.bytes.len() > APP_FILE_BYTES
            || std::str::from_utf8(&file.bytes).is_err()
            || !matches!(ext.as_deref(), Some("txt" | "md" | "log"))
        {
            return Err(Error::Invalid(
                "attachments must be UTF-8 .txt, .md or .log files of at most 256 KiB".into(),
            ));
        }
        // Never trust a client-supplied MIME to choose an extractor.
        file.content_type = Some("text/plain".into());
    }
    Ok((payload, files))
}

pub fn normalize_run_payload(value: Value) -> Result<Payload> {
    let mut payload = match value {
        Value::Object(map) => map,
        Value::String(text) => {
            let mut map = Map::new();
            map.insert("prompt".into(), Value::String(text.clone()));
            map.insert("input".into(), Value::String(text));
            map
        }
        other => {
            let mut map = Map::new();
            map.insert("input".into(), other);
            map
        }
    };
    if let Some(prompt) = payload.get("prompt").cloned()
        && !payload.contains_key("input")
    {
        payload.insert("input".into(), prompt);
    }
    if let Some(input) = payload.get("input").cloned()
        && !payload.contains_key("prompt")
        && input.is_string()
    {
        payload.insert("prompt".into(), input);
    }
    validate_payload(&payload)?;
    Ok(payload)
}

pub fn chat_payload(messages: &[ChatMessage]) -> Result<Payload> {
    let mut prompt = String::new();
    let mut transcript = Vec::new();
    for message in messages {
        let text = message_text(&message.content);
        transcript.push(json!({
            "role": message.role,
            "content": text,
        }));
        if message.role == "user" && !text.is_empty() {
            prompt = text;
        }
    }
    if prompt.is_empty() {
        return Err(Error::Invalid("messages must include a user prompt".into()));
    }
    let context = transcript
        .iter()
        .map(|item| {
            format!(
                "{}: {}",
                item.get("role").and_then(Value::as_str).unwrap_or("user"),
                item.get("content").and_then(Value::as_str).unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut payload = Map::new();
    payload.insert("prompt".into(), Value::String(prompt.clone()));
    payload.insert("input".into(), Value::String(prompt));
    payload.insert("messages".into(), Value::Array(transcript));
    payload.insert("conversation".into(), Value::String(context));
    validate_payload(&payload)?;
    Ok(payload)
}

pub fn resolve_model_slug(model: &str) -> Result<String> {
    let trimmed = model.trim();
    let slug = trimmed
        .strip_prefix("reddington/")
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    if !valid_slug(&slug) {
        return Err(Error::Invalid(
            "model must be reddington/{slug} or a published slug".into(),
        ));
    }
    Ok(slug)
}

/// The text a published run answers with: the field a model node writes
/// (`reply`) first, then the fields other nodes write. `prompt` is not among
/// them: it is what the caller sent, and it used to come back as the answer
/// of every published workflow that ends in a model node.
fn preferred_text(output: &Payload) -> Option<String> {
    for key in [
        "reply",
        "transformed",
        "text",
        "content",
        "output",
        "message",
        "result",
        "context_text",
    ] {
        if let Some(Value::String(text)) = output.get(key)
            && !text.is_empty()
        {
            return Some(text.clone());
        }
    }
    None
}

pub fn run_output_value(run: &RunView) -> Value {
    if let Some((_, payload)) = run.output.iter().next_back()
        && let Some(text) = preferred_text(payload)
    {
        return Value::String(redact_secrets(&text));
    }
    if run.output.len() == 1
        && let Some(payload) = run.output.values().next()
    {
        if let Some(text) = preferred_text(payload) {
            return Value::String(redact_secrets(&text));
        }
        return redact_json(&Value::Object(payload.clone()));
    }
    let mut combined = Map::new();
    for (node, payload) in &run.output {
        combined.insert(node.clone(), Value::Object(payload.clone()));
    }
    // A run that produced nothing has no output. What the caller sent is not
    // an answer, and must not come back looking like one.
    if combined.is_empty() {
        Value::Null
    } else {
        redact_json(&Value::Object(combined))
    }
}

pub fn run_output_text(run: &RunView) -> String {
    match run_output_value(run) {
        Value::String(text) => text,
        Value::Null => String::new(),
        other => {
            let encoded = other.to_string();
            if encoded.len() > MAX_OUTPUT {
                encoded.chars().take(MAX_OUTPUT).collect()
            } else {
                encoded
            }
        }
    }
}

fn redact_json(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_secrets(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_json).collect()),
        Value::Object(map) => {
            let mut next = Map::new();
            for (key, item) in map {
                if crate::workspace_vars::looks_like_secret_key(key) {
                    next.insert(key.clone(), Value::String("[redacted]".into()));
                } else {
                    next.insert(key.clone(), redact_json(item));
                }
            }
            Value::Object(next)
        }
        other => other.clone(),
    }
}

pub fn duration_ms(run: &RunView, started_ms: i64) -> i64 {
    run.finished_ms
        .unwrap_or(started_ms)
        .saturating_sub(run.created_ms)
        .max(0)
}

pub fn openai_models(apps: &[PublishedApp]) -> Value {
    json!({
        "object": "list",
        "data": apps.iter().map(|app| json!({
            "id": format!("reddington/{}", app.slug),
            "object": "model",
            "created": app.created_at / 1000,
            "owned_by": "reddington",
        })).collect::<Vec<_>>(),
    })
}

/// What a run's model calls came to, as an OpenAI `usage` object. The counts
/// are the run's own record (the same figures its ceilings are judged by);
/// a run that called no model has zeros.
pub fn openai_usage(spent: &crate::run_limits::Spent) -> Value {
    json!({
        "prompt_tokens": spent.prompt_tokens,
        "completion_tokens": spent.completion_tokens,
        "total_tokens": spent.prompt_tokens.saturating_add(spent.completion_tokens),
    })
}

fn completion_id(run_id: i64) -> String {
    format!("chatcmpl-reddington-{run_id}")
}

/// One frame of a streamed completion: what a client that asked for
/// `stream: true` reads, in place of the whole object.
pub fn openai_chunk(
    app: &PublishedApp,
    run_id: i64,
    started_ms: i64,
    delta: Value,
    finish_reason: Option<&str>,
    usage: Option<Value>,
) -> Value {
    let mut chunk = json!({
        "id": completion_id(run_id),
        "object": "chat.completion.chunk",
        "created": started_ms / 1000,
        "model": format!("reddington/{}", app.slug),
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }],
        "reddington_run_id": run_id,
    });
    if let Some(usage) = usage {
        chunk["usage"] = usage;
    }
    chunk
}

pub fn openai_completion(
    app: &PublishedApp,
    run: &RunView,
    started_ms: i64,
    spent: &crate::run_limits::Spent,
) -> Value {
    json!({
        "id": completion_id(run.id),
        "object": "chat.completion",
        "created": started_ms / 1000,
        "model": format!("reddington/{}", app.slug),
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": run_output_text(run),
            },
            "finish_reason": "stop",
        }],
        "reddington_run_id": run.id,
        "usage": openai_usage(spent),
    })
}

pub fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub fn terminal_state(state: &str) -> bool {
    matches!(state, "succeeded" | "dead_letter" | "cancelled")
}

pub fn slug_from_title(title: &str) -> String {
    let mut slug: String = title
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    slug = slug.trim_matches('-').chars().take(MAX_SLUG).collect();
    if slug.is_empty() {
        "workflow".into()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(payload: &str, filename: &str, bytes: &[u8]) -> Vec<u8> {
        let mut body = format!(
            "--app\r\nContent-Disposition: form-data; name=\"payload\"\r\n\r\n{payload}\r\n--app\r\nContent-Disposition: form-data; name=\"files\"; filename=\"{filename}\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n--app--\r\n");
        body
    }

    #[test]
    fn published_attachments_are_bounded_text_and_cannot_supply_file_ids() {
        let kind = "multipart/form-data; boundary=app";
        let (payload, files) =
            app_file_payload(kind, &form(r#"{"prompt":"read it"}"#, "note.txt", b"hello")).unwrap();
        assert_eq!(payload["input"], json!("read it"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content_type.as_deref(), Some("text/plain"));
        assert_eq!(files[0].bytes, b"hello");
        for (payload, name, bytes) in [
            (r#"{"file_id":"other"}"#, "note.txt", b"hi".as_slice()),
            (r#"{"attachments":[]}"#, "note.txt", b"hi".as_slice()),
            ("{}", "note.pdf", b"hi".as_slice()),
            ("{}", "note.txt", b"\xff".as_slice()),
            ("{}", "note.txt", b"".as_slice()),
        ] {
            assert!(app_file_payload(kind, &form(payload, name, bytes)).is_err());
        }
        assert!(
            app_file_payload(
                kind,
                &form("{}", "note.txt", &vec![b'x'; APP_FILE_BYTES + 1])
            )
            .is_err()
        );
        assert!(app_file_payload("application/json", b"{}").is_err());
    }

    #[test]
    fn accepts_kebab_slugs_and_rejects_secrets() {
        assert!(valid_slug("rag-qa"));
        assert!(!valid_slug("RAG_QA"));
        assert!(!valid_slug("-bad"));
        let draft = PublishDraft {
            workspace_id: Some("default".into()),
            slug: "demo-app".into(),
            title: "Demo".into(),
            description: String::new(),
            mode: "chat".into(),
            input_schema: None,
            auth_env_var: Some("sk-raw-secret-token".into()),
            enabled: true,
            require_tests: None,
        };
        assert!(validate_draft(&draft).is_err());
        let env = PublishDraft {
            auth_env_var: Some("REDDINGTON_APP_TOKEN".into()),
            ..draft
        };
        assert!(validate_draft(&env).is_ok());
    }

    #[test]
    fn extracts_latest_user_prompt() {
        let payload = chat_payload(&[
            ChatMessage {
                role: "system".into(),
                content: json!("You are helpful."),
            },
            ChatMessage {
                role: "user".into(),
                content: json!("first"),
            },
            ChatMessage {
                role: "assistant".into(),
                content: json!("ok"),
            },
            ChatMessage {
                role: "user".into(),
                content: json!("latest prompt"),
            },
        ])
        .unwrap();
        assert_eq!(payload["prompt"], json!("latest prompt"));
        assert_eq!(
            resolve_model_slug("reddington/demo-app").unwrap(),
            "demo-app"
        );
    }

    #[test]
    fn the_answer_is_the_reply_and_never_the_prompt() {
        let payload = |value: Value| value.as_object().cloned().unwrap();
        assert_eq!(
            preferred_text(&payload(
                json!({"prompt": "what I asked", "reply": "what the model said"})
            )),
            Some("what the model said".into())
        );
        assert_eq!(
            preferred_text(&payload(json!({"reply": "said", "text": "extracted"}))),
            Some("said".into())
        );
        // What the caller sent is not an answer.
        assert_eq!(
            preferred_text(&payload(json!({"prompt": "what I asked"}))),
            None
        );
        assert_eq!(
            preferred_text(&payload(json!({"prompt": "asked", "result": "computed"}))),
            Some("computed".into())
        );
    }
}

#[cfg(test)]
mod idempotency_tests {
    use super::*;

    fn app(id: &str, created_at: i64, auth: Option<&str>) -> PublishedApp {
        PublishedApp {
            id: id.into(),
            workflow_id: "orders".into(),
            workspace_id: "default".into(),
            slug: "orders".into(),
            title: "Orders".into(),
            description: String::new(),
            mode: "form".into(),
            input_schema: serde_json::json!({}),
            auth_env_var: auth.map(str::to_owned),
            auth_required: auth.is_some(),
            enabled: true,
            require_tests: false,
            invocation_count: 0,
            last_invoked_at: None,
            created_at,
            updated_at: created_at,
        }
    }

    #[test]
    fn a_callers_key_is_stored_as_something_no_id_can_be() {
        let orders = app("app-orders", 10, None);
        let stored = published_idempotency_key(&orders, "req-1").unwrap();
        assert!(stored.starts_with("p:") && stored.len() == 42 && is_published_key(&stored));
        // The run API, triggers and continuations use ids as keys: never this.
        assert!(!valid_id(&stored));
        assert!(!stored.contains("req-1"));
        assert_eq!(stored, published_idempotency_key(&orders, "req-1").unwrap());
        assert_ne!(stored, published_idempotency_key(&orders, "req-2").unwrap());
        // Another publication, one made again later, or another sign-in: another key.
        for other in [
            app("app-refunds", 10, None),
            app("app-orders", 11, None),
            app("app-orders", 10, Some("ORDERS_APP_TOKEN")),
        ] {
            assert_ne!(stored, published_idempotency_key(&other, "req-1").unwrap());
        }
        // The slug is not part of it: a renamed publication keeps its keys.
        let mut renamed = orders.clone();
        renamed.slug = "orders-v2".into();
        assert_eq!(
            stored,
            published_idempotency_key(&renamed, "req-1").unwrap()
        );
        // Where one part ends and the next begins is part of it.
        assert_ne!(
            published_idempotency_key(&app("app-orders", 10, Some("AB")), "c").unwrap(),
            published_idempotency_key(&app("app-orders", 10, Some("A")), "Bc").unwrap()
        );
        // A stored key sent back as a caller's key names something else again.
        assert_ne!(stored, published_idempotency_key(&orders, &stored).unwrap());
    }

    #[test]
    fn only_the_stored_shape_is_a_publications_key() {
        let hex = "0123456789abcdef0123456789abcdef01234567";
        assert!(is_published_key(&format!("p:{hex}")));
        for other in [
            hex.to_owned(),
            format!("pub-{hex}"),
            format!("p:{}", &hex[1..]),
            format!("p:{hex}0"),
            format!("p:{}", hex.to_uppercase()),
            format!("P:{hex}"),
            format!("p:{}g", &hex[1..]),
            "p:".to_owned(),
            String::new(),
        ] {
            assert!(!is_published_key(&other), "{other}");
        }
    }

    #[test]
    fn a_key_is_visible_ascii_of_a_bounded_length() {
        let orders = app("app-orders", 10, None);
        for key in ["a", "req:2026/12/28#1~a.b", &"k".repeat(255)] {
            assert!(published_idempotency_key(&orders, key).is_ok(), "{key}");
        }
        for key in [
            "",
            "with space",
            "tab\there",
            "line\nbreak",
            "caf\u{e9}",
            &"k".repeat(256),
        ] {
            assert!(
                matches!(
                    published_idempotency_key(&orders, key),
                    Err(Error::Invalid(_))
                ),
                "{key:?}"
            );
        }
    }
}

#[cfg(test)]
mod domain_tests {
    use super::*;
    use crate::file_receipts::testing::{publish, store};
    use crate::model::StartRun;

    fn keyed(key: Option<&str>) -> StartRun {
        StartRun {
            stop_after: None,
            workflow_id: "keeper".into(),
            input: Default::default(),
            idempotency_key: key.map(str::to_owned),
            revision: None,
        }
    }

    /// Admission itself, below the endpoint: a domain takes its own shape of
    /// key and no other, and needs one.
    #[test]
    fn a_domain_admits_only_its_own_shape_of_key() {
        let (_home, mut store) = store("idempotency-domain");
        publish(&mut store);
        let domain = "published:app-keeper:10";
        let shaped = format!("p:{}", "0a".repeat(20));
        for refused in [Some("plain-id"), Some("pub-0a0a"), None] {
            assert!(
                matches!(
                    store.submit_in_domain(keyed(refused), domain, 20),
                    Err(Error::Invalid(_))
                ),
                "{refused:?}"
            );
        }
        let first = store
            .submit_in_domain(keyed(Some(&shaped)), domain, 21)
            .unwrap();
        let again = store
            .submit_in_domain(keyed(Some(&shaped)), domain, 22)
            .unwrap();
        assert!(!first.reused && again.reused && again.run_id == first.run_id);
        // The same text asked for by another domain is not that run.
        assert!(matches!(
            store.submit_in_domain(keyed(Some(&shaped)), "published:app-keeper:11", 23),
            Err(Error::Conflict(_))
        ));
        let runs: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(runs, 1);
    }
}
