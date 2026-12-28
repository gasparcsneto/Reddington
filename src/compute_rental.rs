//! Compute rented by the hour on the owner's own provider account.
//!
//! A provider is described by a manifest: three HTTP calls (create, status,
//! destroy) and where their answers carry the instance's id, state and
//! address. The API key is named, never stored. A rental starts only when a
//! person approves its price for a number of minutes, inside the ceilings the
//! owner set; it becomes an ordinary compute session (`crate::compute`) on the
//! rented machine, and ends with that session. The instance is then destroyed,
//! and the destroy is retried until the provider confirms it: an instance left
//! running costs money.

use std::collections::BTreeMap;

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::compute::{self, HostDraft};
use crate::credential_profiles::CredentialAuthSpec;
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use crate::workflow_http::{self, HttpMethod, PreparedHttp};

pub const SCHEMA_VERSION: i64 = 64;
pub const RECONCILIATION_SCHEMA_VERSION: i64 = 66;
/// The address a provider's host carries while no instance is rented.
pub const UNASSIGNED: &str = "unassigned.invalid";
const MAX_MANIFEST_BYTES: usize = 16_384;
const HTTP_TIMEOUT_MS: u64 = 30_000;

fn invalid(text: impl Into<String>) -> Error {
    Error::Invalid(text.into())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Operation {
    /// `GET`, `POST`, `PUT`, `PATCH` or `DELETE`.
    pub method: String,
    /// Appended to `base_url`. `{{id}}`, `{{name}}` and `{{minutes}}` are filled in.
    pub path: String,
    /// JSON body; the same placeholders are filled in inside its strings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub base_url: String,
    pub create: Operation,
    pub status: Operation,
    pub destroy: Operation,
    /// Where the create answer carries the instance's id, e.g. `data.id`.
    pub id_path: String,
    /// Where the status answer carries the instance's state.
    pub state_path: String,
    /// States that mean the machine accepts SSH.
    pub ready_values: Vec<String>,
    /// States that mean the instance no longer exists (a 404 always does).
    #[serde(default)]
    pub gone_values: Vec<String>,
    pub host_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_path: Option<String>,
    /// Where the status answer carries the hourly price, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hourly_usd_path: Option<String>,
    /// Seconds between status calls while an instance starts (1–60, default 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_seconds: Option<u64>,
    /// Minutes an instance may take to accept SSH before it is destroyed (1–60, default 15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_minutes: Option<u64>,
}

fn method(name: &str) -> Result<HttpMethod> {
    Ok(match name {
        "GET" => HttpMethod::Get,
        "POST" => HttpMethod::Post,
        "PUT" => HttpMethod::Put,
        "PATCH" => HttpMethod::Patch,
        "DELETE" => HttpMethod::Delete,
        _ => {
            return Err(invalid(
                "manifest method must be GET, POST, PUT, PATCH or DELETE",
            ));
        }
    })
}

fn valid_path(path: &str) -> bool {
    (1..=120).contains(&path.len())
        && path.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
        })
}

impl Manifest {
    pub fn validate(&self, allow_private_hosts: bool) -> Result<()> {
        let base = self.base_url.trim_end_matches('/');
        if !(base.starts_with("https://") || (allow_private_hosts && base.starts_with("http://")))
            || base.len() > 200
            || base.contains(['?', '#', '@', ' ', '{'])
        {
            return Err(invalid(
                "manifest base_url must be a plain https:// address without credentials or a query",
            ));
        }
        workflow_http::enforce_host_policy(base, allow_private_hosts)?;
        for (name, operation) in [
            ("create", &self.create),
            ("status", &self.status),
            ("destroy", &self.destroy),
        ] {
            method(&operation.method)?;
            let plain = operation
                .path
                .replace("{{id}}", "")
                .replace("{{name}}", "")
                .replace("{{minutes}}", "");
            if !operation.path.starts_with('/')
                || operation.path.len() > 300
                || plain.contains(['{', '}', ' ', '#', '@', '\\'])
                || plain.contains("..")
            {
                return Err(invalid(format!(
                    "manifest {name}.path must start with / and use only the placeholders {{{{id}}}}, {{{{name}}}} and {{{{minutes}}}}"
                )));
            }
            if name != "create" && !operation.path.contains("{{id}}") {
                return Err(invalid(format!(
                    "manifest {name}.path must name the instance with {{{{id}}}}"
                )));
            }
        }
        for path in [&self.id_path, &self.state_path, &self.host_path]
            .into_iter()
            .chain(self.port_path.as_ref())
            .chain(self.hourly_usd_path.as_ref())
        {
            if !valid_path(path) {
                return Err(invalid(
                    "manifest paths are dotted names such as data.instance.id",
                ));
            }
        }
        if self.ready_values.is_empty()
            || self
                .ready_values
                .iter()
                .chain(&self.gone_values)
                .any(|value| value.is_empty() || value.len() > 40)
            || self.ready_values.len() + self.gone_values.len() > 16
        {
            return Err(invalid("manifest needs 1 to 16 short state values"));
        }
        if self
            .poll_seconds
            .is_some_and(|seconds| !(1..=60).contains(&seconds))
            || self
                .start_minutes
                .is_some_and(|minutes| !(1..=60).contains(&minutes))
        {
            return Err(invalid(
                "manifest poll_seconds and start_minutes must be between 1 and 60",
            ));
        }
        let text = serde_json::to_string(self).map_err(|_| invalid("invalid manifest"))?;
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(invalid("manifest is larger than 16 KiB"));
        }
        // A key pasted into the manifest would be stored in plain text.
        if crate::model_providers::contains_secret_material(&text) {
            return Err(invalid(
                "the manifest looks like it holds a secret: name the key's variable in api_key_env instead",
            ));
        }
        Ok(())
    }

    pub fn poll_seconds(&self) -> u64 {
        self.poll_seconds.unwrap_or(5)
    }

    pub fn start_minutes(&self) -> u64 {
        self.start_minutes.unwrap_or(15)
    }
}

/// Reads `a.b.0.c` out of a JSON answer.
pub fn extract<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |value, part| match value {
        Value::Array(items) => items.get(part.parse::<usize>().ok()?),
        Value::Object(map) => map.get(part),
        _ => None,
    })
}

