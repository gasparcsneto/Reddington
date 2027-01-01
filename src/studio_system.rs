//! Read-only Studio system health, readiness, and in-process self-check.
use crate::model::{Error, Result};
use crate::model_providers::{Classification, Locality, contains_secret_material};
use crate::sqlite::SqliteStore;
use crate::workflow_resilience;
use rusqlite::OptionalExtension;
use serde::Serialize;
use serde_json::Value;
use std::path::Path;
use std::time::Instant;

pub const STUDIO_PHASE: u32 = 35;
pub const WORKFLOW_SCHEMA: u32 = crate::model::MAX_SCHEMA;

pub const STUDIO_NODE_KINDS: &[&str] = &[
    "agent",
    "batch",
    "cache",
    "checkpoint",
    "code",
    "compare",
    "condition",
    "crew",
    "data_table",
    "guardrail",
    "http",
    "human_input",
    "join",
    "knowledge",
    "llm",
    "loop",
    "mcp_pure",
    "media",
    "memory",
    "notify",
    "router",
    "set",
    "subworkflow",
    "switch",
    "transform",
    "trigger",
    "wait",
    "web_extract",
];

const TRACKED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "OLLAMA_API_KEY",
    "OLLAMA_BASE_URL",
    "OPENAI_API_KEY",
    "OPENROUTER_API_KEY",
    "REDDINGTON_ADDR",
    "REDDINGTON_DATA_DIR",
    "REDDINGTON_DB",
    "REDDINGTON_LLAMA_PORT",
    "XAI_API_KEY",
];

