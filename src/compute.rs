//! Compute hosts: machines the owner already has, reached over SSH.
//!
//! A host is registered by a person, with the name of the environment
//! variable that holds the path of its private key (never the key) and the
//! host's public key, pinned. Nothing runs on a host outside a *session*: a
//! window of time a person grants in the Studio. An agent can ask for one
//! and can never grant it. A session ends by a person, by its time, or by
//! idleness, and what it left running on the host is then stopped.
//!
//! The system's own `ssh` client does the work; there is no SSH library here.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;

pub const SCHEMA_VERSION: i64 = 63;
/// Longest a command may run in the foreground; longer work is a detached job.
pub const MAX_COMMAND_SECS: u64 = 300;
/// Largest file pushed to or pulled from a host in one call.
pub const MAX_TRANSFER: usize = 64 * 1024 * 1024;
const STDOUT_TAIL: usize = 32_768;
const STDERR_TAIL: usize = 8_192;
/// How long the stop of an ended session's jobs is retried on a host that does not answer.
pub const CLEANUP_RETRY_MS: i64 = 60 * 60 * 1000;
const DEFAULT_MINUTES: u32 = 60;
const DEFAULT_IDLE_MINUTES: u32 = 15;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostDraft {
    pub id: String,
    pub name: String,
    pub host: String,
    #[serde(default)]
    pub port: Option<u16>,
    pub username: String,
    /// Name of the environment variable that holds the private key's path.
    pub identity_file_env: String,
    /// The host's public key, `type base64`. Sessions need it.
    #[serde(default)]
    pub host_key: Option<String>,
    pub workdir: String,
    #[serde(default)]
    pub max_minutes: Option<u32>,
    #[serde(default)]
    pub idle_minutes: Option<u32>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Host {
    pub workspace_id: String,
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub identity_file_env: String,
    /// `SET`, `MISSING ENV` or `MISSING FILE`: never the path or the key.
    pub identity_status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
    pub workdir: String,
    pub max_minutes: u32,
    pub idle_minutes: u32,
    pub enabled: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Session {
    pub id: i64,
    pub workspace_id: String,
    pub host_id: String,
    /// `requested`, `active`, `denied` or `ended`.
    pub status: String,
    pub requested_by: String,
    pub reason: String,
    pub minutes: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub granted_by: Option<String>,
    pub created_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub granted_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    pub commands: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub info: Option<Value>,
    /// When the host confirmed that nothing of an ended session runs on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleaned_ms: Option<i64>,
}

fn invalid(text: &str) -> Error {
    Error::Invalid(text.into())
}

fn plain(text: &str, extra: &[u8]) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || extra.contains(&byte))
}

pub fn valid_host(host: &str) -> bool {
    (1..=253).contains(&host.len())
        && !host.starts_with('-')
        && !host.starts_with('.')
        && (plain(host, b".-") || (host.contains(':') && plain(host, b":")))
}

fn valid_username(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase() || byte == b'_')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte))
}

fn valid_env_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.as_bytes()[0].is_ascii_digit()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

/// A path made of plain names: nothing a shell or `ssh` could read as more.
pub fn valid_remote_path(path: &str, absolute_allowed: bool) -> bool {
    (1..=200).contains(&path.len())
        && plain(path, b"._/-")
        && !path.starts_with('-')
        && (absolute_allowed || !path.starts_with('/'))
        && !path
            .split('/')
            .any(|part| part == ".." || part.starts_with('-'))
        && !path.ends_with('/')
}

/// `type base64` with nothing else: what one line of `known_hosts` carries.
pub fn normalize_host_key(text: &str) -> Result<String> {
    let mut parts = text.split_whitespace();
    let (Some(kind), Some(blob), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(invalid(
            "host key must be `type base64`, as `ssh-keyscan` prints it",
        ));
    };
    let known = kind == "ssh-ed25519" || kind == "ssh-rsa" || kind.starts_with("ecdsa-sha2-nistp");
    if !known || !(16..=4096).contains(&blob.len()) || !plain(blob, b"+/=") {
        return Err(invalid(
            "host key must be an ed25519, ecdsa or rsa public key",
        ));
    }
    Ok(format!("{kind} {blob}"))
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut buffer, mut bits) = (0_u32, 0_u8);
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let word = chunk
            .iter()
            .fold(0_u32, |word, byte| (word << 8) | u32::from(*byte))
            << (8 * (3 - chunk.len()));
        for index in 0..=chunk.len() {
            out.push(ALPHABET[((word >> (18 - 6 * index)) & 63) as usize] as char);
        }
    }
    out
}

/// The fingerprint `ssh` shows for a key: `SHA256:` and unpadded base64.
pub fn fingerprint(host_key: &str) -> Option<String> {
    let blob = base64_decode(host_key.split_whitespace().nth(1)?)?;
    Some(format!("SHA256:{}", base64_encode(&Sha256::digest(blob))))
}

impl HostDraft {
    pub fn validate(&mut self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(invalid("invalid compute host id"));
        }
        self.name = self.name.trim().to_owned();
        if self.name.is_empty() || self.name.chars().count() > 80 {
            return Err(invalid("compute host name must have 1 to 80 characters"));
        }
        if !valid_host(&self.host) {
            return Err(invalid("host must be a host name or an IP address"));
        }
        if self.port == Some(0) {
            return Err(invalid("port must be between 1 and 65535"));
        }
        if !valid_username(&self.username) {
            return Err(invalid("username must be a plain Unix user name"));
        }
        if !valid_env_name(&self.identity_file_env) {
            return Err(invalid(
                "identity_file_env must be the NAME of an environment variable (for example COMPUTE_GPU_KEY_FILE) that holds the private key's path",
            ));
        }
        if let Some(key) = self
            .host_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        {
            self.host_key = Some(normalize_host_key(key)?);
        } else {
            self.host_key = None;
        }
        if !valid_remote_path(&self.workdir, true) {
            return Err(invalid(
                "workdir must be a plain path (letters, digits, `.`, `_`, `-`, `/`) without `..`",
            ));
        }
        if self
            .max_minutes
            .is_some_and(|minutes| !(1..=1440).contains(&minutes))
        {
            return Err(invalid("max_minutes must be between 1 and 1440"));
        }
        if self
            .idle_minutes
            .is_some_and(|minutes| !(1..=240).contains(&minutes))
        {
            return Err(invalid("idle_minutes must be between 1 and 240"));
        }
        Ok(())
    }
}

