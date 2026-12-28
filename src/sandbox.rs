//! One sandbox per agent session.
//!
//! By default every agent shares one folder (`REDDINGTON_AGENT_WORKSPACE`)
//! and `shell_run` runs as the server's own user. With the scope set to
//! `run`, each run gets its own folder under `<workspace>/.sessions/`, and,
//! when the server runs as root, its own Linux user:
//!
//! - `none`: a folder of its own, nothing more. The command runs as the
//!   server's user and can read whatever the server can.
//! - `user`: the command runs as a user id used by no other session, with
//!   `no_new_privs` and no capabilities. Unix permissions keep it out of the
//!   database, the server's environment and the other sessions.
//! - `namespaces`: `user`, plus its own mount, process and IPC namespaces:
//!   a private `/tmp`, no view of other processes, and optionally no network.
//!
//! A level is never lowered in silence: `REDDINGTON_SANDBOX_REQUIRE` names
//! the lowest level `shell_run` may run at, and the tool is refused below it.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use serde_json::{Value, json};

use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;

pub const SCHEMA_VERSION: i64 = 62;
pub const SCOPE_ENV: &str = "REDDINGTON_SANDBOX_SCOPE";
pub const REQUIRE_ENV: &str = "REDDINGTON_SANDBOX_REQUIRE";
pub const NETWORK_ENV: &str = "REDDINGTON_SANDBOX_NETWORK";
pub const UID_BASE_ENV: &str = "REDDINGTON_SANDBOX_UID_BASE";
pub const MAX_MB_ENV: &str = "REDDINGTON_SANDBOX_MAX_MB";
pub const IDLE_HOURS_ENV: &str = "REDDINGTON_SANDBOX_IDLE_HOURS";
/// Sessions that can exist at once: each holds one user id of the range.
pub const SLOTS: u32 = 1_000;
pub(crate) const SESSIONS_DIR: &str = ".sessions";
const MAX_WALK_ENTRIES: usize = 100_000;
/// From this many slots in use, sandboxes of ended runs are removed early.
pub const CROWDED_SLOTS: u32 = SLOTS / 10 * 9;
const SETPRIV: &str = "setpriv";
const UNSHARE: &str = "unshare";

/// How far a session is kept apart from the server and from other sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    None,
    User,
    Namespaces,
}

impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::User => "user",
            Level::Namespaces => "namespaces",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Level::None),
            "user" => Some(Level::User),
            "namespaces" => Some(Level::Namespaces),
            _ => None,
        }
    }
}

/// Which folder agent tools work in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// One folder for every agent (the default).
    Shared,
    /// One folder, and where possible one user, per run.
    Run,
}

impl Scope {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "shared" => Some(Scope::Shared),
            "run" => Some(Scope::Run),
            _ => None,
        }
    }
}

/// What the operator set. Read once at start; a bad value stops the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub scope: Scope,
    pub require: Level,
    pub network: bool,
    pub uid_base: u32,
    pub max_bytes: u64,
    pub idle_ms: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            scope: Scope::Shared,
            require: Level::None,
            network: true,
            uid_base: 61_000,
            max_bytes: 512 * 1024 * 1024,
            idle_ms: 24 * 3_600_000,
        }
    }
}

fn number(name: &str, text: &str, lowest: u64, highest: u64) -> std::result::Result<u64, String> {
    text.trim()
        .parse::<u64>()
        .ok()
        .filter(|value| (lowest..=highest).contains(value))
        .ok_or_else(|| format!("{name} must be a whole number from {lowest} to {highest}"))
}

impl Settings {
    pub fn from_lookup(
        lookup: impl Fn(&str) -> Option<String>,
    ) -> std::result::Result<Self, String> {
        let mut settings = Settings::default();
        if let Some(text) = lookup(SCOPE_ENV) {
            settings.scope = Scope::parse(text.trim())
                .ok_or_else(|| format!("{SCOPE_ENV} must be `shared` or `run`"))?;
        }
        if let Some(text) = lookup(REQUIRE_ENV) {
            settings.require = Level::parse(text.trim())
                .ok_or_else(|| format!("{REQUIRE_ENV} must be `none`, `user` or `namespaces`"))?;
        }
        if let Some(text) = lookup(NETWORK_ENV) {
            settings.network = match text.trim() {
                "on" => true,
                "off" => false,
                _ => return Err(format!("{NETWORK_ENV} must be `on` or `off`")),
            };
        }
        if let Some(text) = lookup(UID_BASE_ENV) {
            // Below 10000 are the machine's own accounts; the range must fit in 32 bits.
            settings.uid_base = number(UID_BASE_ENV, &text, 10_000, 4_000_000_000)? as u32;
        }
        if let Some(text) = lookup(MAX_MB_ENV) {
            settings.max_bytes = number(MAX_MB_ENV, &text, 1, 1_048_576)? * 1024 * 1024;
        }
        if let Some(text) = lookup(IDLE_HOURS_ENV) {
            settings.idle_ms = number(IDLE_HOURS_ENV, &text, 1, 8_760)? as i64 * 3_600_000;
        }
        // Cutting the network needs a network namespace: say so at start, not at the first call.
        if !settings.network && settings.require < Level::Namespaces {
            return Err(format!(
                "{NETWORK_ENV}=off needs {REQUIRE_ENV}=namespaces: only a network namespace cuts the network"
            ));
        }
        Ok(settings)
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();
static OFFERED: OnceLock<Level> = OnceLock::new();

/// Reads the settings from the environment. Called once at start.
pub fn configure() -> std::result::Result<&'static Settings, String> {
    let settings = Settings::from_lookup(|name| std::env::var(name).ok())?;
    Ok(SETTINGS.get_or_init(|| settings))
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(Settings::default)
}

fn effective_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("Uid:"))?;
    line.split_whitespace().nth(2)?.parse().ok()
}

fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn probe() -> Level {
    if effective_uid() != Some(0) {
        return Level::None;
    }
    let drops = quiet(SETPRIV)
        .args(drop_arguments(settings().uid_base))
        .arg("/bin/true")
        .status()
        .is_ok_and(|status| status.success());
    if !drops {
        return Level::None;
    }
    let namespaces = quiet(UNSHARE)
        .args([
            "--mount", "--pid", "--fork", "--ipc", "--net", "--", "/bin/sh", "-c",
        ])
        .arg("mount -t tmpfs tmpfs /tmp && mount -t proc proc /proc")
        .status()
        .is_ok_and(|status| status.success());
    if namespaces {
        Level::Namespaces
    } else {
        Level::User
    }
}

/// The strongest level this process can give a session, found by trying it.
pub fn offered() -> Level {
    *OFFERED.get_or_init(probe)
}

/// What the health report shows about sandboxes.
pub fn snapshot() -> Value {
    let settings = settings();
    json!({
        "scope": settings.scope,
        "offered": offered(),
        "require": settings.require,
        "network": settings.network,
        "uid_base": settings.uid_base,
        "max_mb": settings.max_bytes / (1024 * 1024),
        "idle_hours": settings.idle_ms / 3_600_000,
    })
}

/// Whether `shell_run` may run at `level`.
pub fn admits(level: Level) -> Result<()> {
    let require = settings().require;
    if level < require {
        return Err(Error::Invalid(format!(
            "shell_run needs sandbox isolation `{}`; this session has `{}` ({REQUIRE_ENV})",
            require.as_str(),
            level.as_str()
        )));
    }
    Ok(())
}

/// The key of the session every agent step of one run shares.
pub fn run_key(run_id: i64) -> String {
    format!("run-{run_id}")
}

fn valid_key(key: &str) -> bool {
    (1..=96).contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// One session's folder and the user its commands run as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub key: String,
    pub dir: PathBuf,
    pub level: Level,
    /// The session's own user id; `None` at level `none`.
    pub uid: Option<u32>,
}

impl Session {
    /// The folder every agent shares when no session has its own: no isolation.
    pub fn shared(root: &Path) -> Self {
        Session {
            key: "shared".into(),
            dir: root.to_path_buf(),
            level: Level::None,
            uid: None,
        }
    }
}

/// A row of `agent_sandboxes`, as the Studio lists it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SandboxRow {
    pub session_key: String,
    pub workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<u32>,
    pub bytes: i64,
    pub over_quota: bool,
    pub created_ms: i64,
    pub last_used_ms: i64,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_sandboxes(
            session_key TEXT PRIMARY KEY CHECK(length(session_key) BETWEEN 1 AND 96),
            workspace_id TEXT NOT NULL,
            run_id INTEGER,
            slot INTEGER NOT NULL UNIQUE CHECK(slot BETWEEN 0 AND 999),
            level TEXT NOT NULL CHECK(level IN ('none','user','namespaces')),
            bytes INTEGER NOT NULL DEFAULT 0,
            over_quota INTEGER NOT NULL DEFAULT 0 CHECK(over_quota IN (0,1)),
            created_ms INTEGER NOT NULL,
            last_used_ms INTEGER NOT NULL
         ) STRICT;
         CREATE INDEX IF NOT EXISTS agent_sandboxes_idle ON agent_sandboxes(last_used_ms);
         PRAGMA user_version=62;",
    )?;
    Ok(())
}