#[derive(Clone, Debug, Serialize)]
pub struct NodeKindCatalog {
    pub kinds: Vec<String>,
    pub count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderCounts {
    pub total: i64,
    /// Enabled, with an address a call can be sent to.
    pub callable: i64,
    pub standard: i64,
    pub abliterated: i64,
    pub local: i64,
    pub cloud: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DatabaseHealth {
    pub ok: bool,
    pub size_bytes: u64,
    pub tables_count: i64,
    pub workspaces_count: i64,
    pub workflows_count: i64,
    pub runs_count: i64,
    pub triggers_count: i64,
    pub files_count: i64,
    pub cache_entries_count: i64,
    pub data_tables_count: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RuntimeHealth {
    pub python_version: String,
    pub rust_binary_present: bool,
    pub scheduler_active: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct EnvStatus {
    pub name: String,
    pub configured: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SystemHealth {
    pub status: String,
    /// Why the status is not `ok`, one sentence each. Empty when it is.
    pub issues: Vec<String>,
    pub schema_version: u32,
    pub studio_phase: u32,
    pub node_kinds: Vec<String>,
    pub node_kind_count: usize,
    pub templates_count: usize,
    pub providers: ProviderCounts,
    pub database: DatabaseHealth,
    pub runtime: RuntimeHealth,
    pub process_usage: crate::process_usage::ProcessUsage,
    /// Execution queue and worker concurrency numbers.
    pub queue: serde_json::Value,
    /// Operational protection: the limits in force, what the guards refused
    /// or dropped since this process started, and the state of the token relay.
    pub protection: serde_json::Value,
    pub env: Vec<EnvStatus>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SelfCheckItem {
    pub name: String,
    /// Whether the check did not fail. A warning is still `ok`.
    pub ok: bool,
    pub level: Level,
    pub detail: String,
    /// What to do about it, where the check has something to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    pub duration_ms: u64,
}

/// How a check came out. `Failed` is something that does not work;
/// `Warning` is something that works but that the operator will want to
/// know; `Skipped` is a check that could not be made in this environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Ok,
    Warning,
    Failed,
    Skipped,
}

impl SelfCheckItem {
    pub fn new(name: &str, level: Level, detail: impl Into<String>, fix: Option<&str>) -> Self {
        Self {
            name: name.into(),
            ok: level != Level::Failed,
            level,
            detail: detail.into(),
            fix: fix.map(str::to_owned),
            duration_ms: 0,
        }
    }
}

/// What a check that did not fail found: `fix` set makes it a warning.
struct Seen {
    detail: String,
    fix: Option<&'static str>,
}

impl Seen {
    fn fine(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            fix: None,
        }
    }

    fn warned(detail: impl Into<String>, fix: &'static str) -> Self {
        Self {
            detail: detail.into(),
            fix: Some(fix),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SelfCheckReport {
    pub ok: bool,
    pub checks: Vec<SelfCheckItem>,
}

pub fn node_kinds() -> Vec<String> {
    STUDIO_NODE_KINDS
        .iter()
        .map(|kind| (*kind).to_owned())
        .collect()
}

pub fn health(store: &SqliteStore, scheduler_active: bool) -> Result<SystemHealth> {
    let database = database_health(store)?;
    let providers = provider_counts(store)?;
    let runtime = RuntimeHealth {
        python_version: python_version(),
        rust_binary_present: rust_binary_present(),
        scheduler_active,
    };
    let templates_count = workflow_resilience::templates().len();
    let kinds = node_kinds();
    let queue = store.queue_health(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0),
    )?;
    let mut issues = Vec::new();
    if !database.ok {
        issues.push("the database did not answer".to_owned());
    }
    if runtime.python_version == "unavailable" {
        issues
            .push("python3 is not on the server: model, HTTP and MCP calls cannot run".to_owned());
    }
    if !runtime.rust_binary_present {
        issues.push("the server's own binary is not where it was started from".to_owned());
    }
    let missing = missing_helpers();
    if !missing.is_empty() {
        issues.push(format!(
            "helper scripts are missing: {}",
            missing.join(", ")
        ));
    }
    if templates_count == 0 {
        issues.push("no starter template is valid".to_owned());
    }
    // Work is waiting and nothing can take it. The status used to stay `ok`
    // with every worker dead.
    let waiting = queue["ready_steps"].as_i64().unwrap_or(0);
    if queue["workers_alive"].as_i64() == Some(0) && waiting > 0 {
        issues.push(format!(
            "no worker is alive and {waiting} step(s) are waiting to run"
        ));
    }
    let unresolved = crate::ops_guard::run_time_watch_unresolved();
    if unresolved != 0 {
        issues.push(format!(
            "the latest run-time watchdog pass had {unresolved} failed check(s)"
        ));
    }
    let report = SystemHealth {
        status: if issues.is_empty() { "ok" } else { "degraded" }.into(),
        issues,
        schema_version: WORKFLOW_SCHEMA,
        studio_phase: STUDIO_PHASE,
        node_kind_count: kinds.len(),
        node_kinds: kinds,
        templates_count,
        providers,
        database,
        runtime,
        process_usage: crate::process_usage::snapshot(),
        queue,
        protection: {
            let mut protection = crate::ops_guard::snapshot();
            protection["relay"] = store.run_token_relay_health()?;
            protection["sandbox"] = crate::sandbox::snapshot();
            protection["sandbox"]["sessions"] = serde_json::json!(store.sandboxes(None)?.len());
            // Files stored for a run that has not taken them yet, and
            // calls with files whose bodies are in memory now.
            protection["held_files"] = serde_json::json!({
                "waiting_for_a_run": store.held_file_count()?,
                "webhook_calls_in_memory": crate::webhook_files::Room::held(),
            });
            // Emails written to a mail server with no verdict known: being
            // sent now, and those that ended that way and were not sent again.
            let (in_flight, unconfirmed) = store.unconfirmed_email_deliveries()?;
            protection["email_deliveries"] = serde_json::json!({
                "in_flight": in_flight,
                "unconfirmed": unconfirmed,
            });
            protection
        },
        env: env_status(),
    };
    reject_leaked_secrets(&report)?;
    Ok(report)
}

/// Export schema keeps configuration, labels and raw operational records out.
#[derive(Serialize)]
pub struct Diagnostics {
    version: u32,
    sampled_at_ms: i64,
    workflow_schema: u32,
    process_usage: crate::process_usage::ProcessUsage,
    database: DiagnosticDatabase,
    queue: DiagnosticQueue,
    scheduler_active: bool,
    watchdog_failed_checks: u64,
}

#[derive(Serialize)]
struct DiagnosticDatabase {
    ok: bool,
    size_bytes: u64,
    workspaces_count: i64,
    workflows_count: i64,
    runs_count: i64,
}

#[derive(Serialize)]
struct DiagnosticQueue {
    workers_configured: u64,
    workers_alive: u64,
    workers_busy: u64,
    ready_steps: u64,
    leased_steps: u64,
    sleeping_steps: u64,
    open_runs: u64,
    lease_recoveries: u64,
}

pub fn diagnostics(store: &SqliteStore, now: i64, scheduler_active: bool) -> Result<Diagnostics> {
    let queue = store.queue_health(now)?;
    let database = database_health(store)?;
    let count = |key: &str| queue[key].as_u64().unwrap_or(0);
    Ok(Diagnostics {
        version: 1,
        sampled_at_ms: now,
        workflow_schema: WORKFLOW_SCHEMA,
        process_usage: crate::process_usage::snapshot(),
        database: DiagnosticDatabase {
            ok: database.ok,
            size_bytes: database.size_bytes,
            workspaces_count: database.workspaces_count,
            workflows_count: database.workflows_count,
            runs_count: database.runs_count,
        },
        queue: DiagnosticQueue {
            workers_configured: count("workers_configured"),
            workers_alive: count("workers_alive"),
            workers_busy: count("workers_busy"),
            ready_steps: count("ready_steps"),
            leased_steps: count("leased_steps"),
            sleeping_steps: count("sleeping_steps"),
            open_runs: count("open_runs"),
            lease_recoveries: count("lease_recoveries"),
        },
        scheduler_active,
        watchdog_failed_checks: crate::ops_guard::run_time_watch_unresolved(),
    })
}

pub fn self_check(store: &mut SqliteStore) -> Result<SelfCheckReport> {
    let database_read_check = timed("database_read", || database_read(store));
    let database_write_check = timed("database_write", || database_write(store));
    let templates_check = timed("starter_templates", validate_templates);
    let registry_check = timed("node_registry", validate_node_registry);
    let helpers_check = timed("helper_scripts", validate_helpers);
    let integrity_check = timed("database_integrity", || database_integrity(store));
    let checks = vec![
        database_read_check,
        database_write_check,
        integrity_check,
        database_capacity(store),
        templates_check,
        registry_check,
        helpers_check,
        judged("model_providers", || model_providers(store)),
        judged("credential_profiles", || credential_profiles(store)),
        judged("dead_letters", || dead_letters(store)),
    ];
    let ok = checks.iter().all(|check| check.ok);
    let report = SelfCheckReport { ok, checks };
    reject_leaked_secrets(&report)?;
    Ok(report)
}

fn timed(name: &str, check: impl FnOnce() -> Result<String>) -> SelfCheckItem {
    judged(name, || check().map(Seen::fine))
}

/// A check that may also end in a warning.
fn judged(name: &str, check: impl FnOnce() -> Result<Seen>) -> SelfCheckItem {
    let started = Instant::now();
    let mut item = match check() {
        Ok(Seen { detail, fix: None }) => SelfCheckItem::new(name, Level::Ok, detail, None),
        Ok(Seen { detail, fix }) => SelfCheckItem::new(name, Level::Warning, detail, fix),
        Err(error) => SelfCheckItem::new(name, Level::Failed, error.to_string(), fix_for(name)),
    };
    item.duration_ms = started.elapsed().as_millis() as u64;
    item
}

/// What to do when a check fails, by its name.
fn fix_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "database_read" | "database_integrity" => {
            "restore the database from a backup (reddington verify-backup PATH tells whether one is whole)"
        }
        "database_write" => {
            "if the message names something that stands in the check's way, rename it or take it away; otherwise check that the database file and its folder can be written by this user and that the disk is not full"
        }
        "helper_scripts" => {
            "start Reddington from the folder that holds integrations/, and install python3"
        }
        "starter_templates" | "node_registry" => {
            "this binary is not whole: build it again from an unchanged checkout"
        }
        _ => return None,
    })
}

/// SQLite's own look at the file: pages, indexes and rows that do not fit.
fn database_integrity(store: &SqliteStore) -> Result<String> {
    // The database as it is at one moment. Outside a transaction, a table that
    // another process makes or drops while the check runs has the search
    // tables fail to open, and a whole file is called damaged.
    let moment = store.connection.unchecked_transaction()?;
    moment.query_row("SELECT COUNT(*) FROM sqlite_master", [], |_| Ok(()))?;
    let found: String = moment.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if found != "ok" {
        return Err(Error::Storage(format!(
            "the database file is damaged: {found}"
        )));
    }
    Ok("sqlite found the database file whole".into())
}

/// The most names one finding lists.
const NAMED: usize = 8;

fn listed(names: &[String]) -> String {
    let shown = names.iter().take(NAMED).cloned().collect::<Vec<_>>();
    match names.len() - shown.len() {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

fn unset(name: &str) -> bool {
    std::env::var_os(name).is_none_or(|value| value.is_empty())
}

/// Whether anything can answer a model step, and whether the keys the
/// enabled providers name are there. Only the names of variables are read
/// and shown, never what they hold.
fn model_providers(store: &SqliteStore) -> Result<Seen> {
    let providers = store.list_model_providers()?;
    let enabled: Vec<_> = providers.iter().filter(|item| item.enabled).collect();
    if enabled.is_empty() {
        return Ok(Seen::warned(
            format!(
                "no model provider is enabled ({} registered): llm, agent and chat steps have nothing to call",
                providers.len()
            ),
            "enable or add a provider in Explorer > Models",
        ));
    }
    let keyless: Vec<String> = enabled
        .iter()
        .filter_map(|item| {
            let variable = item.api_key_env.as_deref()?;
            unset(variable).then(|| format!("{} ({variable})", item.id))
        })
        .collect();
    if !keyless.is_empty() {
        return Ok(Seen::warned(
            format!(
                "{} of {} enabled providers name a key variable that is not set here: {}",
                keyless.len(),
                enabled.len(),
                listed(&keyless)
            ),
            "set the variable in the environment the server starts with, and start it again",
        ));
    }
    Ok(Seen::fine(format!(
        "{} of {} providers enabled, every key variable they name is set",
        enabled.len(),
        providers.len()
    )))
}

/// Credential profiles whose variable is not set: the steps that use them
/// send no credential.
fn credential_profiles(store: &SqliteStore) -> Result<Seen> {
    let mut statement = store.connection.prepare(
        "SELECT id, env_var_name, secondary_env_var_name FROM credential_profiles ORDER BY id",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let total = rows.len();
    let missing: Vec<String> = rows
        .into_iter()
        .flat_map(|(id, first, second)| {
            [Some(first), second]
                .into_iter()
                .flatten()
                .filter(|variable| !variable.is_empty() && unset(variable))
                .map(move |variable| format!("{id} ({variable})"))
                .collect::<Vec<_>>()
        })
        .collect();
    if !missing.is_empty() {
        return Ok(Seen::warned(
            format!(
                "{} variables named by credential profiles are not set here: {}",
                missing.len(),
                listed(&missing)
            ),
            "set the variable in the environment the server starts with, and start it again",
        ));
    }
    Ok(Seen::fine(format!(
        "{total} credential profiles, every variable they name is set"
    )))
}

/// Runs that failed for good and that nobody has looked at yet.
fn dead_letters(store: &SqliteStore) -> Result<Seen> {
    let open = count(
        store,
        "SELECT COUNT(*) FROM dlq_entries WHERE status='open'",
    )?;
    if open > 0 {
        return Ok(Seen::warned(
            format!("{open} failed runs wait in the dead-letter queue"),
            "open Explorer > DLQ: replay them or dismiss them",
        ));
    }
    Ok(Seen::fine("no failed run waits in the dead-letter queue"))
}

fn database_read(store: &SqliteStore) -> Result<String> {
    let count: i64 = store
        .connection
        .query_row("SELECT COUNT(*) FROM workflows", [], |row| row.get(0))?;
    Ok(format!("read {count} workflows"))
}

const MIB: u128 = 1024 * 1024;
const DATABASE_SPACE_WARNING: u128 = 64 * MIB;

fn database_capacity(store: &SqliteStore) -> SelfCheckItem {
    let started = Instant::now();
    let available = store
        .connection
        .path()
        .filter(|path| !path.is_empty())
        .ok_or("SQLite does not report a usable database filename")
        .and_then(available_disk_bytes);
    let mut item = capacity_check(available);
    item.duration_ms = started.elapsed().as_millis() as u64;
    item
}

fn capacity_check(available: std::result::Result<u128, &'static str>) -> SelfCheckItem {
    const NAME: &str = "database_capacity";
    let bytes = match available {
        Ok(bytes) => bytes,
        Err(reason) => return SelfCheckItem::new(NAME, Level::Skipped, reason, None),
    };
    let detail = format!("{} MiB available on the SQLite filesystem", bytes / MIB);
    if bytes < DATABASE_SPACE_WARNING {
        return SelfCheckItem::new(
            NAME,
            Level::Warning,
            format!("{detail} (less than 64 MiB)"),
            Some("free space on the SQLite filesystem before running more workflows"),
        );
    }
    SelfCheckItem::new(NAME, Level::Ok, detail, None)
}

#[cfg(unix)]
fn available_disk_bytes(path: &str) -> std::result::Result<u128, &'static str> {
    let path = std::ffi::CString::new(path).map_err(|_| "SQLite reported an invalid filename")?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a live NUL-terminated string and `info` is aligned,
    // writable storage. A successful statvfs call initializes the structure.
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return Err("filesystem capacity could not be read for the SQLite database");
        }
        info.assume_init()
    };
    if info.f_frsize == 0 {
        return Err("the SQLite filesystem did not report a fragment size");
    }
    Ok(u128::from(info.f_bavail) * u128::from(info.f_frsize))
}

#[cfg(not(unix))]
fn available_disk_bytes(_: &str) -> std::result::Result<u128, &'static str> {
    Err("filesystem capacity is unavailable on this platform")
}

/// The scratch table of the write check. The name is the check's own: it is
/// made and taken away inside one transaction, and anything that already
/// stands under it is left as it is.
pub const SCRATCH_TABLE: &str = "reddington_self_check";

fn database_write(store: &mut SqliteStore) -> Result<String> {
    write_round_trip(store, || Ok(()))
}

/// Writes to the database file itself and reads it back: a temporary table
/// lives elsewhere and would pass on a full disk or a read-only volume.
///
/// One transaction, taken for writing at once and committed. A second check
/// at the same moment (the doctor command beside the Studio) waits for this
/// one instead of meeting its table. A step that fails, or a process that
/// stops half-way, leaves nothing: what is not committed is not there. And
/// the commit is what proves the write, though it leaves no table and no
/// row behind. `midway` runs between the write and the read.
fn write_round_trip(
    store: &mut SqliteStore,
    midway: impl FnOnce() -> Result<()>,
) -> Result<String> {
    let tx = store.write()?;
    // A table, view, index or trigger of that name, in any letter case, is
    // not the check's: it is not written to, emptied or dropped.
    let taken: i64 = tx.query_row(
        "SELECT COUNT(*) FROM main.sqlite_master WHERE name=?1 COLLATE NOCASE",
        [SCRATCH_TABLE],
        |row| row.get(0),
    )?;
    if taken != 0 {
        return Err(Error::Conflict(format!(
            "the database already holds something named {SCRATCH_TABLE}, which the write check uses for its scratch table; it was left as it is and no write was tried"
        )));
    }
    tx.execute_batch(
        "CREATE TABLE main.reddington_self_check (note TEXT NOT NULL);
         INSERT INTO main.reddington_self_check(note) VALUES ('ok');",
    )?;
    midway()?;
    let note: String = tx.query_row(
        "SELECT note FROM main.reddington_self_check LIMIT 1",
        [],
        |row| row.get(0),
    )?;
    tx.execute_batch("DROP TABLE main.reddington_self_check;")?;
    tx.commit()?;
    if note != "ok" {
        return Err(Error::Storage("self-check write round-trip failed".into()));
    }
    Ok("sqlite write round-trip succeeded".into())
}

fn validate_templates() -> Result<String> {
    let templates = workflow_resilience::templates();
    if templates.is_empty() {
        return Err(Error::Invalid("no starter templates registered".into()));
    }
    for template in &templates {
        if template.schema_version > WORKFLOW_SCHEMA
            || template.workflow.schema_version > WORKFLOW_SCHEMA
        {
            return Err(Error::Invalid(format!(
                "template {} exceeds schema {WORKFLOW_SCHEMA}",
                template.id
            )));
        }
        template.workflow.validate_manual()?;
        for supporting in &template.supporting {
            supporting.validate_manual()?;
        }
    }
    Ok(format!(
        "validated {} starter templates against schema {WORKFLOW_SCHEMA}",
        templates.len()
    ))
}

fn validate_node_registry() -> Result<String> {
    let kinds = node_kinds();
    // Every kind the Studio offers must be one the engine can read: a name
    // only the palette knows would save and then fail to run.
    let unknown: Vec<&str> = kinds
        .iter()
        .map(String::as_str)
        .filter(|kind| {
            serde_json::from_value::<crate::model::NodeKind>(serde_json::json!(kind)).is_err()
        })
        .collect();
    if !unknown.is_empty() {
        return Err(Error::Invalid(format!(
            "node kinds the engine does not read: {}",
            unknown.join(", ")
        )));
    }
    let mut sorted = kinds.clone();
    sorted.sort();
    sorted.dedup();
    if sorted != kinds {
        return Err(Error::Invalid(
            "node kinds must be sorted and listed once".into(),
        ));
    }
    Ok(format!(
        "{} studio node kinds, each read by the engine",
        kinds.len()
    ))
}

/// The helper scripts every model, HTTP, web, MCP and OAuth call runs.
const HELPERS: [&str; 7] = [
    "openai_chat.py",
    "http_request.py",
    "web_extract.py",
    "mcp_call.py",
    "model_discover.py",
    "oauth_token.py",
    "net_guard.py",
];

/// Helper scripts that are not where this binary looks for them. The place
/// is fixed when the binary is built, so a binary moved without the
/// `integrations` folder starts and then fails every outbound call.
fn missing_helpers() -> Vec<&'static str> {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations");
    HELPERS
        .into_iter()
        .filter(|name| !root.join(name).is_file())
        .collect()
}

fn validate_helpers() -> Result<String> {
    let missing = missing_helpers();
    if !missing.is_empty() {
        return Err(Error::Invalid(format!(
            "helper scripts missing from the integrations folder: {}",
            missing.join(", ")
        )));
    }
    if python_version() == "unavailable" {
        return Err(Error::Invalid(
            "python3 is not available to run the helper scripts".into(),
        ));
    }
    Ok(format!(
        "{} helper scripts present, python3 available",
        HELPERS.len()
    ))
}

fn database_health(store: &SqliteStore) -> Result<DatabaseHealth> {
    let ping: i64 = store
        .connection
        .query_row("SELECT 1", [], |row| row.get(0))
        .unwrap_or(0);
    Ok(DatabaseHealth {
        ok: ping == 1,
        size_bytes: database_size(store),
        tables_count: count(
            store,
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )?,
        workspaces_count: count(store, "SELECT COUNT(*) FROM studio_workspaces")?,
        workflows_count: count(store, "SELECT COUNT(*) FROM workflows")?,
        runs_count: count(store, "SELECT COUNT(*) FROM runs")?,
        triggers_count: count(store, "SELECT COUNT(*) FROM trigger_registrations")?,
        files_count: count(store, "SELECT COUNT(*) FROM workspace_files")?,
        cache_entries_count: count(store, "SELECT COUNT(*) FROM workspace_cache")?,
        data_tables_count: count(store, "SELECT COUNT(*) FROM workspace_tables")?,
    })
}

fn provider_counts(store: &SqliteStore) -> Result<ProviderCounts> {
    let providers = store.list_model_providers()?;
    Ok(ProviderCounts {
        total: providers.len() as i64,
        callable: providers
            .iter()
            .filter(|item| item.enabled && crate::agent_profiles::can_dispatch(item))
            .count() as i64,
        standard: providers
            .iter()
            .filter(|item| item.classification == Classification::Standard)
            .count() as i64,
        abliterated: providers
            .iter()
            .filter(|item| item.classification == Classification::Abliterated)
            .count() as i64,
        local: providers
            .iter()
            .filter(|item| item.locality == Locality::Local)
            .count() as i64,
        cloud: providers
            .iter()
            .filter(|item| item.locality == Locality::Cloud)
            .count() as i64,
    })
}

fn count(store: &SqliteStore, sql: &str) -> Result<i64> {
    Ok(store
        .connection
        .query_row(sql, [], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

/// Bytes the database holds on disk: its file and its write-ahead log.
/// Until a checkpoint, what was written last is only in the log, so the
/// file alone can read as one page for a database that holds much more.
pub(crate) fn database_size(store: &SqliteStore) -> u64 {
    let Some(path) = store.connection.path() else {
        return 0;
    };
    let size = |path: &Path| std::fs::metadata(path).map_or(0, |meta| meta.len());
    size(Path::new(path)) + size(Path::new(&format!("{path}-wal")))
}

fn python_version() -> String {
    for binary in ["/usr/bin/python3", "python3"] {
        if let Ok(output) = std::process::Command::new(binary).arg("--version").output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            let err = String::from_utf8_lossy(&output.stderr);
            let version = if text.trim().is_empty() {
                err.trim()
            } else {
                text.trim()
            };
            if !version.is_empty() {
                return version.to_owned();
            }
        }
    }
    "unavailable".into()
}

fn rust_binary_present() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|path| path.is_file())
}

fn env_status() -> Vec<EnvStatus> {
    TRACKED_ENV
        .iter()
        .map(|name| EnvStatus {
            name: (*name).into(),
            configured: std::env::var_os(name).is_some_and(|value| !value.is_empty()),
        })
        .collect()
}

fn reject_leaked_secrets(value: &impl Serialize) -> Result<()> {
    let encoded = serde_json::to_value(value).map_err(|error| Error::Storage(error.to_string()))?;
    if leaks_secret(&encoded) {
        return Err(Error::Storage(
            "system health payload contained secret material".into(),
        ));
    }
    Ok(())
}

fn leaks_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => contains_secret_material(text),
        Value::Array(items) => items.iter().any(leaks_secret),
        Value::Object(map) => map.values().any(leaks_secret),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_capacity_warns_below_the_boundary_and_skips_missing_measurements() {
        let full = capacity_check(Ok(0));
        assert_eq!(full.level, Level::Warning);
        assert!(full.ok && full.fix.is_some());
        assert!(full.detail.contains("0 MiB"));
        assert_eq!(capacity_check(Ok(64 * MIB - 1)).level, Level::Warning);
        let enough = capacity_check(Ok(64 * MIB));
        assert_eq!(enough.level, Level::Ok);
        assert!(enough.fix.is_none());
        let missing = capacity_check(Err("measurement unavailable"));
        assert_eq!(missing.level, Level::Skipped);
        assert!(missing.ok && missing.fix.is_none());
    }

