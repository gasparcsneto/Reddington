//! Worker registry for the SQLite execution queue. Claims were already
//! atomic (one immediate transaction per claim); this adds heartbeats so a
//! crashed worker's steps are released without waiting out a long lease, plus
//! the concurrency numbers shown in `/api/system/health`.
use crate::model::{Result, valid_id};
use crate::sqlite::SqliteStore;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How often a running worker reports in.
pub const HEARTBEAT_MS: i64 = 3_000;
/// A registered worker silent for this long is treated as dead.
pub const DEAD_AFTER_MS: i64 = 15_000;
pub const MAX_WORKERS: usize = 16;
const KEEP_STOPPED_MS: i64 = 3_600_000;

static CONFIGURED: AtomicUsize = AtomicUsize::new(0);

/// Records how many local workers this process runs (0 = external worker).
pub fn set_configured(count: usize) {
    CONFIGURED.store(count, Ordering::Relaxed);
}

/// How many workers this process runs itself; 0 when a separate worker process does the work.
pub fn configured() -> usize {
    CONFIGURED.load(Ordering::Relaxed)
}

/// Parses `REDDINGTON_WORKERS`: unset means one worker, otherwise 1..=16.
pub fn parse_worker_count(value: Option<&str>) -> std::result::Result<usize, String> {
    match value.map(str::trim) {
        None | Some("") => Ok(1),
        Some(text) => text
            .parse::<usize>()
            .ok()
            .filter(|count| (1..=MAX_WORKERS).contains(count))
            .ok_or_else(|| format!("REDDINGTON_WORKERS must be a number from 1 to {MAX_WORKERS}")),
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS queue_workers (
            worker_id TEXT PRIMARY KEY,
            started_ms INTEGER NOT NULL,
            heartbeat_ms INTEGER NOT NULL,
            stopped INTEGER NOT NULL DEFAULT 0 CHECK(stopped IN (0,1)),
            claimed INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS queue_metrics (
            key TEXT PRIMARY KEY,
            value INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

pub(crate) fn bump(tx: &Transaction<'_>, key: &str, by: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO queue_metrics(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=value+excluded.value",
        params![key, by],
    )?;
    Ok(())
}

/// Counts a lease that was taken back from a worker (expired or dead).
pub(crate) fn record_recovery(tx: &Transaction<'_>) -> Result<()> {
    bump(tx, "lease_recoveries", 1)
}

/// Called inside the claim transaction once a step has been leased.
pub(crate) fn record_claim(tx: &Transaction<'_>, worker: &str, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE queue_workers SET heartbeat_ms=MAX(heartbeat_ms,?2),claimed=claimed+1
         WHERE worker_id=?1 AND stopped=0",
        params![worker, now],
    )?;
    bump(tx, "claims", 1)?;
    let leased: i64 = tx.query_row(
        "SELECT COUNT(*) FROM steps WHERE state='leased'",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO queue_metrics(key,value) VALUES('peak_concurrency',?1)
         ON CONFLICT(key) DO UPDATE SET value=MAX(value,excluded.value)",
        [leased],
    )?;
    Ok(())
}

/// SQL condition (over `steps`) matching leases held by a registered worker
/// whose heartbeat is older than `?2`. Unregistered workers are never matched.
pub(crate) const DEAD_WORKER_LEASE: &str = "EXISTS(SELECT 1 FROM queue_workers AS w
    WHERE w.worker_id=steps.worker AND (w.stopped=1 OR w.heartbeat_ms<=?2))";

impl SqliteStore {
    /// Registers a worker or refreshes its heartbeat.
    pub fn worker_heartbeat(&mut self, worker: &str, now: i64) -> Result<()> {
        if !valid_id(worker) {
            return Err(crate::model::Error::Invalid("invalid worker id".into()));
        }
        self.connection.execute(
            "INSERT INTO queue_workers(worker_id,started_ms,heartbeat_ms) VALUES(?1,?2,?2)
             ON CONFLICT(worker_id) DO UPDATE SET heartbeat_ms=MAX(heartbeat_ms,excluded.heartbeat_ms),stopped=0",
            params![worker, now],
        )?;
        Ok(())
    }

    /// Marks a worker as stopped so its leases are released on the next claim.
    pub fn worker_stopped(&mut self, worker: &str, now: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE queue_workers SET stopped=1,heartbeat_ms=MAX(heartbeat_ms,?2) WHERE worker_id=?1",
            params![worker, now],
        )?;
        self.connection.execute(
            "DELETE FROM queue_workers WHERE heartbeat_ms<=?1
             AND NOT EXISTS(SELECT 1 FROM steps WHERE steps.worker=queue_workers.worker_id AND steps.state='leased')",
            [now - KEEP_STOPPED_MS],
        )?;
        Ok(())
    }

    /// Queue and worker numbers for the system health dashboard.
    pub fn queue_health(&self, now: i64) -> Result<Value> {
        let count = |sql: &str| -> Result<i64> {
            Ok(self.connection.query_row(sql, [], |row| row.get(0))?)
        };
        let metric = |key: &str| -> Result<i64> {
            Ok(self.connection.query_row(
                "SELECT COALESCE((SELECT value FROM queue_metrics WHERE key=?1),0)",
                [key],
                |row| row.get(0),
            )?)
        };
        let mut statement = self.connection.prepare(
            "SELECT w.worker_id,w.started_ms,w.heartbeat_ms,w.stopped,w.claimed,
                    (SELECT COUNT(*) FROM steps WHERE steps.worker=w.worker_id AND steps.state='leased')
             FROM queue_workers AS w ORDER BY w.started_ms,w.worker_id",
        )?;
        let workers = statement
            .query_map([], |row| {
                let heartbeat: i64 = row.get(2)?;
                let stopped: i64 = row.get(3)?;
                let leased: i64 = row.get(5)?;
                let alive = stopped == 0 && now - heartbeat < DEAD_AFTER_MS;
                Ok(json!({
                    "worker_id": row.get::<_, String>(0)?,
                    "started_at": row.get::<_, i64>(1)?,
                    "heartbeat_age_ms": (now - heartbeat).max(0),
                    "alive": alive,
                    "state": if !alive { "dead" } else if leased > 0 { "busy" } else { "idle" },
                    "leased_steps": leased,
                    "claimed": row.get::<_, i64>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let alive = workers
            .iter()
            .filter(|worker| worker["alive"] == json!(true))
            .count();
        let busy = workers
            .iter()
            .filter(|worker| worker["state"] == json!("busy"))
            .count();
        Ok(json!({
            "workers_configured": CONFIGURED.load(Ordering::Relaxed),
            "workers_alive": alive,
            "workers_busy": busy,
            "ready_steps": count("SELECT COUNT(*) FROM steps WHERE state='ready'")?,
            "leased_steps": count("SELECT COUNT(*) FROM steps WHERE state='leased'")?,
            "sleeping_steps": count("SELECT COUNT(*) FROM steps WHERE state='sleeping'")?,
            "open_runs": count("SELECT COUNT(*) FROM runs WHERE state IN ('queued','running','waiting_human')")?,
            "claims": metric("claims")?,
            "lease_recoveries": metric("lease_recoveries")?,
            "peak_concurrency": metric("peak_concurrency")?,
            "heartbeat_ms": HEARTBEAT_MS,
            "dead_after_ms": DEAD_AFTER_MS,
            "workers": workers,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_count_is_bounded() {
        assert_eq!(parse_worker_count(None), Ok(1));
        assert_eq!(parse_worker_count(Some("")), Ok(1));
        assert_eq!(parse_worker_count(Some(" 4 ")), Ok(4));
        assert_eq!(parse_worker_count(Some("16")), Ok(16));
        for bad in ["0", "17", "-1", "many", "1.5"] {
            assert!(parse_worker_count(Some(bad)).is_err(), "{bad}");
        }
    }
}