fn extract_text(value: &Value, path: &str) -> Option<String> {
    match extract(value, path)? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn fill(text: &str, values: &BTreeMap<&str, String>) -> String {
    values.iter().fold(text.to_owned(), |text, (name, value)| {
        text.replace(&format!("{{{{{name}}}}}"), value)
    })
}

fn fill_value(value: &Value, values: &BTreeMap<&str, String>) -> Value {
    match value {
        Value::String(text) => Value::String(fill(text, values)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| fill_value(item, values)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), fill_value(item, values)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Whether this server connects to an address a provider reported. A name is
/// resolved here, so call it off the async runtime.
pub fn address_allowed(address: &str, allow_private_hosts: bool) -> bool {
    compute::valid_host(address)
        && address != UNASSIGNED
        && (allow_private_hosts || !workflow_http::host_is_private(address))
}

/// An instance id is put into request paths: only plain characters pass.
pub fn valid_instance_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderDraft {
    pub id: String,
    pub name: String,
    /// Name of the environment variable that holds the provider's API key.
    pub api_key_env: String,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub auth_prefix: Option<String>,
    pub manifest: Manifest,
    /// The hourly price the owner saw at the provider for what the manifest creates.
    pub hourly_usd: f64,
    /// The most one session may cost.
    pub max_session_usd: f64,
    /// The most this provider may cost in a calendar month (UTC).
    pub max_month_usd: f64,
    pub username: String,
    pub identity_file_env: String,
    pub workdir: String,
    #[serde(default)]
    pub max_minutes: Option<u32>,
    #[serde(default)]
    pub idle_minutes: Option<u32>,
    #[serde(default)]
    pub allow_private_hosts: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Provider {
    pub workspace_id: String,
    pub id: String,
    pub name: String,
    pub api_key_env: String,
    /// `SET` or `MISSING ENV`: never the key.
    pub api_key_status: &'static str,
    pub auth_header: String,
    pub auth_prefix: String,
    pub manifest: Manifest,
    pub hourly_usd: f64,
    pub max_session_usd: f64,
    pub max_month_usd: f64,
    pub allow_private_hosts: bool,
    pub enabled: bool,
    /// What its rentals cost so far this calendar month (UTC), by its declared prices.
    pub month_usd: f64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Rental {
    pub id: i64,
    pub workspace_id: String,
    pub provider_id: String,
    /// The name sent to the provider, to find the instance in its console.
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// `creating`, `running`, `destroying`, `destroyed`, `failed`, `unconfirmed` or `reconciled`.
    pub status: String,
    pub hourly_usd: f64,
    pub minutes: u32,
    pub approved_by: String,
    pub created_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destroy_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destroyed_ms: Option<i64>,
    pub attempts: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Hourly price times the time from the create call to the confirmed destroy (or now).
    pub cost_usd: f64,
    /// Approved worst-case cost before the destroy is requested, not the bill.
    pub reserve_usd: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconciled_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconciled_by: Option<String>,
}

fn valid_env_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.as_bytes()[0].is_ascii_digit()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn money(value: f64, least: f64) -> bool {
    value.is_finite() && value >= least && value <= 10_000.0
}

impl ProviderDraft {
    pub fn validate(&mut self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(invalid("invalid provider id"));
        }
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() || self.name.chars().count() > 80 {
            return Err(invalid("provider name must have 1 to 80 characters"));
        }
        if !valid_env_name(&self.api_key_env) {
            return Err(invalid(
                "api_key_env must be the NAME of an environment variable (for example GPU_PROVIDER_API_KEY)",
            ));
        }
        let header = self
            .auth_header
            .get_or_insert_with(|| "Authorization".into());
        if header.is_empty()
            || header.len() > 40
            || !header
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        {
            return Err(invalid("auth_header must be a plain header name"));
        }
        let prefix = self.auth_prefix.get_or_insert_with(|| "Bearer ".into());
        if prefix.len() > 16
            || !prefix
                .bytes()
                .all(|byte| byte.is_ascii_alphabetic() || byte == b' ')
        {
            return Err(invalid(
                "auth_prefix must be a short word such as `Bearer `, or empty",
            ));
        }
        self.manifest
            .validate(self.allow_private_hosts.unwrap_or(false))?;
        if !money(self.hourly_usd, 0.0001) {
            return Err(invalid("hourly_usd must be the price per hour, above zero"));
        }
        if !money(self.max_session_usd, 0.0001) {
            return Err(invalid("max_session_usd must be above zero"));
        }
        if !money(self.max_month_usd, 0.0001) || self.max_month_usd < self.max_session_usd {
            return Err(invalid(
                "max_month_usd must be above zero and not below max_session_usd",
            ));
        }
        self.host_draft().validate()
    }

    /// The compute host that stands for this provider: its address is filled
    /// in when an instance is rented and cleared when it is destroyed.
    pub fn host_draft(&self) -> HostDraft {
        HostDraft {
            id: self.id.clone(),
            name: self.name.clone(),
            host: UNASSIGNED.into(),
            port: None,
            username: self.username.clone(),
            identity_file_env: self.identity_file_env.clone(),
            host_key: None,
            workdir: self.workdir.clone(),
            max_minutes: self.max_minutes,
            idle_minutes: self.idle_minutes,
            enabled: self.enabled,
        }
    }
}

/// What `minutes` of an instance cost at `hourly_usd`.
pub fn session_cost(hourly_usd: f64, minutes: u32) -> f64 {
    hourly_usd * f64::from(minutes) / 60.0
}

/// The most an approved session can cost before its destroy is asked for: the
/// session's minutes plus the time the instance may take to start. The
/// ceilings are compared with this, not with the session alone.
pub fn worst_cost(provider: &Provider, minutes: u32) -> f64 {
    session_cost(
        provider.hourly_usd,
        minutes.saturating_add(provider.manifest.start_minutes() as u32),
    )
}

fn elapsed_cost(hourly_usd: f64, from_ms: i64, to_ms: i64) -> f64 {
    hourly_usd * (to_ms - from_ms).max(0) as f64 / 3_600_000.0
}

/// The first millisecond of the calendar month (UTC) that holds `now_ms`.
pub fn month_start_ms(now_ms: i64) -> i64 {
    let days = now_ms.div_euclid(86_400_000);
    // Civil date from a day count (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    (days - (day - 1)) * 86_400_000
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS compute_providers(
            workspace_id TEXT NOT NULL,
            id TEXT NOT NULL,
            name TEXT NOT NULL,
            api_key_env TEXT NOT NULL,
            auth_header TEXT NOT NULL,
            auth_prefix TEXT NOT NULL,
            manifest_json TEXT NOT NULL,
            hourly_usd REAL NOT NULL CHECK(hourly_usd > 0),
            max_session_usd REAL NOT NULL CHECK(max_session_usd > 0),
            max_month_usd REAL NOT NULL CHECK(max_month_usd > 0),
            allow_private_hosts INTEGER NOT NULL CHECK(allow_private_hosts IN (0,1)),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(workspace_id,id)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS compute_rentals(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace_id TEXT NOT NULL,
            provider_id TEXT NOT NULL,
            label TEXT NOT NULL,
            instance_id TEXT,
            status TEXT NOT NULL CHECK(status IN ('creating','running','destroying','destroyed','failed')),
            hourly_usd REAL NOT NULL,
            minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440),
            approved_by TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            running_ms INTEGER,
            destroy_ms INTEGER,
            destroyed_ms INTEGER,
            attempts INTEGER NOT NULL DEFAULT 0,
            last_error TEXT
         ) STRICT;
         CREATE UNIQUE INDEX IF NOT EXISTS compute_rentals_one_live
            ON compute_rentals(workspace_id,provider_id) WHERE status IN ('creating','running','destroying');
         PRAGMA user_version=64;",
    )?;
    Ok(())
}

/// The older migration is replayed at every start, so check the column before
/// rebuilding the table. Preserve rows and the AUTOINCREMENT high-water mark.
pub(crate) fn migrate_reconciliation(tx: &Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('compute_rentals') WHERE name='reserve_usd')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch(
            "DROP INDEX IF EXISTS compute_rentals_one_live;
             ALTER TABLE compute_rentals RENAME TO compute_rentals_legacy;
             CREATE TABLE compute_rentals(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                workspace_id TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                label TEXT NOT NULL,
                instance_id TEXT,
                status TEXT NOT NULL CHECK(status IN ('creating','running','destroying','destroyed','failed','unconfirmed','reconciled')),
                hourly_usd REAL NOT NULL,
                minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440),
                approved_by TEXT NOT NULL,
                created_ms INTEGER NOT NULL,
                running_ms INTEGER,
                destroy_ms INTEGER,
                destroyed_ms INTEGER,
                attempts INTEGER NOT NULL DEFAULT 0,
                last_error TEXT,
                reserve_usd REAL NOT NULL CHECK(reserve_usd >= 0),
                reconciled_ms INTEGER,
                reconciled_by TEXT
             ) STRICT;
             INSERT INTO compute_rentals(id,workspace_id,provider_id,label,instance_id,status,hourly_usd,minutes,approved_by,created_ms,running_ms,destroy_ms,destroyed_ms,attempts,last_error,reserve_usd)
                SELECT id,workspace_id,provider_id,label,instance_id,status,hourly_usd,minutes,approved_by,created_ms,running_ms,destroy_ms,destroyed_ms,attempts,last_error,hourly_usd*minutes/60.0
                FROM compute_rentals_legacy;
             INSERT INTO sqlite_sequence(name,seq)
                SELECT 'compute_rentals',seq FROM sqlite_sequence WHERE name='compute_rentals_legacy'
                   AND NOT EXISTS(SELECT 1 FROM sqlite_sequence WHERE name='compute_rentals');
             UPDATE sqlite_sequence SET seq=MAX(seq,COALESCE((SELECT seq FROM sqlite_sequence WHERE name='compute_rentals_legacy'),0))
                WHERE name='compute_rentals';
             DROP TABLE compute_rentals_legacy;
             CREATE UNIQUE INDEX compute_rentals_one_live
                ON compute_rentals(workspace_id,provider_id) WHERE status IN ('creating','running','destroying','unconfirmed');",
        )?;
    }
    tx.pragma_update(None, "user_version", RECONCILIATION_SCHEMA_VERSION)?;
    Ok(())
}