fn row(level_uid_base: u32) -> impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<SandboxRow> {
    move |row| {
        let level: String = row.get(4)?;
        let slot: u32 = row.get(3)?;
        Ok(SandboxRow {
            session_key: row.get(0)?,
            workspace_id: row.get(1)?,
            run_id: row.get(2)?,
            uid: (level != "none").then_some(level_uid_base + slot),
            level,
            bytes: row.get(5)?,
            over_quota: row.get::<_, i64>(6)? != 0,
            created_ms: row.get(7)?,
            last_used_ms: row.get(8)?,
        })
    }
}

const ROW_SELECT: &str = "SELECT session_key,workspace_id,run_id,slot,level,bytes,over_quota,created_ms,last_used_ms FROM agent_sandboxes";

impl SqliteStore {
    /// Finds the session's row, or gives it the lowest free slot. The slot
    /// decides the user id, so no two live sessions share one.
    pub fn open_sandbox(
        &mut self,
        key: &str,
        workspace_id: &str,
        run_id: Option<i64>,
        level: Level,
        now: i64,
    ) -> Result<u32> {
        if !valid_key(key) {
            return Err(Error::Invalid("invalid sandbox session key".into()));
        }
        let tx = self.write()?;
        let known: Option<u32> = tx
            .query_row(
                "SELECT slot FROM agent_sandboxes WHERE session_key=?1",
                [key],
                |row| row.get(0),
            )
            .optional()?;
        let slot = match known {
            Some(slot) => {
                tx.execute(
                    "UPDATE agent_sandboxes SET last_used_ms=?2 WHERE session_key=?1",
                    params![key, now],
                )?;
                slot
            }
            None => {
                let taken: Vec<u32> = tx
                    .prepare("SELECT slot FROM agent_sandboxes ORDER BY slot")?
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let slot = (0..SLOTS)
                    .zip(taken.iter().copied().chain(std::iter::repeat(u32::MAX)))
                    .find(|(candidate, used)| candidate != used)
                    .map(|(candidate, _)| candidate)
                    .ok_or_else(|| {
                        Error::Conflict(
                            "every sandbox user id is in use: remove sandboxes that are no longer needed".into(),
                        )
                    })?;
                tx.execute(
                    "INSERT INTO agent_sandboxes(session_key,workspace_id,run_id,slot,level,created_ms,last_used_ms)
                     VALUES(?1,?2,?3,?4,?5,?6,?6)",
                    params![key, workspace_id, run_id, slot, level.as_str(), now],
                )?;
                slot
            }
        };
        tx.commit()?;
        Ok(slot)
    }