    #[test]
    fn catalog_lists_twenty_eight_sorted_kinds() {
        let kinds = node_kinds();
        assert_eq!(kinds.len(), 28);
        let mut sorted = kinds.clone();
        sorted.sort();
        assert_eq!(kinds, sorted);
        assert!(kinds.contains(&"data_table".into()));
        assert!(kinds.contains(&"web_extract".into()));
    }

    /// How often the schema of the database file was changed, as another
    /// connection to the file sees it.
    fn schema_changes(path: &std::path::Path) -> i64 {
        rusqlite::Connection::open(path)
            .unwrap()
            .query_row("PRAGMA schema_version", [], |row| row.get(0))
            .unwrap()
    }

    fn named(store: &SqliteStore, name: &str) -> i64 {
        store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name=?1 COLLATE NOCASE",
                [name],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn scratch_file(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let folder = std::env::temp_dir().join(format!(
            "reddington-write-check-{name}-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        (folder.clone(), folder.join("studio.sqlite"))
    }

    #[test]
    fn the_write_check_is_committed_to_the_file_and_leaves_nothing() {
        let (folder, path) = scratch_file("committed");
        let mut store = SqliteStore::open(&path).unwrap();
        let before = schema_changes(&path);
        let tables: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            database_write(&mut store).unwrap(),
            "sqlite write round-trip succeeded"
        );
        // Another connection sees the file changed twice (made, taken away):
        // the write reached the file, it did not stay in this connection.
        assert_eq!(schema_changes(&path), before + 2);
        assert_eq!(named(&store, SCRATCH_TABLE), 0);
        let after: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| row.get(0))
            .unwrap();
        assert_eq!(after, tables);
        drop(store);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn the_write_check_leaves_what_already_bears_its_name_as_it_is() {
        for made in [
            "CREATE TABLE reddington_self_check (note TEXT NOT NULL, kept INTEGER);
             INSERT INTO reddington_self_check VALUES ('mine', 1), ('also mine', 2);",
            "CREATE TABLE Reddington_Self_Check (other TEXT);
             INSERT INTO Reddington_Self_Check VALUES ('mine');",
            "CREATE VIEW reddington_self_check AS SELECT id FROM workflows;",
            "CREATE INDEX reddington_self_check ON workflows(id);",
        ] {
            let (folder, path) = scratch_file("taken");
            let mut store = SqliteStore::open(&path).unwrap();
            store.connection.execute_batch(made).unwrap();
            let kept = |store: &SqliteStore| -> (String, Vec<String>) {
                let sql = store
                    .connection
                    .query_row(
                        "SELECT type || ' ' || sql FROM sqlite_master WHERE name=?1 COLLATE NOCASE",
                        [SCRATCH_TABLE],
                        |row| row.get(0),
                    )
                    .unwrap();
                let rows = if made.contains("INSERT") {
                    let mut statement = store
                        .connection
                        .prepare("SELECT * FROM reddington_self_check ORDER BY 1")
                        .unwrap();
                    statement
                        .query_map([], |row| row.get::<_, String>(0))
                        .unwrap()
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .unwrap()
                } else {
                    Vec::new()
                };
                (sql, rows)
            };
            let before = (kept(&store), schema_changes(&path));
            for _ in 0..2 {
                let told = database_write(&mut store).unwrap_err();
                assert!(matches!(told, Error::Conflict(_)), "{made}: {told}");
                assert!(
                    told.to_string()
                        .contains("already holds something named reddington_self_check"),
                    "{told}"
                );
            }
            // Its definition and its rows are what they were, and nothing was written.
            assert_eq!((kept(&store), schema_changes(&path)), before, "{made}");
            // The whole self-check says so as a failed check with what to do.
            let report = self_check(&mut store).unwrap();
            let check = report
                .checks
                .iter()
                .find(|check| check.name == "database_write")
                .unwrap();
            assert_eq!(check.level, Level::Failed);
            assert!(
                check
                    .fix
                    .as_deref()
                    .unwrap()
                    .contains("rename it or take it away")
            );
            assert_eq!((kept(&store), schema_changes(&path)), before, "{made}");
            drop(store);
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn a_write_check_that_fails_half_way_leaves_nothing() {
        let (folder, path) = scratch_file("half-way");
        let mut store = SqliteStore::open(&path).unwrap();
        let before = schema_changes(&path);
        // After the table is made and written to.
        let told = write_round_trip(&mut store, || {
            Err(Error::Storage("stopped half-way".into()))
        })
        .unwrap_err();
        assert_eq!(
            told.to_string(),
            Error::Storage("stopped half-way".into()).to_string()
        );
        assert_eq!(named(&store, SCRATCH_TABLE), 0);
        assert_eq!(schema_changes(&path), before);
        // A file that takes no more pages, as on a full disk: the table
        // cannot be made, the check fails, and nothing is left.
        store.connection.execute_batch("VACUUM;").unwrap();
        let pages: i64 = store
            .connection
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        let limit: i64 = store
            .connection
            .query_row(&format!("PRAGMA max_page_count={pages}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(limit, pages);
        let before = schema_changes(&path);
        let full = database_write(&mut store).unwrap_err();
        assert!(full.to_string().contains("full"), "{full}");
        assert_eq!(named(&store, SCRATCH_TABLE), 0);
        assert_eq!(schema_changes(&path), before);
        let report = self_check(&mut store).unwrap();
        let check = report
            .checks
            .iter()
            .find(|check| check.name == "database_write")
            .unwrap();
        assert_eq!(check.level, Level::Failed);
        assert!(
            check
                .fix
                .as_deref()
                .unwrap()
                .contains("the disk is not full")
        );
        // With room again, the check passes: the failed ones left nothing in its way.
        store
            .connection
            .query_row("PRAGMA max_page_count=1073741823", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap();
        assert!(database_write(&mut store).is_ok());
        assert_eq!(named(&store, SCRATCH_TABLE), 0);
        drop(store);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn two_write_checks_at_once_do_not_meet_each_other_s_table() {
        let (folder, path) = scratch_file("at-once");
        drop(SqliteStore::open(&path).unwrap());
        // As the doctor command beside the Studio: each with its own connection.
        // Opened before any of them writes, and few enough writes in all that
        // the last to get the lock gets it well within the store's busy wait,
        // also on a slow disk: this is about their tables, not about waiting.
        let mut stores: Vec<_> = (0..4).map(|_| SqliteStore::open(&path).unwrap()).collect();
        // While one check has its table, the others see none.
        let (first, others) = stores.split_at_mut(1);
        write_round_trip(&mut first[0], || {
            assert!(others.iter().all(|store| named(store, SCRATCH_TABLE) == 0));
            Ok(())
        })
        .unwrap();
        let together = std::sync::Arc::new(std::sync::Barrier::new(stores.len()));
        let checks: Vec<_> = stores
            .into_iter()
            .map(|mut store| {
                let together = together.clone();
                std::thread::spawn(move || {
                    together.wait();
                    (0..10)
                        .map(|_| database_write(&mut store).map_err(|error| error.to_string()))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for check in checks {
            for told in check.join().unwrap() {
                assert_eq!(told.as_deref(), Ok("sqlite write round-trip succeeded"));
            }
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(named(&store, SCRATCH_TABLE), 0);
        drop(store);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