fn identity_status(env_name: &str) -> &'static str {
    match std::env::var(env_name) {
        Err(_) => "MISSING ENV",
        Ok(path) if path.trim().is_empty() => "MISSING ENV",
        Ok(path) if !Path::new(path.trim()).is_file() => "MISSING FILE",
        Ok(_) => "SET",
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS compute_hosts(
            workspace_id TEXT NOT NULL,
            id TEXT NOT NULL,
            name TEXT NOT NULL,
            host TEXT NOT NULL,
            port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
            username TEXT NOT NULL,
            identity_file_env TEXT NOT NULL,
            host_key TEXT,
            workdir TEXT NOT NULL,
            max_minutes INTEGER NOT NULL CHECK(max_minutes BETWEEN 1 AND 1440),
            idle_minutes INTEGER NOT NULL CHECK(idle_minutes BETWEEN 1 AND 240),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY(workspace_id,id)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS compute_sessions(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace_id TEXT NOT NULL,
            host_id TEXT NOT NULL,
            status TEXT NOT NULL CHECK(status IN ('requested','active','denied','ended')),
            requested_by TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            minutes INTEGER NOT NULL CHECK(minutes BETWEEN 1 AND 1440),
            granted_by TEXT,
            created_ms INTEGER NOT NULL,
            granted_ms INTEGER,
            last_used_ms INTEGER,
            expires_ms INTEGER,
            ended_ms INTEGER,
            end_reason TEXT,
            commands INTEGER NOT NULL DEFAULT 0,
            info_json TEXT,
            cleaned_ms INTEGER
         ) STRICT;
         CREATE UNIQUE INDEX IF NOT EXISTS compute_sessions_one_active
            ON compute_sessions(workspace_id,host_id) WHERE status='active';
         CREATE UNIQUE INDEX IF NOT EXISTS compute_sessions_one_request
            ON compute_sessions(workspace_id,host_id) WHERE status='requested';
         PRAGMA user_version=63;",
    )?;
    Ok(())
}

const HOST_SELECT: &str = "SELECT workspace_id,id,name,host,port,username,identity_file_env,host_key,workdir,max_minutes,idle_minutes,enabled,created_ms,updated_ms FROM compute_hosts";
const SESSION_SELECT: &str = "SELECT id,workspace_id,host_id,status,requested_by,reason,minutes,granted_by,created_ms,granted_ms,last_used_ms,expires_ms,ended_ms,end_reason,commands,info_json,cleaned_ms FROM compute_sessions";

fn host_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Host> {
    let identity_file_env: String = row.get(6)?;
    let host_key: Option<String> = row.get(7)?;
    Ok(Host {
        workspace_id: row.get(0)?,
        id: row.get(1)?,
        name: row.get(2)?,
        host: row.get(3)?,
        port: row.get(4)?,
        username: row.get(5)?,
        identity_status: identity_status(&identity_file_env),
        identity_file_env,
        host_key_fingerprint: host_key.as_deref().and_then(fingerprint),
        host_key,
        workdir: row.get(8)?,
        max_minutes: row.get(9)?,
        idle_minutes: row.get(10)?,
        enabled: row.get::<_, i64>(11)? != 0,
        created_ms: row.get(12)?,
        updated_ms: row.get(13)?,
    })
}

fn session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    let info: Option<String> = row.get(15)?;
    Ok(Session {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        host_id: row.get(2)?,
        status: row.get(3)?,
        requested_by: row.get(4)?,
        reason: row.get(5)?,
        minutes: row.get(6)?,
        granted_by: row.get(7)?,
        created_ms: row.get(8)?,
        granted_ms: row.get(9)?,
        last_used_ms: row.get(10)?,
        expires_ms: row.get(11)?,
        ended_ms: row.get(12)?,
        end_reason: row.get(13)?,
        commands: row.get(14)?,
        info: info.and_then(|text| serde_json::from_str(&text).ok()),
        cleaned_ms: row.get(16)?,
    })
}