    /// Stores what the session's folder holds after a tool call.
    pub fn measure_sandbox(&mut self, key: &str, bytes: u64, over: bool, now: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE agent_sandboxes SET bytes=?2, over_quota=?3, last_used_ms=?4 WHERE session_key=?1",
            params![key, bytes.min(i64::MAX as u64) as i64, over, now],
        )?;
        Ok(())
    }

    pub fn sandboxes(&self, workspace_id: Option<&str>) -> Result<Vec<SandboxRow>> {
        let base = settings().uid_base;
        let mut statement = self.connection.prepare(&format!(
            "{ROW_SELECT} WHERE ?1 IS NULL OR workspace_id=?1 ORDER BY last_used_ms DESC LIMIT 500"
        ))?;
        let rows = statement
            .query_map([workspace_id], row(base))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn sandbox(&self, key: &str) -> Result<SandboxRow> {
        self.connection
            .query_row(
                &format!("{ROW_SELECT} WHERE session_key=?1"),
                [key],
                row(settings().uid_base),
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    /// Sessions nobody used since `before`, oldest first. A chat thread's
    /// sandbox lives as long as its thread (`crate::harness`), not by this rule.
    pub fn idle_sandboxes(&self, before: i64, limit: u32) -> Result<Vec<SandboxRow>> {
        let mut statement = self.connection.prepare(&format!(
            "{ROW_SELECT} WHERE last_used_ms<?1 AND session_key NOT LIKE 'chat-%' ORDER BY last_used_ms LIMIT ?2"
        ))?;
        let rows = statement
            .query_map(params![before, limit], row(settings().uid_base))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// When most slots are taken, the sandboxes of runs that have ended,
    /// oldest first. Kept for the idle time otherwise, so that what a run left
    /// can still be read; with a sandbox per run, a thousand runs inside that
    /// time used every slot and the next run was refused.
    pub fn crowded_sandboxes(&self, limit: u32) -> Result<Vec<SandboxRow>> {
        let held: u32 =
            self.connection
                .query_row("SELECT COUNT(*) FROM agent_sandboxes", [], |row| row.get(0))?;
        if held < CROWDED_SLOTS {
            return Ok(Vec::new());
        }
        let mut statement = self.connection.prepare(&format!(
            "{ROW_SELECT} WHERE run_id IS NOT NULL AND session_key NOT LIKE 'chat-%'
               AND NOT EXISTS(SELECT 1 FROM runs r WHERE r.id=agent_sandboxes.run_id AND r.finished_ms IS NULL)
             ORDER BY last_used_ms, slot LIMIT ?1"
        ))?;
        let rows = statement
            .query_map([limit], row(settings().uid_base))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Forgets a session whose folder is gone, freeing its slot and user id.
    pub fn forget_sandbox(&mut self, key: &str) -> Result<bool> {
        let tx = self.write()?;
        // A deleted Git project has lost the cwd of its ACP session. Clear
        // that resumable id in the same transaction as freeing the sandbox;
        // the Git preparation row is removed by its foreign key.
        tx.execute(
            "UPDATE chat_harness_sessions SET acp_session_id=NULL
             WHERE session_id=?1 AND EXISTS(
                 SELECT 1 FROM chat_git_projects WHERE session_key=?1
             )",
            [key],
        )?;
        let removed = tx.execute("DELETE FROM agent_sandboxes WHERE session_key=?1", [key])? > 0;
        tx.commit()?;
        Ok(removed)
    }
}

fn storage(what: &str) -> impl Fn(std::io::Error) -> Error + '_ {
    move |error| Error::Storage(format!("{what}: {error}"))
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn give(path: &Path, uid: u32) -> std::io::Result<()> {
    // `lchown`: a link planted in the session must not hand over what it points at.
    std::os::unix::fs::lchown(path, Some(uid), Some(uid))
}

#[cfg(not(unix))]
fn give(_path: &Path, _uid: u32) -> std::io::Result<()> {
    Ok(())
}

fn sessions_root(workspace: &Path) -> PathBuf {
    workspace.join(SESSIONS_DIR)
}

/// Creates the session's folder: its own user's, closed to everyone else.
pub fn prepare(workspace: &Path, key: &str, level: Level, slot: u32) -> Result<Session> {
    if !valid_key(key) {
        return Err(Error::Invalid("invalid sandbox session key".into()));
    }
    let root = sessions_root(workspace);
    fs::create_dir_all(&root).map_err(storage("sandbox root"))?;
    // Others may pass through to their own folder, and see no names.
    set_mode(&root, 0o711).map_err(storage("sandbox root"))?;
    let dir = root.join(key);
    let fresh = !dir.exists();
    if fresh {
        fs::create_dir(&dir).map_err(storage("sandbox folder"))?;
    }
    let dir = dir.canonicalize().map_err(storage("sandbox folder"))?;
    if !dir.starts_with(root.canonicalize().map_err(storage("sandbox root"))?) {
        return Err(Error::Invalid(
            "sandbox folder left the sandbox root".into(),
        ));
    }
    set_mode(&dir, 0o700).map_err(storage("sandbox folder"))?;
    let uid = (level != Level::None).then_some(settings().uid_base + slot);
    if let Some(uid) = uid {
        passable(&dir)?;
        give(&dir, uid).map_err(storage("sandbox folder owner"))?;
    }
    Ok(Session {
        key: key.to_owned(),
        dir,
        level,
        uid,
    })
}

/// A session's user reaches its folder only if every folder above lets others pass.
#[cfg(unix)]
fn passable(dir: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for ancestor in dir.ancestors().skip(1) {
        let mode = fs::metadata(ancestor)
            .map_err(storage("sandbox path"))?
            .permissions()
            .mode();
        if mode & 0o001 == 0 {
            return Err(Error::Invalid(format!(
                "sandbox users cannot pass through {}: give it search permission for others (chmod o+x)",
                ancestor.display()
            )));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn passable(_dir: &Path) -> Result<()> {
    Ok(())
}

/// Serialises tool calls on one session, across worker processes: the
/// server's own file tools must never run while the session's commands do.
pub fn lock(workspace: &Path, key: &str) -> Result<File> {
    if !valid_key(key) {
        return Err(Error::Invalid("invalid sandbox session key".into()));
    }
    let root = sessions_root(workspace);
    fs::create_dir_all(&root).map_err(storage("sandbox root"))?;
    let path = root.join(format!("{key}.lock"));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(storage("sandbox lock"))?;
    file.lock().map_err(storage("sandbox lock"))?;
    Ok(file)
}

/// Hands a path the server's file tools created to the session's user, with
/// every folder between it and the session's folder.
pub fn hand_over(session: &Session, path: &Path) -> Result<()> {
    let Some(uid) = session.uid else {
        return Ok(());
    };
    let mut current = path;
    while current != session.dir && current.starts_with(&session.dir) {
        give(current, uid).map_err(storage("sandbox file owner"))?;
        match current.parent() {
            Some(parent) => current = parent,
            None => break,
        }
    }
    Ok(())
}

/// Refuses foreign-owned paths and multiply linked files, checking both the
/// lexical and resolved ancestors before the server accesses or takes ownership
/// of a path. The session's user must own the target, not just a link to it.
#[cfg(unix)]
pub fn owned(session: &Session, path: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let Some(uid) = session.uid else {
        return Ok(());
    };
    let denied = || Error::Invalid("path does not belong to this sandbox".into());
    let check = |meta: &fs::Metadata| {
        if meta.uid() != uid || (meta.is_file() && meta.nlink() > 1) {
            Err(denied())
        } else {
            Ok(())
        }
    };
    if !path.starts_with(&session.dir) {
        return Err(denied());
    }
    let mut resolved = None;
    for ancestor in path
        .ancestors()
        .take_while(|ancestor| ancestor.starts_with(&session.dir))
    {
        match ancestor.symlink_metadata() {
            Ok(meta) => {
                check(&meta)?;
                if resolved.is_none() {
                    resolved = Some(ancestor.canonicalize().map_err(|_| denied())?);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(denied()),
        }
    }
    let resolved = resolved.ok_or_else(denied)?;
    if !resolved.starts_with(&session.dir) {
        return Err(denied());
    }
    for ancestor in resolved
        .ancestors()
        .take_while(|ancestor| ancestor.starts_with(&session.dir))
    {
        check(&ancestor.symlink_metadata().map_err(|_| denied())?)?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn owned(_session: &Session, _path: &Path) -> Result<()> {
    Ok(())
}

/// Bytes the folder holds. `None` when it holds more entries than are worth
/// counting, or something that cannot be read.
pub fn usage(dir: &Path) -> Option<u64> {
    // Gone between being listed and being read: nothing to count.
    let gone = |error: &std::io::Error| error.kind() == std::io::ErrorKind::NotFound;
    let mut total = 0_u64;
    let mut seen = 0_usize;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        // What cannot be read cannot be counted, and counts as too much. It
        // used to be skipped, so anything kept under a path too long to open
        // (folders nested past the system's limit) was outside the allowance.
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) if gone(&error) => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let Ok(entry) = entry else {
                return None;
            };
            seen += 1;
            if seen > MAX_WALK_ENTRIES {
                return None;
            }
            // Never through a link: it may point anywhere.
            let meta = match entry.path().symlink_metadata() {
                Ok(meta) => meta,
                Err(error) if gone(&error) => continue,
                Err(_) => return None,
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Some(total)
}

/// What the folder holds, and whether that is over the session's allowance.
pub fn measure(session: &Session) -> (u64, bool) {
    match usage(&session.dir) {
        Some(bytes) => (bytes, bytes > settings().max_bytes),
        None => (u64::MAX, true),
    }
}

fn drop_arguments(uid: u32) -> Vec<String> {
    vec![
        format!("--reuid={uid}"),
        format!("--regid={uid}"),
        "--clear-groups".into(),
        "--no-new-privs".into(),
        "--inh-caps=-all".into(),
        "--bounding-set=-all".into(),
    ]
}

/// Whether any visible process may still belong to the UID. Errors other
/// than a process disappearing during the scan are uncertainty, not proof
/// that the UID is free. A zombie still occupies this UID until reaped.
fn uid_may_be_running(proc_root: &Path, uid: u32) -> bool {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return true;
    };
    let wanted = uid.to_string();
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        if !entry
            .file_name()
            .to_string_lossy()
            .bytes()
            .all(|byte| byte.is_ascii_digit())
        {
            continue;
        }
        let status = match fs::read(entry.path().join("status")) {
            Ok(status) => status,
            // A PID may have exited between enumeration and reading.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return true,
        };
        let Some(line) = status
            .split(|byte| *byte == b'\n')
            .find(|line| line.starts_with(b"Uid:"))
        else {
            return true;
        };
        let mut fields = line[4..]
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        for _ in 0..4 {
            let Some(field) = fields.next() else {
                return true;
            };
            if !field.iter().all(|byte| byte.is_ascii_digit()) || field == wanted.as_bytes() {
                return true;
            }
        }
        if fields.next().is_some() {
            return true;
        }
    }
    false
}

fn uid_is_running(uid: u32) -> bool {
    uid_may_be_running(Path::new("/proc"), uid)
}

/// Attempts to kill every process of the session's UID. Returns true only
/// when the visible process scan no longer finds that UID or uncertainty.
/// With no dedicated UID this is not a process-cleanup guarantee.
pub fn stop_processes(session: &Session) -> bool {
    let Some(uid) = session.uid else { return true };
    for _ in 0..40 {
        if !uid_is_running(uid) {
            return true;
        }
        // As that user, `kill -1` reaches every process of the user and no other.
        let _ = quiet(SETPRIV)
            .args([
                format!("--reuid={uid}"),
                format!("--regid={uid}"),
                "--clear-groups".into(),
            ])
            .args(["/bin/kill", "-KILL", "-1"])
            .status();
        std::thread::sleep(Duration::from_millis(25));
    }
    !uid_is_running(uid)
}

/// The program and arguments that run `script` inside the session.
pub fn command_line(session: &Session, script: &str, cpu_seconds: u64) -> (String, Vec<String>) {
    let limits = format!("ulimit -t {cpu_seconds} -f 65536 2>/dev/null");
    match (session.level, session.uid) {
        (Level::None, _) | (_, None) => (
            "/bin/sh".into(),
            vec!["-c".into(), format!("{limits}; {script}")],
        ),
        (level, Some(uid)) => {
            // Its own user makes a process ceiling meaningful: it counts this session only.
            let inner = format!("{limits}; ulimit -u 256 -n 256 2>/dev/null; {script}");
            if level == Level::User {
                let mut arguments = drop_arguments(uid);
                arguments.extend(["/bin/sh".into(), "-c".into(), inner]);
                return (SETPRIV.into(), arguments);
            }
            // Private /tmp, /var/tmp and /dev/shm, and a /proc that shows this session only.
            // The script and the folder travel as arguments, never spliced into the outer shell.
            // A session folder that lives under one of the places made private is put
            // back at its own path: the command starts in it, so `.` still names it.
            let hidden = ["/tmp", "/var/tmp", "/dev/shm"]
                .iter()
                .any(|mount| session.dir.starts_with(mount));
            let rebind = if hidden {
                // Through the process's own link to it: its path now names the empty new /tmp.
                " && mkdir -p \"$1\" && mount -c --bind /proc/self/cwd \"$1\" && cd \"$1\""
            } else {
                ""
            };
            let mut drop = vec![SETPRIV.to_owned()];
            drop.extend(drop_arguments(uid));
            let outer = format!(
                "mount -t tmpfs -o size=64m,mode=1777 tmpfs /tmp \
                 && mount -t tmpfs -o size=16m,mode=1777 tmpfs /var/tmp \
                 && mount -t tmpfs -o size=16m,mode=1777 tmpfs /dev/shm \
                 && mount -t proc proc /proc{rebind} \
                 && exec {} /bin/sh -c \"$0\"",
                drop.join(" ")
            );
            let mut arguments: Vec<String> =
                ["--mount", "--pid", "--fork", "--ipc", "--kill-child"]
                    .map(String::from)
                    .to_vec();
            if !settings().network {
                arguments.push("--net".into());
            }
            arguments.extend([
                "--".into(),
                "/bin/sh".into(),
                "-c".into(),
                outer,
                inner,
                session.dir.to_string_lossy().into_owned(),
            ]);
            (UNSHARE.into(), arguments)
        }
    }
}

/// The session a stored row describes. Its folder may be gone already.
pub fn session_of(workspace: &Path, row: &SandboxRow) -> Session {
    let dir = sessions_root(workspace).join(&row.session_key);
    Session {
        key: row.session_key.clone(),
        dir: dir.canonicalize().unwrap_or(dir),
        level: Level::parse(&row.level).unwrap_or(Level::None),
        uid: row.uid,
    }
}

/// Removes a session's folder for good, after stopping whatever it still runs.
/// The folder is named by the key alone, never by a path someone passed in.
pub fn remove(workspace: &Path, key: &str, uid: Option<u32>) -> Result<()> {
    if !valid_key(key) {
        return Err(Error::Invalid("invalid sandbox session key".into()));
    }
    let root = sessions_root(workspace);
    let dir = root.join(key);
    let session = Session {
        key: key.to_owned(),
        dir: dir.clone(),
        level: Level::None,
        uid,
    };
    if !stop_processes(&session) {
        return Err(Error::Conflict(
            "the session's processes could not be stopped".into(),
        ));
    }
    match fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(storage("sandbox folder")(error)),
    }
    // The lock file stays: removing it while held would let a waiter lock a
    // file that is no longer the one the next caller opens.
    Ok(())
}

/// Closes a folder to everyone but its owner.
pub fn private_dir(path: &Path) {
    let _ = set_mode(path, 0o700);
}

/// Closes a file to everyone but its owner, creating it if it is not there.
/// The database must not be readable by a session's user.
pub fn owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if !path.exists() {
            let _ = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(path);
        }
        let _ = set_mode(path, 0o600);
        // SQLite's side files, when they are already there.
        for suffix in ["-wal", "-shm"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            let side = PathBuf::from(name);
            if side.exists() {
                let _ = set_mode(&side, 0o600);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[cfg(unix)]
    #[test]
    fn owned_checks_the_resolved_file_and_all_existing_ancestors() {
        use std::os::unix::fs::{MetadataExt, symlink};
        let root = std::env::temp_dir().join(format!(
            "reddington-owned-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("folder")).unwrap();
        let root = root.canonicalize().unwrap();
        let uid = root.metadata().unwrap().uid();
        let session = Session {
            key: "test-owned".into(),
            dir: root.clone(),
            level: Level::User,
            uid: Some(uid),
        };
        fs::write(root.join("folder/normal"), "ok").unwrap();
        symlink(root.join("folder"), root.join("alias")).unwrap();
        assert!(owned(&session, &root.join("alias/normal")).is_ok());
        assert!(owned(&session, &root.join("alias/new/file")).is_ok());
        fs::hard_link(root.join("folder/normal"), root.join("second")).unwrap();
        symlink(root.join("second"), root.join("alias-file")).unwrap();
        assert!(owned(&session, &root.join("alias-file")).is_err());
        assert!(owned(&session, &root.join("alias/normal")).is_err());
        symlink(root.join("missing"), root.join("dangling")).unwrap();
        assert!(owned(&session, &root.join("dangling")).is_err());
        assert!(owned(&session, root.parent().unwrap()).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn process_scan_is_conservative_about_unreadable_or_incomplete_status() {
        let root = std::env::temp_dir().join(format!(
            "reddington-proc-scan-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let wanted = 61_234;
        assert!(uid_may_be_running(&root, wanted));
        fs::create_dir_all(root.join("12")).unwrap();
        fs::create_dir_all(root.join("self")).unwrap();
        // A disappeared PID and non-numeric entries cannot be live evidence.
        assert!(!uid_may_be_running(&root, wanted));
        let status = root.join("12/status");
        fs::write(&status, b"Name:\t\xff\nUid:\t1000\t1001\t1002\t1003\n").unwrap();
        assert!(!uid_may_be_running(&root, wanted));
        fs::write(&status, b"State:\tZ\nUid:\t1000\t61234\t1000\t1000\n").unwrap();
        assert!(uid_may_be_running(&root, wanted));
        fs::write(&status, b"Uid:\t1000\t1001\n").unwrap();
        assert!(uid_may_be_running(&root, wanted));
        fs::remove_file(&status).unwrap();
        fs::create_dir(&status).unwrap();
        assert!(uid_may_be_running(&root, wanted));
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn defaults_keep_todays_behaviour_and_bad_values_are_refused() {
        let settings = Settings::from_lookup(|_| None).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(
            (settings.scope, settings.require, settings.network),
            (Scope::Shared, Level::None, true)
        );
        let set = Settings::from_lookup(lookup(&[
            (SCOPE_ENV, "run"),
            (REQUIRE_ENV, "namespaces"),
            (NETWORK_ENV, "off"),
            (UID_BASE_ENV, "70000"),
            (MAX_MB_ENV, "64"),
            (IDLE_HOURS_ENV, "2"),
        ]))
        .unwrap();
        assert_eq!(
            (set.scope, set.require, set.network),
            (Scope::Run, Level::Namespaces, false)
        );
        assert_eq!(
            (set.uid_base, set.max_bytes, set.idle_ms),
            (70_000, 64 << 20, 7_200_000)
        );
        for (name, value) in [
            (SCOPE_ENV, "thread"),
            (SCOPE_ENV, ""),
            (REQUIRE_ENV, "root"),
            (NETWORK_ENV, "false"),
            (UID_BASE_ENV, "0"),
            (UID_BASE_ENV, "999"),
            (MAX_MB_ENV, "0"),
            (IDLE_HOURS_ENV, "1.5"),
        ] {
            assert!(
                Settings::from_lookup(lookup(&[(name, value)])).is_err(),
                "{name}={value}"
            );
        }
        // No network without the namespace that cuts it.
        assert!(Settings::from_lookup(lookup(&[(NETWORK_ENV, "off")])).is_err());
        assert!(
            Settings::from_lookup(lookup(&[(NETWORK_ENV, "off"), (REQUIRE_ENV, "user")])).is_err()
        );
    }

    #[test]
    fn levels_order_and_keys_are_plain() {
        assert!(Level::None < Level::User && Level::User < Level::Namespaces);
        assert_eq!(run_key(42), "run-42");
        assert!(valid_key("run-42") && valid_key("thread_a1"));
        for bad in ["", "../x", "a/b", "a b", "a.b", &"k".repeat(97)] {
            assert!(!valid_key(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_command_never_splices_the_script_into_the_outer_shell() {
        let dir = PathBuf::from("/srv/work/.sessions/run-1");
        let script = "echo \"$(id)\"; echo 'it''s' && rm -rf /";
        let none = Session {
            key: "run-1".into(),
            dir: dir.clone(),
            level: Level::None,
            uid: None,
        };
        let (program, arguments) = command_line(&none, script, 10);
        assert_eq!(program, "/bin/sh");
        assert!(arguments[1].ends_with(script));
        let user = Session {
            level: Level::User,
            uid: Some(61_007),
            ..none.clone()
        };
        let (program, arguments) = command_line(&user, script, 10);
        assert_eq!(program, SETPRIV);
        for flag in [
            "--reuid=61007",
            "--regid=61007",
            "--clear-groups",
            "--no-new-privs",
            "--inh-caps=-all",
            "--bounding-set=-all",
        ] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        assert!(arguments.last().unwrap().ends_with(script));
        let spaces = Session {
            level: Level::Namespaces,
            ..user
        };
        let (program, arguments) = command_line(&spaces, script, 10);
        assert_eq!(program, UNSHARE);
        for flag in ["--mount", "--pid", "--fork", "--ipc", "--kill-child"] {
            assert!(arguments.iter().any(|argument| argument == flag), "{flag}");
        }
        // The outer script names the inner one only as "$0"; the inner one is the last argument.
        let outer = &arguments[arguments.len() - 3];
        assert!(outer.contains("exec setpriv") && outer.ends_with("/bin/sh -c \"$0\""));
        assert!(!outer.contains("rm -rf") && !outer.contains("mount --bind"));
        assert!(arguments[arguments.len() - 2].ends_with(script));
        assert_eq!(arguments.last().unwrap(), "/srv/work/.sessions/run-1");
        // A folder under a place made private is bound back at its own path.
        let hidden = Session {
            dir: PathBuf::from("/tmp/w/.sessions/run-1"),
            ..spaces
        };
        let (_, arguments) = command_line(&hidden, script, 10);
        assert!(
            arguments[arguments.len() - 3]
                .contains("mount -c --bind /proc/self/cwd \"$1\" && cd \"$1\"")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_servers_file_tools_touch_only_what_the_session_owns() {
        use std::os::unix::fs::MetadataExt;
        let root =
            std::env::temp_dir().join(format!("reddington-sandbox-owned-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let file = root.join("mine.txt");
        fs::write(&file, "mine").unwrap();
        let me = fs::metadata(&file).unwrap().uid();
        let session = |uid| Session {
            key: "run-1".into(),
            dir: root.clone(),
            level: Level::User,
            uid,
        };
        assert!(owned(&session(Some(me)), &file).is_ok());
        assert!(owned(&session(Some(me)), &root.join("not-there-yet.txt")).is_ok());
        // Another user's file, as a hard link to it would be.
        assert!(owned(&session(Some(me + 1)), &file).is_err());
        // A second name for the same file.
        fs::hard_link(&file, root.join("second-name.txt")).unwrap();
        assert!(owned(&session(Some(me)), &file).is_err());
        assert!(owned(&session(Some(me)), &root.join("second-name.txt")).is_err());
        // Without a user of its own, a session has no owner to compare with.
        assert!(owned(&session(None), &file).is_ok());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn usage_counts_files_and_never_follows_links() {
        let root =
            std::env::temp_dir().join(format!("reddington-sandbox-usage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/one"), vec![0_u8; 1_000]).unwrap();
        fs::write(root.join("a/b/two"), vec![0_u8; 234]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/", root.join("a/everything")).unwrap();
        let bytes = usage(&root).unwrap();
        assert!((1_234..1_300).contains(&bytes), "{bytes}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn what_cannot_be_read_counts_as_over_the_allowance() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("reddington-usage-{nonce}"));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("small.txt"), b"12345").unwrap();
        assert_eq!(usage(&dir), Some(5));
        // A folder that is not there holds nothing.
        assert_eq!(usage(&dir.join("absent")), Some(0));
        // Folders nested past the longest path the system opens, with a file at the bottom.
        let name = "d".repeat(200);
        let script = format!(
            "cd \"$1\" && i=0 && while [ $i -lt 30 ]; do mkdir {name} && cd -P {name} || exit 1; i=$((i+1)); done && echo hidden > kept.txt"
        );
        let made = std::process::Command::new("sh")
            .args(["-c", &script, "sh"])
            .arg(&dir)
            .status()
            .unwrap();
        assert!(made.success());
        // It used to be skipped, and the folder read as holding five bytes.
        assert_eq!(usage(&dir), None);
        let session = Session {
            key: "s".into(),
            dir: dir.clone(),
            level: Level::None,
            uid: None,
        };
        assert_eq!(measure(&session), (u64::MAX, true));
        // And it can still be removed.
        fs::remove_dir_all(&dir).unwrap();
        assert!(!dir.exists());
    }
}
