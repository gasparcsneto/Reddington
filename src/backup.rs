//! Consistent local snapshots without overwriting the destination.
use crate::model::{Error, Result};
use crate::sqlite::SCHEMA_VERSION;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Serialize)]
pub struct BackupReport {
    pub schema_version: i64,
    pub workflows: u64,
    pub runs: u64,
}

fn io(error: std::io::Error) -> Error {
    Error::Storage(error.to_string())
}

fn read_only(path: &Path) -> Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_secs(3))?;
    Ok(connection)
}

fn check(connection: &Connection) -> Result<BackupReport> {
    let schema_version = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&schema_version) {
        return Err(Error::Invalid(
            "unsupported Reddington database schema".into(),
        ));
    }
    let quick: String = connection.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    let violation = connection
        .query_row("PRAGMA foreign_key_check", [], |r| r.get::<_, String>(0))
        .optional()?;
    if quick != "ok" || violation.is_some() {
        return Err(Error::Storage("database integrity check failed".into()));
    }
    let workflows = connection.query_row("SELECT COUNT(*) FROM workflows", [], |r| r.get(0))?;
    let runs = connection.query_row("SELECT COUNT(*) FROM runs", [], |r| r.get(0))?;
    Ok(BackupReport {
        schema_version,
        workflows,
        runs,
    })
}

pub fn verify(path: &Path) -> Result<BackupReport> {
    check(&read_only(path)?)
}

pub fn create(source: &Path, destination: &Path) -> Result<BackupReport> {
    if destination.symlink_metadata().is_ok() {
        return Err(Error::Conflict("backup destination already exists".into()));
    }
    let connection = read_only(source)?;
    check(&connection)?;
    let parent = destination
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(".reddington-backup-{}-{nonce}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(&temporary).map_err(io)?;
    let outcome = (|| {
        let path = temporary
            .to_str()
            .ok_or_else(|| Error::Invalid("backup path must be UTF-8".into()))?;
        connection.execute("VACUUM INTO ?1", [path])?;
        // This artifact is used directly for managed recovery. Preserve deduplication
        // tombstones while making the snapshot unable to restore sharing authority.
        let mut snapshot =
            Connection::open_with_flags(&temporary, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        let version: i64 = snapshot.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version >= crate::memory_sharing::SHARE_SCHEMA_VERSION {
            snapshot.execute_batch(
                "PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
            )?;
            snapshot.execute("UPDATE memory_shares SET revoked=1 WHERE revoked=0", [])?;
        }
        let mut compact = false;
        if version >= crate::memory_embeddings::SCHEMA_VERSION {
            snapshot.execute_batch("PRAGMA secure_delete=ON;")?;
            // The first VACUUM excludes free pages. Compact again if this snapshot stored models.
            compact = snapshot.execute("DELETE FROM memory_embedding_models", [])? > 0;
            let derived: bool = snapshot.query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_embedding_models)
                     OR EXISTS(SELECT 1 FROM memory_embedding_jobs)",
                [],
                |row| row.get(0),
            )?;
            if derived {
                return Err(Error::Storage("backup contains derived memory data".into()));
            }
        }
        if version >= crate::delegation::SCHEMA_VERSION {
            compact |= crate::delegation::sanitize_backup(
                &mut snapshot,
                i64::try_from(nonce / 1_000_000).unwrap_or(i64::MAX),
            )?;
        }
        if version >= crate::profile_routine_delivery::SCHEMA_VERSION {
            crate::profile_routine_delivery::sanitize_backup(
                &snapshot,
                i64::try_from(nonce / 1_000_000).unwrap_or(i64::MAX),
            )?;
        }
        if version >= crate::workflow_schedule::SCHEMA_VERSION {
            crate::workflow_schedule::pause_backup(
                &snapshot,
                i64::try_from(nonce / 1_000_000).unwrap_or(i64::MAX),
            )?;
        }
        if version >= crate::workflow_webhook::SCHEMA_VERSION {
            compact |= crate::workflow_webhook::sanitize_backup(
                &mut snapshot,
                i64::try_from(nonce / 1_000_000).unwrap_or(i64::MAX),
            )?;
        }
        // Live model text in transit is not part of a backup.
        compact |= crate::run_token_relay::sanitize_backup(&snapshot)?;
        if compact {
            snapshot.execute_batch("VACUUM;")?;
        }
        drop(snapshot);
        let report = verify(&temporary)?;
        File::open(&temporary)
            .and_then(|file| file.sync_all())
            .map_err(io)?;
        fs::hard_link(&temporary, destination).map_err(io)?;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(io)?;
        Ok(report)
    })();
    let cleanup = fs::remove_file(&temporary);
    match outcome {
        Ok(report) => {
            cleanup.map_err(io)?;
            Ok(report)
        }
        Err(error) => Err(error),
    }
}