const RENTAL_SELECT: &str = "SELECT id,workspace_id,provider_id,label,instance_id,status,hourly_usd,minutes,approved_by,created_ms,running_ms,destroy_ms,destroyed_ms,attempts,last_error,reserve_usd,reconciled_ms,reconciled_by FROM compute_rentals";

fn rental_row(row: &rusqlite::Row<'_>, now: i64) -> rusqlite::Result<Rental> {
    let (status, hourly, created): (String, f64, i64) = (row.get(5)?, row.get(6)?, row.get(9)?);
    let destroyed: Option<i64> = row.get(12)?;
    let reserve: f64 = row.get(15)?;
    let reconciled: Option<i64> = row.get(16)?;
    let cost_usd = match (status.as_str(), destroyed) {
        ("failed", _) => 0.0,
        ("unconfirmed" | "reconciled", _) => {
            reserve.max(elapsed_cost(hourly, created, reconciled.unwrap_or(now)))
        }
        (_, Some(end)) => elapsed_cost(hourly, created, end),
        _ => elapsed_cost(hourly, created, now),
    };
    Ok(Rental {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        provider_id: row.get(2)?,
        label: row.get(3)?,
        instance_id: row.get(4)?,
        status,
        hourly_usd: hourly,
        minutes: row.get(7)?,
        approved_by: row.get(8)?,
        created_ms: created,
        running_ms: row.get(10)?,
        destroy_ms: row.get(11)?,
        destroyed_ms: destroyed,
        attempts: row.get(13)?,
        last_error: row.get(14)?,
        cost_usd,
        reserve_usd: reserve,
        reconciled_ms: reconciled,
        reconciled_by: row.get(17)?,
    })
}