fn clip(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

impl SqliteStore {
    pub fn save_compute_host(
        &mut self,
        workspace_id: &str,
        mut draft: HostDraft,
        now: i64,
    ) -> Result<Host> {
        draft.validate()?;
        let tx = self.write()?;
        // A new key or address is a different machine: a live session does not carry over.
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM compute_sessions s JOIN compute_hosts h
                 ON h.workspace_id=s.workspace_id AND h.id=s.host_id
               WHERE s.workspace_id=?1 AND s.host_id=?2 AND s.status='active'
                 AND (h.host<>?3 OR h.port<>?4 OR h.username<>?5 OR h.host_key IS NOT ?6 OR h.workdir<>?7))",
            params![workspace_id, draft.id, draft.host, draft.port.unwrap_or(22), draft.username, draft.host_key, draft.workdir],
            |row| row.get(0),
        )?;
        if live {
            return Err(Error::Conflict(
                "stop the host's active session before changing where it points".into(),
            ));
        }
        tx.execute(
            "INSERT INTO compute_hosts(workspace_id,id,name,host,port,username,identity_file_env,host_key,workdir,max_minutes,idle_minutes,enabled,created_ms,updated_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13)
             ON CONFLICT(workspace_id,id) DO UPDATE SET name=excluded.name,host=excluded.host,port=excluded.port,
               username=excluded.username,identity_file_env=excluded.identity_file_env,host_key=excluded.host_key,
               workdir=excluded.workdir,max_minutes=excluded.max_minutes,idle_minutes=excluded.idle_minutes,
               enabled=excluded.enabled,updated_ms=excluded.updated_ms",
            params![
                workspace_id, draft.id, draft.name, draft.host, draft.port.unwrap_or(22), draft.username,
                draft.identity_file_env, draft.host_key, draft.workdir,
                draft.max_minutes.unwrap_or(DEFAULT_MINUTES), draft.idle_minutes.unwrap_or(DEFAULT_IDLE_MINUTES),
                draft.enabled.unwrap_or(true), now
            ],
        )?;
        let host = tx.query_row(
            &format!("{HOST_SELECT} WHERE workspace_id=?1 AND id=?2"),
            params![workspace_id, draft.id],
            host_row,
        )?;
        tx.commit()?;
        Ok(host)
    }

    pub fn compute_hosts(&self, workspace_id: &str) -> Result<Vec<Host>> {
        let mut statement = self
            .connection
            .prepare(&format!("{HOST_SELECT} WHERE workspace_id=?1 ORDER BY id"))?;
        let rows = statement
            .query_map([workspace_id], host_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    pub fn compute_host(&self, workspace_id: &str, id: &str) -> Result<Host> {
        self.connection
            .query_row(
                &format!("{HOST_SELECT} WHERE workspace_id=?1 AND id=?2"),
                params![workspace_id, id],
                host_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn delete_compute_host(&mut self, workspace_id: &str, id: &str) -> Result<bool> {
        let tx = self.write()?;
        let live: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2 AND status='active')",
            params![workspace_id, id],
            |row| row.get(0),
        )?;
        if live {
            return Err(Error::Conflict(
                "stop the host's active session first".into(),
            ));
        }
        tx.execute(
            "UPDATE compute_sessions SET status='denied',ended_ms=created_ms,end_reason='host removed'
             WHERE workspace_id=?1 AND host_id=?2 AND status='requested'",
            params![workspace_id, id],
        )?;
        let removed = tx.execute(
            "DELETE FROM compute_hosts WHERE workspace_id=?1 AND id=?2",
            params![workspace_id, id],
        )? > 0;
        tx.commit()?;
        Ok(removed)
    }

    pub fn compute_session(&self, id: i64) -> Result<Session> {
        self.connection
            .query_row(&format!("{SESSION_SELECT} WHERE id=?1"), [id], session_row)
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn compute_sessions(&self, workspace_id: &str, limit: u32) -> Result<Vec<Session>> {
        let mut statement = self.connection.prepare(&format!(
            "{SESSION_SELECT} WHERE workspace_id=?1 ORDER BY id DESC LIMIT ?2"
        ))?;
        let rows = statement
            .query_map(params![workspace_id, limit.min(200)], session_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// An agent asks for a session. It gets the live or pending one if there
    /// is one, and otherwise leaves a request for a person to answer.
    pub fn request_compute_session(
        &mut self,
        workspace_id: &str,
        host_id: &str,
        requested_by: &str,
        reason: &str,
        minutes: Option<u32>,
        now: i64,
    ) -> Result<Session> {
        let host = self.compute_host(workspace_id, host_id)?;
        if !host.enabled {
            return Err(invalid("this compute host is disabled"));
        }
        let tx = self.write()?;
        let open: Option<i64> = tx
            .query_row(
                "SELECT id FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2
                   AND status IN ('active','requested') ORDER BY status LIMIT 1",
                params![workspace_id, host_id],
                |row| row.get(0),
            )
            .optional()?;
        let id = match open {
            Some(id) => id,
            None => {
                tx.execute(
                    "INSERT INTO compute_sessions(workspace_id,host_id,status,requested_by,reason,minutes,created_ms)
                     VALUES(?1,?2,'requested',?3,?4,?5,?6)",
                    params![
                        workspace_id, host_id, clip(requested_by, 96), clip(reason, 400),
                        minutes.unwrap_or(host.max_minutes).clamp(1, host.max_minutes), now
                    ],
                )?;
                tx.last_insert_rowid()
            }
        };
        let session = tx.query_row(&format!("{SESSION_SELECT} WHERE id=?1"), [id], session_row)?;
        tx.commit()?;
        Ok(session)
    }

    /// A person opens a session on a host, answering a request if one waits.
    pub fn grant_compute_session(
        &mut self,
        workspace_id: &str,
        host_id: &str,
        minutes: Option<u32>,
        granted_by: &str,
        now: i64,
    ) -> Result<Session> {
        let host = self.compute_host(workspace_id, host_id)?;
        if !host.enabled {
            return Err(invalid("this compute host is disabled"));
        }
        if host.host_key.is_none() {
            return Err(invalid(
                "pin the host's public key first: scan it, compare the fingerprint with the machine's, then save it",
            ));
        }
        let tx = self.write()?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2 AND status='active')",
            params![workspace_id, host_id],
            |row| row.get(0),
        )?;
        if active {
            return Err(Error::Conflict(
                "this host already has an active session".into(),
            ));
        }
        let waiting: Option<(i64, u32)> = tx
            .query_row(
                "SELECT id,minutes FROM compute_sessions WHERE workspace_id=?1 AND host_id=?2 AND status='requested'",
                params![workspace_id, host_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let length = minutes
            .or(waiting.map(|(_, asked)| asked))
            .unwrap_or(host.max_minutes)
            .clamp(1, host.max_minutes);
        let expires = now + i64::from(length) * 60_000;
        let id = match waiting {
            Some((id, _)) => {
                tx.execute(
                    "UPDATE compute_sessions SET status='active',minutes=?2,granted_by=?3,granted_ms=?4,
                       last_used_ms=?4,expires_ms=?5 WHERE id=?1",
                    params![id, length, granted_by, now, expires],
                )?;
                id
            }
            None => {
                tx.execute(
                    "INSERT INTO compute_sessions(workspace_id,host_id,status,requested_by,minutes,granted_by,created_ms,granted_ms,last_used_ms,expires_ms)
                     VALUES(?1,?2,'active',?3,?4,?3,?5,?5,?5,?6)",
                    params![workspace_id, host_id, granted_by, length, now, expires],
                )?;
                tx.last_insert_rowid()
            }
        };
        let session = tx.query_row(&format!("{SESSION_SELECT} WHERE id=?1"), [id], session_row)?;
        tx.commit()?;
        Ok(session)
    }

    pub fn deny_compute_session(&mut self, id: i64, by: &str, now: i64) -> Result<Session> {
        let changed = self.connection.execute(
            "UPDATE compute_sessions SET status='denied',granted_by=?2,ended_ms=?3,end_reason='denied'
             WHERE id=?1 AND status='requested'",
            params![id, by, now],
        )?;
        if changed == 0 {
            self.compute_session(id)?;
            return Err(Error::Conflict(
                "only a waiting request can be denied".into(),
            ));
        }
        self.compute_session(id)
    }

    /// Ends an active session. `None` when it was not active any more.
    pub fn end_compute_session(
        &mut self,
        id: i64,
        reason: &str,
        now: i64,
    ) -> Result<Option<Session>> {
        let changed = self.connection.execute(
            "UPDATE compute_sessions SET status='ended',ended_ms=?2,end_reason=?3 WHERE id=?1 AND status='active'",
            params![id, now, clip(reason, 80)],
        )?;
        Ok(if changed > 0 {
            Some(self.compute_session(id)?)
        } else {
            None
        })
    }

    /// The live session of a host, for one more command. Refused when no
    /// person opened one, or when its time or idle allowance ran out.
    pub fn use_compute_session(
        &mut self,
        workspace_id: &str,
        host_id: &str,
        now: i64,
    ) -> Result<(Session, Host)> {
        let host = self.compute_host(workspace_id, host_id)?;
        let tx = self.write()?;
        let found: Option<(i64, i64, i64)> = tx
            .query_row(
                "SELECT id,expires_ms,last_used_ms FROM compute_sessions
                 WHERE workspace_id=?1 AND host_id=?2 AND status='active'",
                params![workspace_id, host_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let live = found.filter(|(_, expires, used)| {
            host.enabled && now < *expires && now < used + i64::from(host.idle_minutes) * 60_000
        });
        let Some((id, _, _)) = live else {
            return Err(Error::Invalid(format!(
                "no active compute session on `{host_id}`: a person starts one in the Studio (Integrations > Compute hosts); `compute_request` asks for it"
            )));
        };
        tx.execute(
            "UPDATE compute_sessions SET last_used_ms=?2,commands=commands+1 WHERE id=?1",
            params![id, now],
        )?;
        let session = tx.query_row(&format!("{SESSION_SELECT} WHERE id=?1"), [id], session_row)?;
        tx.commit()?;
        Ok((session, host))
    }

    /// Records that the host confirmed an ended session left nothing running.
    pub fn mark_compute_session_cleaned(&mut self, id: i64, now: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE compute_sessions SET cleaned_ms=?2 WHERE id=?1 AND status='ended' AND cleaned_ms IS NULL",
            params![id, now],
        )?;
        Ok(())
    }

    /// Ended sessions whose host has not confirmed the stop of their jobs yet:
    /// the server went down mid-cleanup, or the host could not be reached.
    /// They are retried for `CLEANUP_RETRY_MS` and then left to a person.
    pub fn uncleaned_compute_sessions(&self, now: i64) -> Result<Vec<(Session, Host)>> {
        let mut statement = self.connection.prepare(&format!(
            "{SESSION_SELECT} WHERE status='ended' AND cleaned_ms IS NULL AND granted_ms IS NOT NULL
               AND ended_ms>?1 ORDER BY id LIMIT 5"
        ))?;
        let sessions: Vec<Session> = statement
            .query_map([now - CLEANUP_RETRY_MS], session_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(sessions
            .into_iter()
            .filter_map(|session| {
                let host = self
                    .compute_host(&session.workspace_id, &session.host_id)
                    .ok()?;
                Some((session, host))
            })
            .collect())
    }

    /// Marks a session as used now: a long command does not count as idleness.
    pub fn touch_compute_session(&mut self, id: i64, now: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE compute_sessions SET last_used_ms=MAX(last_used_ms,?2) WHERE id=?1 AND status='active'",
            params![id, now],
        )?;
        Ok(())
    }

    /// Active sessions past their time or their idle allowance, with why.
    pub fn due_compute_sessions(&self, now: i64) -> Result<Vec<(Session, Host, &'static str)>> {
        let mut statement = self.connection.prepare(&format!(
            "{SESSION_SELECT} WHERE status='active' ORDER BY id LIMIT 50"
        ))?;
        let sessions: Vec<Session> = statement
            .query_map([], session_row)?
            .collect::<rusqlite::Result<_>>()?;
        let mut due = Vec::new();
        for session in sessions {
            let Ok(host) = self.compute_host(&session.workspace_id, &session.host_id) else {
                continue;
            };
            let idle = session.last_used_ms.unwrap_or(session.created_ms)
                + i64::from(host.idle_minutes) * 60_000;
            let reason = if session.expires_ms.is_some_and(|expires| now >= expires) {
                "time"
            } else if now >= idle {
                "idle"
            } else {
                continue;
            };
            due.push((session, host, reason));
        }
        Ok(due)
    }

    pub fn set_compute_session_info(&mut self, id: i64, info: &Value) -> Result<()> {
        self.connection.execute(
            "UPDATE compute_sessions SET info_json=?2 WHERE id=?1",
            params![id, info.to_string()],
        )?;
        Ok(())
    }
}

/// Where and as whom to connect, with the key file resolved from the environment.
#[derive(Clone, Debug)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub key_path: PathBuf,
    pub host_key: String,
    pub workdir: String,
}

pub fn target(host: &Host) -> Result<Target> {
    let Some(host_key) = host.host_key.clone() else {
        return Err(invalid("this compute host has no pinned host key"));
    };
    let key_path = match std::env::var(&host.identity_file_env) {
        Ok(path) if Path::new(path.trim()).is_file() => PathBuf::from(path.trim()),
        Ok(_) => {
            return Err(Error::Invalid(format!(
                "the file named by {} does not exist on the server",
                host.identity_file_env
            )));
        }
        Err(_) => {
            return Err(Error::Invalid(format!(
                "{} is not set in the server's environment",
                host.identity_file_env
            )));
        }
    };
    Ok(Target {
        host: host.host.clone(),
        port: host.port,
        username: host.username.clone(),
        key_path,
        host_key,
        workdir: host.workdir.clone(),
    })
}

/// One `known_hosts` line that pins the host to its key.
pub fn known_hosts_line(target: &Target) -> String {
    if target.port == 22 {
        format!("{} {}\n", target.host, target.host_key)
    } else {
        format!("[{}]:{} {}\n", target.host, target.port, target.host_key)
    }
}

/// The `ssh` arguments before the remote command: no configuration file, no
/// agent, no password prompt, no forwarding, and only the pinned host key.
pub fn ssh_arguments(target: &Target, known_hosts: &Path) -> Vec<String> {
    let mut arguments: Vec<String> = ["-F", "/dev/null", "-T", "-a", "-x"]
        .map(String::from)
        .to_vec();
    for option in [
        "BatchMode=yes",
        "IdentitiesOnly=yes",
        "IdentityAgent=none",
        "StrictHostKeyChecking=yes",
        "GlobalKnownHostsFile=/dev/null",
        "UpdateHostKeys=no",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "ClearAllForwardings=yes",
        "ConnectTimeout=10",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "LogLevel=ERROR",
    ] {
        arguments.extend(["-o".into(), option.into()]);
    }
    arguments.extend([
        "-o".into(),
        format!("UserKnownHostsFile={}", known_hosts.display()),
    ]);
    arguments.extend(["-i".into(), target.key_path.display().to_string()]);
    arguments.extend(["-p".into(), target.port.to_string()]);
    arguments.extend(["-l".into(), target.username.clone()]);
    arguments.extend(["--".into(), target.host.clone()]);
    arguments
}

/// Quotes text as one word for a POSIX shell.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The folder on the host that belongs to one session.
pub fn session_dir(target: &Target, session_id: i64) -> String {
    format!("{}/s-{session_id}", target.workdir.trim_end_matches('/'))
}

#[derive(Debug)]
pub struct RemoteOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

static CALLS: AtomicU64 = AtomicU64::new(0);

/// A file only this process can write, holding the one host key `ssh` may
/// trust for a call. It lives in a folder of its own, closed to other users:
/// the system's temporary folder is shared, and a name there could be planted.
fn pinned_key_file(target: &Target) -> Result<PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let storage = |error: std::io::Error| Error::Storage(format!("known hosts file: {error}"));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.subsec_nanos());
    let folder = std::env::temp_dir().join(format!(
        "reddington-ssh-{}-{}-{nanos}",
        std::process::id(),
        CALLS.fetch_add(1, Ordering::Relaxed)
    ));
    // `create` fails on a name that exists, link or not; nothing is followed.
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&folder)
        .map_err(storage)?;
    let path = folder.join("known_hosts");
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .and_then(|mut file| file.write_all(known_hosts_line(target).as_bytes()));
    if let Err(error) = written {
        let _ = std::fs::remove_dir_all(&folder);
        return Err(storage(error));
    }
    Ok(path)
}

struct Scratch(Option<PathBuf>);

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Some(folder) = self.0.take() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

/// Why `ssh` itself failed, in words that never repeat its own output: that
/// output can name the private key's path.
fn connection_failure(stderr: &str) -> &'static str {
    let said = |needle: &str| stderr.contains(needle);
    if said("Host key verification failed") || said("REMOTE HOST IDENTIFICATION") {
        "the host's key is not the pinned one: connection refused"
    } else if said("UNPROTECTED PRIVATE KEY") || said("bad permissions") {
        "the private key file must be readable by its owner only (chmod 600)"
    } else if said("Permission denied") {
        "the host did not accept the key for this user"
    } else if said("Could not resolve") {
        "the host's name could not be resolved"
    } else if said("Connection refused") || said("timed out") || said("No route") {
        "the host could not be reached"
    } else {
        "ssh could not connect to the host"
    }
}