fn clip(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

fn month_spend(
    connection: &rusqlite::Connection,
    workspace_id: &str,
    provider_id: &str,
    now: i64,
) -> Result<f64> {
    let mut statement = connection.prepare(
        "SELECT hourly_usd,created_ms,destroyed_ms,status,reserve_usd,reconciled_ms FROM compute_rentals
         WHERE workspace_id=?1 AND provider_id=?2 AND status<>'failed' AND (created_ms>=?3 OR status='unconfirmed' OR (status='reconciled' AND reconciled_ms>=?3))",
    )?;
    let rows = statement.query_map(
        params![workspace_id, provider_id, month_start_ms(now)],
        |row| {
            Ok((
                row.get::<_, f64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, Option<i64>>(5)?,
            ))
        },
    )?;
    let mut total = 0.0;
    for row in rows {
        let (hourly, created, destroyed, status, reserve, reconciled) = row?;
        total += if matches!(status.as_str(), "unconfirmed" | "reconciled") {
            reserve.max(elapsed_cost(hourly, created, reconciled.unwrap_or(now)))
        } else {
            elapsed_cost(hourly, created, destroyed.unwrap_or(now))
        };
    }
    Ok(total)
}

fn provider_row(
    connection: &rusqlite::Connection,
    row: &rusqlite::Row<'_>,
    now: i64,
) -> Result<Provider> {
    let (workspace_id, id): (String, String) = (row.get(0)?, row.get(1)?);
    let api_key_env: String = row.get(3)?;
    let manifest: String = row.get(6)?;
    Ok(Provider {
        month_usd: month_spend(connection, &workspace_id, &id, now)?,
        workspace_id,
        id,
        name: row.get(2)?,
        api_key_status: if std::env::var(&api_key_env).is_ok_and(|value| !value.trim().is_empty()) {
            "SET"
        } else {
            "MISSING ENV"
        },
        api_key_env,
        auth_header: row.get(4)?,
        auth_prefix: row.get(5)?,
        manifest: serde_json::from_str(&manifest)
            .map_err(|_| Error::Storage("stored manifest is invalid".into()))?,
        hourly_usd: row.get(7)?,
        max_session_usd: row.get(8)?,
        max_month_usd: row.get(9)?,
        allow_private_hosts: row.get::<_, i64>(10)? != 0,
        enabled: row.get::<_, i64>(11)? != 0,
        created_ms: row.get(12)?,
        updated_ms: row.get(13)?,
    })
}

const PROVIDER_SELECT: &str = "SELECT workspace_id,id,name,api_key_env,auth_header,auth_prefix,manifest_json,hourly_usd,max_session_usd,max_month_usd,allow_private_hosts,enabled,created_ms,updated_ms FROM compute_providers";

impl SqliteStore {
    /// Saves a provider and the compute host that stands for it.
    pub fn save_compute_provider(
        &mut self,
        workspace_id: &str,
        mut draft: ProviderDraft,
        now: i64,
    ) -> Result<Provider> {
        draft.validate()?;
        let known = self.is_compute_provider(workspace_id, &draft.id)?;
        if !known && self.compute_host(workspace_id, &draft.id).is_ok() {
            return Err(Error::Conflict(
                "a compute host already uses this id".into(),
            ));
        }
        if self
            .live_compute_rental(workspace_id, &draft.id, now)?
            .is_some()
        {
            return Err(Error::Conflict(
                "this provider has a rented instance: stop it before changing the provider".into(),
            ));
        }
        self.save_compute_host(workspace_id, draft.host_draft(), now)?;
        let manifest =
            serde_json::to_string(&draft.manifest).map_err(|_| invalid("invalid manifest"))?;
        self.connection.execute(
            "INSERT INTO compute_providers(workspace_id,id,name,api_key_env,auth_header,auth_prefix,manifest_json,hourly_usd,max_session_usd,max_month_usd,allow_private_hosts,enabled,created_ms,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13)
             ON CONFLICT(workspace_id,id) DO UPDATE SET name=excluded.name,api_key_env=excluded.api_key_env,
               auth_header=excluded.auth_header,auth_prefix=excluded.auth_prefix,manifest_json=excluded.manifest_json,
               hourly_usd=excluded.hourly_usd,max_session_usd=excluded.max_session_usd,max_month_usd=excluded.max_month_usd,
               allow_private_hosts=excluded.allow_private_hosts,enabled=excluded.enabled,updated_ms=excluded.updated_ms",
            params![
                workspace_id, draft.id, draft.name, draft.api_key_env, draft.auth_header, draft.auth_prefix, manifest,
                draft.hourly_usd, draft.max_session_usd, draft.max_month_usd,
                draft.allow_private_hosts.unwrap_or(false), draft.enabled.unwrap_or(true), now
            ],
        )?;
        self.compute_provider(workspace_id, &draft.id, now)
    }

    pub fn is_compute_provider(&self, workspace_id: &str, id: &str) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM compute_providers WHERE workspace_id=?1 AND id=?2)",
            params![workspace_id, id],
            |row| row.get(0),
        )?)
    }

    pub fn compute_provider(&self, workspace_id: &str, id: &str, now: i64) -> Result<Provider> {
        let mut statement = self.connection.prepare(&format!(
            "{PROVIDER_SELECT} WHERE workspace_id=?1 AND id=?2"
        ))?;
        let mut rows = statement.query(params![workspace_id, id])?;
        match rows.next()? {
            Some(row) => provider_row(&self.connection, row, now),
            None => Err(Error::NotFound),
        }
    }

    pub fn compute_providers(&self, workspace_id: &str, now: i64) -> Result<Vec<Provider>> {
        let mut statement = self.connection.prepare(&format!(
            "{PROVIDER_SELECT} WHERE workspace_id=?1 ORDER BY id"
        ))?;
        let mut rows = statement.query([workspace_id])?;
        let mut providers = Vec::new();
        while let Some(row) = rows.next()? {
            providers.push(provider_row(&self.connection, row, now)?);
        }
        Ok(providers)
    }

    pub fn delete_compute_provider(
        &mut self,
        workspace_id: &str,
        id: &str,
        now: i64,
    ) -> Result<bool> {
        if !self.is_compute_provider(workspace_id, id)? {
            return Ok(false);
        }
        if self.live_compute_rental(workspace_id, id, now)?.is_some() {
            return Err(Error::Conflict(
                "this provider has a rented instance: stop it and wait for the provider to confirm"
                    .into(),
            ));
        }
        self.delete_compute_host(workspace_id, id)?;
        self.connection.execute(
            "DELETE FROM compute_providers WHERE workspace_id=?1 AND id=?2",
            params![workspace_id, id],
        )?;
        Ok(true)
    }

    pub fn compute_rental(&self, id: i64, now: i64) -> Result<Rental> {
        self.connection
            .query_row(&format!("{RENTAL_SELECT} WHERE id=?1"), [id], |row| {
                rental_row(row, now)
            })
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn compute_rentals(&self, workspace_id: &str, limit: u32, now: i64) -> Result<Vec<Rental>> {
        let mut statement = self.connection.prepare(&format!(
            "{RENTAL_SELECT} WHERE workspace_id=?1 ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = statement
            .query_map(params![workspace_id, limit.min(200)], |row| {
                rental_row(row, now)
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// The provider's rental that still holds, or may hold, an instance.
    pub fn live_compute_rental(
        &self,
        workspace_id: &str,
        provider_id: &str,
        now: i64,
    ) -> Result<Option<Rental>> {
        Ok(self
            .connection
            .query_row(
                &format!(
                    "{RENTAL_SELECT} WHERE workspace_id=?1 AND provider_id=?2 AND status IN ('creating','running','destroying','unconfirmed')"
                ),
                params![workspace_id, provider_id],
                |row| rental_row(row, now),
            )
            .optional()?)
    }

    /// The session open on a host right now, if any.
    pub fn active_compute_session(
        &self,
        workspace_id: &str,
        host_id: &str,
    ) -> Result<Option<compute::Session>> {
        let id: Option<i64> = self
            .connection
            .query_row(
                "SELECT id FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2 AND status='active'",
                params![workspace_id, host_id],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| self.compute_session(id)).transpose()
    }

    /// Rentals in a state the janitor may have to act on.
    pub fn open_compute_rentals(&self, now: i64) -> Result<Vec<Rental>> {
        let mut statement = self.connection.prepare(&format!(
            "{RENTAL_SELECT} WHERE status IN ('creating','running','destroying') ORDER BY id LIMIT 50"
        ))?;
        let rows = statement
            .query_map([], |row| rental_row(row, now))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// A person approves a session of `minutes` at the provider's price. It is
    /// refused when the price for that time passes a ceiling the owner set.
    pub fn approve_compute_rental(
        &mut self,
        workspace_id: &str,
        provider_id: &str,
        minutes: u32,
        approved_by: &str,
        now: i64,
    ) -> Result<Rental> {
        let provider = self.compute_provider(workspace_id, provider_id, now)?;
        let host = self.compute_host(workspace_id, provider_id)?;
        if !provider.enabled {
            return Err(invalid("this provider is disabled"));
        }
        if provider.api_key_status != "SET" {
            return Err(Error::Invalid(format!(
                "{} is not set in the server's environment",
                provider.api_key_env
            )));
        }
        if host.identity_status != "SET" {
            return Err(Error::Invalid(format!(
                "the key file named by {} is not available on the server",
                host.identity_file_env
            )));
        }
        if !(1..=host.max_minutes).contains(&minutes) {
            return Err(Error::Invalid(format!(
                "minutes must be between 1 and {}",
                host.max_minutes
            )));
        }
        let cost = worst_cost(&provider, minutes);
        if cost > provider.max_session_usd {
            return Err(Error::Invalid(format!(
                "{minutes} min plus up to {} min to start at ${:.4}/h is ${cost:.2}, above this provider's ceiling of ${:.2} per session",
                provider.manifest.start_minutes(),
                provider.hourly_usd,
                provider.max_session_usd
            )));
        }
        if provider.month_usd + cost > provider.max_month_usd {
            return Err(Error::Invalid(format!(
                "this month's rentals (${:.2}) plus this session (${cost:.2}) would pass the monthly ceiling of ${:.2}",
                provider.month_usd, provider.max_month_usd
            )));
        }
        let tx = self.write()?;
        let busy: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM compute_rentals WHERE workspace_id=?1 AND provider_id=?2
               AND status IN ('creating','running','destroying','unconfirmed'))
             OR EXISTS(SELECT 1 FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2 AND status='active')",
            params![workspace_id, provider_id],
            |row| row.get(0),
        )?;
        if busy {
            return Err(Error::Conflict(
                "this provider already has an instance or an unconfirmed creation: one at a time"
                    .into(),
            ));
        }
        tx.execute(
            "INSERT INTO compute_rentals(workspace_id,provider_id,label,status,hourly_usd,minutes,approved_by,created_ms,reserve_usd)
             VALUES(?1,?2,'','creating',?3,?4,?5,?6,?7)",
            params![workspace_id, provider_id, provider.hourly_usd, minutes, clip(approved_by, 96), now, cost],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "UPDATE compute_rentals SET label=?2 WHERE id=?1",
            params![id, format!("reddington-{provider_id}-{id}")],
        )?;
        let rental = tx.query_row(&format!("{RENTAL_SELECT} WHERE id=?1"), [id], |row| {
            rental_row(row, now)
        })?;
        tx.commit()?;
        Ok(rental)
    }

    pub fn set_compute_rental_instance(&mut self, id: i64, instance_id: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE compute_rentals SET instance_id=?2 WHERE id=?1 AND status='creating'",
            params![id, instance_id],
        )?;
        Ok(())
    }

    /// The instance accepts SSH: its address and the key it presented are put
    /// on the provider's host, and the approved session opens on it.
    pub fn start_compute_rental(
        &mut self,
        id: i64,
        host: &str,
        port: u16,
        host_key: &str,
        info: &Value,
        now: i64,
    ) -> Result<compute::Session> {
        let rental = self.compute_rental(id, now)?;
        if rental.status != "creating" {
            return Err(Error::Conflict(
                "this rental is not starting any more".into(),
            ));
        }
        let host_key = compute::normalize_host_key(host_key)?;
        let changed = self.connection.execute(
            "UPDATE compute_hosts SET host=?3,port=?4,host_key=?5,updated_ms=?6 WHERE workspace_id=?1 AND id=?2",
            params![rental.workspace_id, rental.provider_id, host, port, host_key, now],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        let session = self.grant_compute_session(
            &rental.workspace_id,
            &rental.provider_id,
            Some(rental.minutes),
            &rental.approved_by,
            now,
        )?;
        self.set_compute_session_info(session.id, info)?;
        self.connection.execute(
            "UPDATE compute_rentals SET status='running',running_ms=?2,last_error=NULL WHERE id=?1",
            params![id, now],
        )?;
        self.compute_session(session.id)
    }

    /// Marks a rental as owing a destroy. `why` is kept when it is a failure.
    pub fn release_compute_rental(
        &mut self,
        id: i64,
        why: Option<&str>,
        now: i64,
    ) -> Result<Rental> {
        let rental = self.compute_rental(id, now)?;
        match (rental.status.as_str(), rental.instance_id.is_some()) {
            ("creating" | "running", true) => {
                self.connection.execute(
                    "UPDATE compute_rentals SET status='destroying',destroy_ms=?2,last_error=COALESCE(?3,last_error) WHERE id=?1",
                    params![id, now, why.map(|text| clip(text, 300))],
                )?;
            }
            // A missing id does not prove that a remote create did not happen.
            ("creating", false) => {
                self.connection.execute(
                    "UPDATE compute_rentals SET status='unconfirmed',last_error=?2 WHERE id=?1",
                    params![
                        id,
                        clip(
                            why.unwrap_or("creation not confirmed: check the provider console"),
                            300
                        )
                    ],
                )?;
            }
            _ => {}
        }
        if rental.status == "creating" {
            // The session that waited for this instance will not open.
            self.connection.execute(
                "UPDATE compute_sessions SET status='denied',ended_ms=?3,end_reason='instance did not start'
                 WHERE workspace_id=?1 AND host_id=?2 AND status='requested'",
                params![rental.workspace_id, rental.provider_id, now],
            )?;
        }
        self.compute_rental(id, now)
    }

    /// Only a definite refusal (or a request that could not be assembled) may
    /// end without an instance id and without reserving cost.
    pub fn fail_uncreated_rental(&mut self, id: i64, why: &str, now: i64) -> Result<()> {
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE compute_rentals SET status='failed',destroyed_ms=?2,last_error=?3 WHERE id=?1 AND status='creating' AND instance_id IS NULL",
            params![id, now, clip(why, 300)],
        )?;
        if changed != 1 {
            return Err(Error::Conflict("creation is no longer pending".into()));
        }
        tx.execute(
            "UPDATE compute_sessions SET status='denied',ended_ms=?2,end_reason='instance did not start'
             WHERE status='requested' AND (workspace_id,host_id)=(SELECT workspace_id,provider_id FROM compute_rentals WHERE id=?1)",
            params![id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Owner has checked the console and attests the instance no longer exists.
    /// This is not provider-confirmed destruction, and does not erase the estimate.
    pub fn reconcile_compute_rental(
        &mut self,
        workspace_id: &str,
        id: i64,
        label: &str,
        actor: &str,
        now: i64,
    ) -> Result<Rental> {
        let rental = self.compute_rental(id, now)?;
        if rental.workspace_id != workspace_id {
            return Err(Error::NotFound);
        }
        if rental.label != label || rental.status != "unconfirmed" {
            return Err(Error::Conflict(
                "unconfirmed rental or label changed".into(),
            ));
        }
        self.connection.execute(
            "UPDATE compute_rentals SET status='reconciled',reconciled_ms=?2,reconciled_by=?3 WHERE id=?1 AND status='unconfirmed'",
            params![id, now, clip(actor, 96)],
        )?;
        self.compute_rental(id, now)
    }

    /// The provider confirmed the instance is gone: the cost stops here.
    /// `false` when it was already recorded.
    pub fn finish_compute_rental(&mut self, id: i64, now: i64) -> Result<bool> {
        let rental = self.compute_rental(id, now)?;
        let changed = self.connection.execute(
            "UPDATE compute_rentals SET status='destroyed',destroyed_ms=?2 WHERE id=?1 AND status='destroying'",
            params![id, now],
        )?;
        if changed > 0 {
            self.connection.execute(
                "UPDATE compute_hosts SET host=?3,port=22,host_key=NULL,updated_ms=?4 WHERE workspace_id=?1 AND id=?2",
                params![rental.workspace_id, rental.provider_id, UNASSIGNED, now],
            )?;
            // The machine no longer exists: nothing of its sessions runs anywhere.
            self.connection.execute(
                "UPDATE compute_sessions SET cleaned_ms=?3 WHERE workspace_id=?1 AND host_id=?2
                   AND status='ended' AND cleaned_ms IS NULL",
                params![rental.workspace_id, rental.provider_id, now],
            )?;
        }
        Ok(changed > 0)
    }

    pub fn note_compute_rental_attempt(&mut self, id: i64, error: &str) -> Result<()> {
        self.connection.execute(
            "UPDATE compute_rentals SET attempts=attempts+1,last_error=?2 WHERE id=?1",
            params![id, clip(error, 300)],
        )?;
        Ok(())
    }
}

/// What a status call found.
#[derive(Clone, Debug, PartialEq)]
pub enum Instance {
    /// Exists and is not ready yet.
    Starting(String),
    Ready {
        host: String,
        port: u16,
        hourly_usd: Option<f64>,
    },
    Gone,
}

fn request(
    provider: &Provider,
    operation: &Operation,
    values: &BTreeMap<&str, String>,
) -> Result<PreparedHttp> {
    let url = format!(
        "{}{}",
        provider.manifest.base_url.trim_end_matches('/'),
        fill(&operation.path, values)
    );
    workflow_http::enforce_host_policy(&url, provider.allow_private_hosts)?;
    let body = operation
        .body
        .as_ref()
        .map(|body| fill_value(body, values).to_string());
    let mut headers = BTreeMap::new();
    headers.insert("Accept".to_owned(), "application/json".to_owned());
    if body.is_some() {
        headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    }
    Ok(PreparedHttp {
        method: method(&operation.method)?,
        url,
        headers,
        body,
        parts: Vec::new(),
        response_file: None,
        auth_env_var: None,
        // The key is read from the environment by the HTTP helper; it never passes through here.
        credential_auth: Some(CredentialAuthSpec {
            kind: "api_key".into(),
            header_name: provider.auth_header.clone(),
            prefix: provider.auth_prefix.clone(),
            env_var_name: provider.api_key_env.clone(),
            secondary_env_var_name: None,
        }),
        timeout_ms: HTTP_TIMEOUT_MS,
        allow_private_hosts: provider.allow_private_hosts,
    })
}

async fn call(
    provider: &Provider,
    operation: &Operation,
    values: &BTreeMap<&str, String>,
) -> Result<(u16, Value)> {
    let prepared = request(provider, operation, values)?;
    let response = workflow_http::dispatch(&prepared)
        .await
        .map_err(|_| invalid("the provider's API could not be reached"))?;
    Ok((response.status, response.body_json_or_text))
}

fn values(rental: &Rental) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("id", rental.instance_id.clone().unwrap_or_default()),
        ("name", rental.label.clone()),
        ("minutes", rental.minutes.to_string()),
    ])
}

/// Asks the provider for an instance and returns its id.
/// The caller must distinguish an explicit refusal from an uncertain create.
pub enum CreateFailure {
    Refused(Error),
    Unconfirmed(Error),
}

pub async fn create(
    provider: &Provider,
    rental: &Rental,
) -> std::result::Result<String, CreateFailure> {
    let unknown = |what: String| {
        CreateFailure::Unconfirmed(Error::Invalid(format!(
            "{what}: the provider may have created an instance all the same; look for `{}` in its console",
            rental.label
        )))
    };
    let prepared = request(provider, &provider.manifest.create, &values(rental))
        .map_err(CreateFailure::Refused)?;
    let response = workflow_http::dispatch(&prepared)
        .await
        .map_err(|_| unknown("the create call got no answer".into()))?;
    let (status, body) = (response.status, response.body_json_or_text);
    if matches!(status, 400 | 401 | 402 | 403 | 404 | 405 | 422) {
        return Err(CreateFailure::Refused(Error::Invalid(format!(
            "the provider refused to create an instance (HTTP {status})"
        ))));
    }
    if !(200..300).contains(&status) {
        return Err(unknown(format!(
            "the provider failed while creating (HTTP {status})"
        )));
    }
    extract_text(&body, &provider.manifest.id_path)
        .filter(|id| valid_instance_id(id))
        .ok_or_else(|| unknown("the provider answered without a usable instance id".into()))
}

/// Reads the instance's state.
pub async fn status(provider: &Provider, rental: &Rental) -> Result<Instance> {
    let manifest = &provider.manifest;
    let (code, body) = call(provider, &manifest.status, &values(rental)).await?;
    if code == 404 {
        return Ok(Instance::Gone);
    }
    if !(200..300).contains(&code) {
        return Err(Error::Invalid(format!(
            "the provider's status call failed (HTTP {code})"
        )));
    }
    let state = extract_text(&body, &manifest.state_path).unwrap_or_default();
    if manifest.gone_values.contains(&state) {
        return Ok(Instance::Gone);
    }
    if !manifest.ready_values.contains(&state) {
        return Ok(Instance::Starting(clip(&state, 40)));
    }
    let Some(host) = extract_text(&body, &manifest.host_path).filter(|host| !host.is_empty())
    else {
        return Ok(Instance::Starting(clip(&state, 40)));
    };
    let port = match &manifest.port_path {
        Some(path) => extract_text(&body, path)
            .and_then(|port| port.parse::<u16>().ok())
            .filter(|port| *port > 0)
            .ok_or_else(|| invalid("the provider reported no usable SSH port"))?,
        None => 22,
    };
    let hourly_usd = manifest
        .hourly_usd_path
        .as_ref()
        .and_then(|path| extract(&body, path))
        .and_then(|value| value.as_f64().or_else(|| value.as_str()?.parse().ok()));
    Ok(Instance::Ready {
        host,
        port,
        hourly_usd,
    })
}

/// Asks the provider to destroy the instance. `true` once it is confirmed gone.
pub async fn destroy(provider: &Provider, rental: &Rental) -> Result<bool> {
    let (code, _) = call(provider, &provider.manifest.destroy, &values(rental)).await?;
    if code == 404 {
        return Ok(true);
    }
    if !(200..300).contains(&code) {
        return Err(Error::Invalid(format!(
            "the provider refused the destroy call (HTTP {code})"
        )));
    }
    // Accepted is not gone: only the status call says so.
    Ok(matches!(status(provider, rental).await?, Instance::Gone))
}

/// The form a person approves: what is rented, for how long, and what it can cost.
pub fn approval_card(provider: &Provider, minutes: u32) -> Value {
    let cost = worst_cost(provider, minutes);
    json!({
        "provider_id": provider.id,
        "name": provider.name,
        "minutes": minutes,
        "start_minutes": provider.manifest.start_minutes(),
        "hourly_usd": provider.hourly_usd,
        "session_usd": session_cost(provider.hourly_usd, minutes),
        // What the approval commits to at most, before the destroy is asked for.
        "max_usd": cost,
        "max_session_usd": provider.max_session_usd,
        "month_usd": provider.month_usd,
        "max_month_usd": provider.max_month_usd,
        "within_ceilings": cost <= provider.max_session_usd
            && provider.month_usd + cost <= provider.max_month_usd,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn manifest() -> Manifest {
        serde_json::from_value(json!({
            "base_url": "https://api.gpu.example",
            "create": {"method": "POST", "path": "/v1/instances", "body": {"name": "{{name}}", "type": "gpu-small", "hours": 1}},
            "status": {"method": "GET", "path": "/v1/instances/{{id}}"},
            "destroy": {"method": "DELETE", "path": "/v1/instances/{{id}}"},
            "id_path": "data.id",
            "state_path": "data.status",
            "ready_values": ["running"],
            "gone_values": ["terminated"],
            "host_path": "data.ssh.0.host",
            "port_path": "data.ssh.0.port",
            "hourly_usd_path": "data.price"
        }))
        .unwrap()
    }

    #[test]
    fn a_manifest_is_three_plain_calls_and_holds_no_key() {
        manifest().validate(false).unwrap();
        type Change = fn(&mut Manifest);
        let bad: [(&str, Change); 9] = [
            ("plain http", |m| {
                m.base_url = "http://api.gpu.example".into()
            }),
            ("credentials in the address", |m| {
                m.base_url = "https://user:pw@api.gpu.example".into()
            }),
            ("a private address", |m| {
                m.base_url = "https://127.0.0.1".into()
            }),
            ("an unknown method", |m| m.create.method = "TRACE".into()),
            ("a path that climbs", |m| {
                m.status.path = "/v1/../admin/{{id}}".into()
            }),
            ("an unknown placeholder", |m| {
                m.destroy.path = "/v1/{{id}}/{{secret}}".into()
            }),
            ("a destroy that names no instance", |m| {
                m.destroy.path = "/v1/instances".into()
            }),
            ("no ready state", |m| m.ready_values.clear()),
            ("a key in the body", |m| {
                m.create.body = Some(json!({"api_key=": "pasted-value"}))
            }),
        ];
        for (name, change) in bad {
            let mut changed = manifest();
            change(&mut changed);
            assert!(changed.validate(false).is_err(), "{name}");
        }
        let mut local = manifest();
        local.base_url = "http://127.0.0.1:9".into();
        assert!(local.validate(false).is_err());
        local.validate(true).unwrap();
        let unknown = json!({"base_url": "https://x.example", "api_key": "k"});
        assert!(serde_json::from_value::<Manifest>(unknown).is_err());
    }

    #[test]
    fn answers_are_read_by_path_and_ids_are_plain() {
        let body = json!({"data": {"id": 42, "ssh": [{"host": "203.0.113.9", "port": "2201"}], "price": 0.35}});
        assert_eq!(extract_text(&body, "data.id").as_deref(), Some("42"));
        assert_eq!(
            extract_text(&body, "data.ssh.0.host").as_deref(),
            Some("203.0.113.9")
        );
        assert_eq!(
            extract(&body, "data.price").and_then(Value::as_f64),
            Some(0.35)
        );
        assert!(
            extract(&body, "data.ssh.1.host").is_none() && extract(&body, "data.id.x").is_none()
        );
        assert!(valid_instance_id("i-0abc_12:3.4") && valid_instance_id("42"));
        for id in ["", "a/b", "../x", "a b", "a?x=1", "a#b"] {
            assert!(!valid_instance_id(id), "{id:?}");
        }
        let values = BTreeMap::from([
            ("id", "i-7".to_owned()),
            ("name", "reddington-gpu-3".to_owned()),
            ("minutes", "30".to_owned()),
        ]);
        assert_eq!(
            fill("/v1/instances/{{id}}?m={{minutes}}", &values),
            "/v1/instances/i-7?m=30"
        );
        assert_eq!(
            fill_value(
                &json!({"name": "{{name}}", "n": 1, "tags": ["{{id}}"]}),
                &values
            ),
            json!({"name": "reddington-gpu-3", "n": 1, "tags": ["i-7"]})
        );
    }

    #[test]
    fn a_reported_address_is_checked_before_ssh_goes_there() {
        assert!(
            address_allowed("203.0.113.9", false) && address_allowed("gpu-7.example.com", false)
        );
        for address in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.9",
            "169.254.169.254",
            "localhost",
            "::1",
        ] {
            assert!(!address_allowed(address, false), "{address}");
        }
        assert!(address_allowed("127.0.0.1", true));
        for address in ["-oProxyCommand=id", "a b", "x;id", "", UNASSIGNED] {
            assert!(!address_allowed(address, true), "{address:?}");
        }
    }

    #[test]
    fn reconciliation_migrates_old_rows_and_keeps_the_live_fence() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        tx.execute_batch(
            "INSERT INTO compute_rentals(id,workspace_id,provider_id,label,status,hourly_usd,minutes,approved_by,created_ms)
             VALUES(3,'default','gpu','old','failed',0.6,5,'owner',0),
                   (10,'default','gpu','pending','creating',0.6,5,'owner',0);",
        )
        .unwrap();
        migrate_reconciliation(&tx).unwrap();
        tx.commit().unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate_reconciliation(&tx).unwrap();
        tx.execute(
            "UPDATE compute_rentals SET status='unconfirmed' WHERE id=10",
            [],
        )
        .unwrap();
        let row = tx
            .query_row(&format!("{RENTAL_SELECT} WHERE id=10"), [], |row| {
                rental_row(row, 1)
            })
            .unwrap();
        assert_eq!(row.status, "unconfirmed");
        assert!((row.reserve_usd - 0.05).abs() < 1e-9);
        assert_eq!(row.cost_usd, row.reserve_usd);
        assert!(tx.execute(
            "INSERT INTO compute_rentals(workspace_id,provider_id,label,status,hourly_usd,minutes,approved_by,created_ms,reserve_usd)
             VALUES('default','gpu','duplicate','creating',0.6,5,'owner',1,0.07)",
            [],
        ).is_err());
        let old: String = tx
            .query_row("SELECT status FROM compute_rentals WHERE id=3", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(old, "failed");
        let version: i64 = tx
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, RECONCILIATION_SCHEMA_VERSION);
        tx.commit().unwrap();
    }

    #[test]
    fn prices_and_months_add_up() {
        assert!((session_cost(0.60, 90) - 0.90).abs() < 1e-9);
        assert!((elapsed_cost(1.20, 0, 1_800_000) - 0.60).abs() < 1e-9);
        assert_eq!(elapsed_cost(1.20, 10, 5), 0.0);
        // 2026-12-26T18:00:00Z is in the month that began 2026-12-01T00:00:00Z.
        assert_eq!(month_start_ms(1_798_308_000_000), 1_796_083_200_000);
        // 2024-02-29 (a leap day) and 1970-01-01.
        assert_eq!(month_start_ms(1_709_164_800_000), 1_706_745_600_000);
        assert_eq!(month_start_ms(5), 0);
    }
}