/// How much of what `ssh` and the host write to standard error is read.
const MAX_STDERR_READ: u64 = 65_536;

/// Runs one script on the host through `ssh`, feeding it `stdin` if given.
pub async fn remote(
    target: &Target,
    script: &str,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
    max_stdout: usize,
) -> Result<RemoteOutput> {
    let known_hosts = pinned_key_file(target)?;
    // Removed however the call ends, also when the caller goes away mid-call.
    let _folder = Scratch(known_hosts.parent().map(Path::to_path_buf));
    let mut command = tokio::process::Command::new("ssh");
    command
        .args(ssh_arguments(target, &known_hosts))
        // Whatever the user's login shell is, the script is read by `sh`.
        .arg(format!("exec sh -c {}", quote(script)))
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let outcome = async {
        let mut child = command
            .spawn()
            .map_err(|_| invalid("the `ssh` client is not installed on the server"))?;
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // A host that stops reading closes the pipe; the exit status says why.
            let _ = pipe.write_all(&bytes).await;
            let _ = pipe.shutdown().await;
        }
        // Read no more than the call accepts. Everything the host sent used
        // to be held in memory first and measured after, so a host that kept
        // writing could fill the server's memory until the call timed out.
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        let read_stdout = async {
            let mut bytes = Vec::new();
            if let Some(pipe) = stdout.as_mut() {
                let _ = pipe
                    .take(max_stdout as u64 + 1)
                    .read_to_end(&mut bytes)
                    .await;
            }
            if bytes.len() > max_stdout {
                // Ends the call at once; dropping the child stops `ssh`.
                return Err(invalid("the compute host sent more than this call accepts"));
            }
            Ok(bytes)
        };
        let read_stderr = async {
            let mut bytes = Vec::new();
            if let Some(pipe) = stderr.as_mut() {
                let _ = pipe.take(MAX_STDERR_READ).read_to_end(&mut bytes).await;
                // The rest is let through unread, so the host is not held up by it.
                let _ = tokio::io::copy(pipe, &mut tokio::io::sink()).await;
            }
            Ok::<_, Error>(bytes)
        };
        let (stdout, stderr) = tokio::try_join!(read_stdout, read_stderr)?;
        let status = child
            .wait()
            .await
            .map_err(|_| invalid("the `ssh` client stopped unexpectedly"))?;
        Ok::<_, Error>((status, stdout, stderr))
    };
    let result = tokio::time::timeout(timeout, outcome).await;
    let (status, stdout, stderr) =
        result.map_err(|_| invalid("the compute host did not answer in time"))??;
    let stderr = String::from_utf8_lossy(&stderr);
    // 255 is ssh's own failure: no route, refused, wrong host key, key not accepted.
    if status.code() == Some(255) {
        return Err(invalid(connection_failure(&stderr)));
    }
    Ok(RemoteOutput {
        exit_code: status.code(),
        stdout,
        stderr: clip(&stderr, STDERR_TAIL),
    })
}

fn tail(bytes: &[u8], limit: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let skip = text.chars().count().saturating_sub(limit);
    text.chars()
        .skip(skip)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Enters the session's folder, private to the host's user, and defines
/// `alive PID TAG`: whether PID still is the process this session started
/// under TAG. Where the system shows a process's environment the tag is
/// checked, so that a process id the system gave to something else since is
/// neither reported as the job nor signalled.
fn enter(target: &Target, session_id: i64) -> String {
    let dir = quote(&session_dir(target, session_id));
    format!(
        "umask 077 && mkdir -p {dir}/.rdt && cd {dir} && \
         alive() {{ kill -0 \"$1\" 2>/dev/null || return 1; [ -r \"/proc/$1/environ\" ] || return 0; \
         tr '\\0' '\\n' < \"/proc/$1/environ\" | grep -qx \"RDT_JOB=$2\"; }}"
    )
}

/// Runs a command in the session's folder and waits for it.
pub async fn run(target: &Target, session_id: i64, command: &str, timeout_s: u64) -> Result<Value> {
    let seconds = timeout_s.clamp(1, MAX_COMMAND_SECS);
    // Output goes through files on the host, so that only its tail travels.
    // The command is recorded like a job while it runs: ending the session stops it too.
    let script = format!(
        "{} && {{ o=.rdt/f$$; RDT_JOB={session_id}-f$$ timeout -k 2 {seconds} sh -c {} > $o.out 2> $o.err & \
         p=$!; echo $p > $o.pid; wait $p; rc=$?; rm -f $o.pid; \
         tail -c {STDOUT_TAIL} $o.out; tail -c {STDERR_TAIL} $o.err >&2; rm -f $o.out $o.err; exit $rc; }}",
        enter(target, session_id),
        quote(command)
    );
    let output = remote(
        target,
        &script,
        None,
        Duration::from_secs(seconds + 20),
        STDOUT_TAIL * 4,
    )
    .await?;
    Ok(json!({
        "exit_code": output.exit_code,
        "timed_out": output.exit_code == Some(124),
        "stdout": tail(&output.stdout, STDOUT_TAIL),
        "stderr": output.stderr,
    }))
}

pub fn valid_job(job: &str) -> bool {
    job.len() <= 24
        && job
            .strip_prefix('j')
            .is_some_and(|rest| !rest.is_empty() && plain(rest, b""))
}

/// Starts a command that keeps running after the call returns.
pub async fn start_job(
    target: &Target,
    session_id: i64,
    job: &str,
    command: &str,
) -> Result<Value> {
    if !valid_job(job) {
        return Err(invalid("invalid job id"));
    }
    // `setsid` gives the job a process group of its own, so the whole of it can be stopped.
    let script = format!(
        "{} && {{ RDT_JOB={session_id}-{job} setsid nohup sh -c {} > .rdt/{job}.log 2>&1 < /dev/null & \
         echo $! > .rdt/{job}.pid; }} && echo started",
        enter(target, session_id),
        quote(command)
    );
    let output = remote(target, &script, None, Duration::from_secs(30), 4096).await?;
    if output.exit_code != Some(0) {
        return Err(Error::Invalid(format!(
            "the job did not start: {}",
            output.stderr
        )));
    }
    Ok(json!({ "job": job, "state": "running" }))
}

/// The tail of a job's output and whether it still runs.
pub async fn job_logs(target: &Target, session_id: i64, job: &str, lines: u64) -> Result<Value> {
    if !valid_job(job) {
        return Err(invalid("invalid job id"));
    }
    let script = format!(
        "{} && [ -f .rdt/{job}.pid ] && {{ tail -n {} .rdt/{job}.log | tail -c {STDOUT_TAIL}; \
         if alive \"$(cat .rdt/{job}.pid)\" {session_id}-{job}; then printf '\\n__rdt_state=running'; \
         else printf '\\n__rdt_state=finished'; fi; }}",
        enter(target, session_id),
        lines.clamp(1, 500)
    );
    let output = remote(
        target,
        &script,
        None,
        Duration::from_secs(30),
        STDOUT_TAIL * 4,
    )
    .await?;
    if output.exit_code != Some(0) {
        return Err(invalid("no such job in this session"));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (log, state) = text
        .rsplit_once("\n__rdt_state=")
        .unwrap_or((&text, "unknown"));
    Ok(json!({ "job": job, "state": state.trim(), "log": log.trim_end() }))
}

/// Stops everything the session still runs on the host: its jobs, and a
/// command that had not returned yet. Returns how many were running.
pub async fn stop_jobs(target: &Target, session_id: i64) -> Result<u64> {
    let script = format!(
        "[ -d {}/.rdt ] || {{ echo 0; exit 0; }}; {} || exit 1; n=0; live=''; \
         stop() {{ kill -s \"$1\" -- \"-$2\" 2>/dev/null || kill \"-$1\" \"-$2\" 2>/dev/null || kill -s \"$1\" \"$2\" 2>/dev/null; }}; \
         for f in .rdt/*.pid; do [ -f \"$f\" ] || continue; p=$(cat \"$f\"); t=${{f#.rdt/}}; \
         alive \"$p\" \"{session_id}-${{t%.pid}}\" || continue; n=$((n+1)); live=\"$live $p\"; \
         stop TERM \"$p\"; done; \
         [ $n -gt 0 ] && sleep 1; for p in $live; do \
         stop KILL \"$p\"; done; echo $n",
        quote(&session_dir(target, session_id)),
        enter(target, session_id)
    );
    let output = remote(target, &script, None, Duration::from_secs(30), 4096).await?;
    if output.exit_code != Some(0) {
        return Err(invalid("the host did not stop the session's jobs"));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(0))
}

/// Writes a file into the session's folder on the host.
pub async fn push(target: &Target, session_id: i64, path: &str, bytes: Vec<u8>) -> Result<Value> {
    if !valid_remote_path(path, false) {
        return Err(invalid(
            "remote path must be a plain relative path without `..`",
        ));
    }
    if bytes.len() > MAX_TRANSFER {
        return Err(invalid("file is larger than one transfer accepts (64 MiB)"));
    }
    let size = bytes.len();
    let name = quote(path);
    let script = format!(
        "{} && mkdir -p \"$(dirname {name})\" && cat > {name} && wc -c < {name}",
        enter(target, session_id)
    );
    let output = remote(
        target,
        &script,
        Some(bytes),
        Duration::from_secs(MAX_COMMAND_SECS),
        4096,
    )
    .await?;
    let stored: usize = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(usize::MAX);
    if output.exit_code != Some(0) || stored != size {
        return Err(Error::Invalid(format!(
            "the host did not store the file: {}",
            output.stderr
        )));
    }
    Ok(json!({ "remote": path, "bytes": size }))
}

/// Reads a file from the session's folder on the host.
pub async fn pull(target: &Target, session_id: i64, path: &str, max: usize) -> Result<Vec<u8>> {
    if !valid_remote_path(path, false) {
        return Err(invalid(
            "remote path must be a plain relative path without `..`",
        ));
    }
    let limit = max.min(MAX_TRANSFER);
    let name = quote(path);
    let script = format!(
        "{} && [ -f {name} ] && [ \"$(wc -c < {name})\" -le {limit} ] && cat {name}",
        enter(target, session_id)
    );
    let output = remote(
        target,
        &script,
        None,
        Duration::from_secs(MAX_COMMAND_SECS),
        limit,
    )
    .await?;
    if output.exit_code != Some(0) {
        return Err(invalid(
            "no such file in the session's folder, or it is larger than this call accepts",
        ));
    }
    Ok(output.stdout)
}

/// What the machine is: system, processors and, if it has them, GPUs.
pub async fn probe(target: &Target) -> Result<Value> {
    let script = "uname -sm; nproc 2>/dev/null || echo 0; \
        nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null || true";
    let output = remote(target, script, None, Duration::from_secs(30), 16_384).await?;
    Ok(parse_probe(&String::from_utf8_lossy(&output.stdout)))
}

/// Reads the probe's answer: one line for the system, one for the processor
/// count, then one line per GPU as `nvidia-smi` prints them (none without it).
fn parse_probe(text: &str) -> Value {
    let mut lines = text.lines();
    let system = clip(lines.next().unwrap_or(""), 80);
    let processors: u64 = lines
        .next()
        .and_then(|line| line.trim().parse().ok())
        .unwrap_or(0);
    let gpus: Vec<String> = lines
        .map(|line| clip(line, 120))
        .filter(|line| !line.is_empty())
        .take(16)
        .collect();
    json!({ "system": system, "processors": processors, "gpus": gpus })
}

/// The public keys a host offers, each with the fingerprint a person compares
/// with the machine's own before pinning one.
pub async fn scan(host: &str, port: u16) -> Result<Vec<Value>> {
    if !valid_host(host) {
        return Err(invalid("host must be a host name or an IP address"));
    }
    let output = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::process::Command::new("ssh-keyscan")
            .args(["-T", "8", "-p", &port.to_string(), "--", host])
            .env_clear()
            .env("PATH", "/usr/local/bin:/usr/bin:/bin")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| invalid("the host did not answer the key scan"))?
    .map_err(|error| Error::Invalid(format!("could not start ssh-keyscan: {error}")))?;
    let keys: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut parts = line.split_whitespace().skip(1);
            let key = normalize_host_key(&format!("{} {}", parts.next()?, parts.next()?)).ok()?;
            Some(json!({ "fingerprint": fingerprint(&key)?, "host_key": key }))
        })
        .collect();
    if keys.is_empty() {
        return Err(invalid(
            "the host offered no public key: is its SSH server reachable from here?",
        ));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> HostDraft {
        HostDraft {
            id: "gpu-box".into(),
            name: "GPU box".into(),
            host: "10.0.0.7".into(),
            port: Some(2222),
            username: "trainer".into(),
            identity_file_env: "COMPUTE_GPU_KEY_FILE".into(),
            host_key: Some("  ssh-ed25519   AAAAC3NzaC1lZDI1NTE5AAAAIJ  ".into()),
            workdir: "/srv/reddington".into(),
            max_minutes: None,
            idle_minutes: None,
            enabled: None,
        }
    }

    #[test]
    fn a_host_is_plain_names_and_never_a_key() {
        let mut good = draft();
        good.validate().unwrap();
        assert_eq!(
            good.host_key.as_deref(),
            Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ")
        );
        type Change = fn(&mut HostDraft);
        let bad: [(&str, Change); 12] = [
            ("option as host", |d| d.host = "-oProxyCommand=sh".into()),
            ("host with a space", |d| d.host = "a b".into()),
            ("host with a user", |d| d.host = "root@box".into()),
            ("shell in the user", |d| d.username = "a;id".into()),
            ("upper case user", |d| d.username = "Root".into()),
            ("a path where a name goes", |d| {
                d.identity_file_env = "/root/.ssh/id_ed25519".into()
            }),
            ("a key where a name goes", |d| {
                d.identity_file_env = "-----BEGIN OPENSSH PRIVATE KEY-----".into()
            }),
            ("two keys", |d| {
                d.host_key = Some("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ extra".into())
            }),
            ("unknown key type", |d| {
                d.host_key = Some("ssh-dss AAAAB3NzaC1kc3MAAACBAJ".into())
            }),
            ("workdir that climbs", |d| d.workdir = "/srv/../etc".into()),
            ("workdir with a shell", |d| d.workdir = "/srv/$(id)".into()),
            ("port zero", |d| d.port = Some(0)),
        ];
        for (name, change) in bad {
            let mut host = draft();
            change(&mut host);
            assert!(host.validate().is_err(), "{name}");
        }
        for path in ["out/model.bin", "a.txt", "runs/2026-12/log_1.txt"] {
            assert!(valid_remote_path(path, false), "{path}");
        }
        for path in [
            "/etc/passwd",
            "../x",
            "a/../b",
            "-rf",
            "a/-b",
            "a b",
            "a;b",
            "dir/",
            "$(id)",
            "",
        ] {
            assert!(!valid_remote_path(path, false), "{path:?}");
        }
    }

    #[test]
    fn ssh_is_told_to_trust_only_the_pinned_key_and_to_ask_nothing() {
        let target = Target {
            host: "10.0.0.7".into(),
            port: 2222,
            username: "trainer".into(),
            key_path: "/keys/gpu".into(),
            host_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ".into(),
            workdir: "/srv/reddington/".into(),
        };
        assert_eq!(
            known_hosts_line(&target),
            "[10.0.0.7]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ\n"
        );
        let default_port = Target {
            port: 22,
            ..target.clone()
        };
        assert!(known_hosts_line(&default_port).starts_with("10.0.0.7 ssh-ed25519 "));
        let arguments = ssh_arguments(&target, Path::new("/tmp/kh"));
        for option in [
            "BatchMode=yes",
            "IdentitiesOnly=yes",
            "IdentityAgent=none",
            "StrictHostKeyChecking=yes",
            "GlobalKnownHostsFile=/dev/null",
            "UserKnownHostsFile=/tmp/kh",
            "PasswordAuthentication=no",
            "ClearAllForwardings=yes",
        ] {
            assert!(
                arguments.iter().any(|argument| argument == option),
                "{option}"
            );
        }
        assert_eq!(&arguments[..2], ["-F", "/dev/null"]);
        // The host comes after `--`, so it can never be read as an option, and is the last argument.
        assert_eq!(&arguments[arguments.len() - 2..], ["--", "10.0.0.7"]);
        assert_eq!(session_dir(&target, 7), "/srv/reddington/s-7");
    }

    #[test]
    fn a_failed_connection_never_repeats_what_ssh_printed() {
        let noisy = "@ WARNING: UNPROTECTED PRIVATE KEY FILE! @\nPermissions 0644 for '/secret/place/id_ed25519' are too open.";
        let said = connection_failure(noisy);
        assert!(said.contains("chmod 600") && !said.contains("/secret/place"));
        assert!(connection_failure("Host key verification failed.").contains("not the pinned one"));
        assert!(
            connection_failure("trainer@10.0.0.7: Permission denied (publickey).")
                .contains("did not accept")
        );
        assert_eq!(
            connection_failure("something new /secret/place"),
            "ssh could not connect to the host"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_pinned_key_is_written_where_no_other_user_can_reach() {
        use std::os::unix::fs::PermissionsExt;
        let target = Target {
            host: "10.0.0.7".into(),
            port: 22,
            username: "trainer".into(),
            key_path: "/keys/gpu".into(),
            host_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ".into(),
            workdir: "/srv/reddington".into(),
        };
        let (first, second) = (
            pinned_key_file(&target).unwrap(),
            pinned_key_file(&target).unwrap(),
        );
        assert_ne!(first, second);
        for path in [first, second] {
            let folder = path.parent().unwrap();
            assert_eq!(
                folder.metadata().unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                known_hosts_line(&target)
            );
            std::fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn the_probe_reads_processors_and_gpus() {
        let with_gpus = "Linux x86_64\n32\nNVIDIA GeForce RTX 4090, 24564 MiB\nNVIDIA GeForce RTX 4090, 24564 MiB\n";
        assert_eq!(
            parse_probe(with_gpus),
            json!({ "system": "Linux x86_64", "processors": 32,
                    "gpus": ["NVIDIA GeForce RTX 4090, 24564 MiB", "NVIDIA GeForce RTX 4090, 24564 MiB"] })
        );
        assert_eq!(
            parse_probe("Linux aarch64\n4\n"),
            json!({ "system": "Linux aarch64", "processors": 4, "gpus": [] })
        );
        assert_eq!(
            parse_probe(""),
            json!({ "system": "", "processors": 0, "gpus": [] })
        );
    }

    #[test]
    fn quoting_keeps_a_command_one_word() {
        assert_eq!(quote("echo hi"), "'echo hi'");
        assert_eq!(quote("it's"), "'it'\\''s'");
        assert_eq!(quote("$(id); `id` \"x\" \\"), "'$(id); `id` \"x\" \\'");
        assert!(
            valid_job("j1735230000000")
                && !valid_job("j")
                && !valid_job("j1;id")
                && !valid_job("x1")
        );
    }

    #[test]
    fn fingerprints_match_what_ssh_prints() {
        // SHA256 of the bytes "hello" is 2cf24d…; ssh prints it as unpadded base64.
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(base64_decode("aGVsbG8").unwrap(), b"hello");
        assert_eq!(base64_encode(b"hello"), "aGVsbG8");
        assert_eq!(base64_encode(&[0xfb, 0xff]), "+/8");
        assert_eq!(
            fingerprint("ssh-ed25519 aGVsbG8=").unwrap(),
            "SHA256:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ"
        );
        assert!(fingerprint("ssh-ed25519 not*base64").is_none());
    }
}
