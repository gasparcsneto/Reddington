//! Carries streamed model text from a separate `reddington worker` process to
//! the server that relays it to the canvas and chat.
//!
//! The two processes share only the SQLite file, so the worker appends short
//! batches of text here and the server reads them in order. Rows are a
//! transient relay, not a record: the step's final output is stored as before.
//!
//! Every row names the attempt it belongs to: the step's `epoch`, the fencing
//! token the queue raises each time the step is claimed. A row is stored only
//! if, in the same transaction, that attempt is still the step's latest one,
//! so a worker that lost its lease cannot write into the attempt that
//! replaced it. Readers fence by epoch again, for rows that were valid when
//! written and were overtaken before they were read.
use crate::model::Result;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};

pub(crate) const SCHEMA_VERSION: i64 = 60;
const _: () = assert!(SCHEMA_VERSION > crate::studio_packages::SCHEMA_VERSION);

/// The largest text one row carries; longer text is split across rows.
pub const MAX_CHUNK_BYTES: usize = 8 * 1024;

pub const KIND_BEGIN: &str = "begin";
pub const KIND_DELTA: &str = "delta";
pub const KIND_DONE: &str = "done";
pub const KIND_ABANDON: &str = "abandon";
/// Some text of this attempt was dropped on the way; the live preview is incomplete.
pub const KIND_GAP: &str = "gap";

/// One relayed event of one attempt of a run's node. `text` is empty unless
/// `kind` is `delta`; for `gap` it holds the number of bytes dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub run_id: i64,
    pub node_id: String,
    /// The step's fencing token for this attempt.
    pub epoch: i64,
    pub kind: &'static str,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredChunk {
    pub id: i64,
    pub run_id: i64,
    pub node_id: String,
    pub epoch: i64,
    pub kind: String,
    pub text: String,
}

/// What became of the rows of one relay write.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Appended {
    pub stored: usize,
    /// Rows refused because their attempt is no longer the step's latest.
    pub stale: usize,
    /// Bytes of text refused because the relay already holds its limit.
    pub dropped_bytes: usize,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    // Version 59 stored rows without their attempt. They are a few seconds of
    // live preview at most, so the table is simply rebuilt.
    let fenced: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('run_token_chunks') WHERE name='epoch')",
        [],
        |row| row.get(0),
    )?;
    if !fenced {
        tx.execute_batch("DROP TABLE IF EXISTS run_token_chunks;")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_token_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            epoch INTEGER NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('begin','delta','done','abandon','gap')),
            text TEXT NOT NULL,
            created_ms INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS run_token_chunks_created ON run_token_chunks(created_ms);
        CREATE INDEX IF NOT EXISTS run_token_chunks_run ON run_token_chunks(run_id, node_id, epoch);
        PRAGMA user_version=60;",
    )?;
    Ok(())
}

/// Node kinds whose attempts stream model text.
pub fn streams(kind: crate::model::NodeKind) -> bool {
    use crate::model::NodeKind::{Agent, Compare, Crew, Llm, Loop, Router};
    matches!(kind, Llm | Agent | Crew | Router | Compare | Loop)
}

/// Stores an attempt's `begin` in the transaction that claims the step. The
/// announcement is therefore atomic with the attempt itself: a server never
/// sees a claimed streaming step of a worker process without knowing that
/// its text, or its end marker, is still to come.
pub(crate) fn announce(
    tx: &Transaction<'_>,
    run_id: i64,
    node_id: &str,
    epoch: i64,
    now: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO run_token_chunks(run_id, node_id, epoch, kind, text, created_ms)
         VALUES (?1, ?2, ?3, 'begin', '', ?4)",
        params![run_id, node_id, epoch, now],
    )?;
    Ok(())
}

/// Joins neighbouring text of the same attempt into one row, keeping the
/// order of everything else, and splits text longer than a row holds.
pub fn coalesce(chunks: Vec<Chunk>) -> Vec<Chunk> {
    let mut joined: Vec<Chunk> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        if chunk.kind == KIND_DELTA
            && let Some(last) = joined.last_mut()
            && last.kind == KIND_DELTA
            && last.run_id == chunk.run_id
            && last.node_id == chunk.node_id
            && last.epoch == chunk.epoch
            && last.text.len() + chunk.text.len() <= MAX_CHUNK_BYTES
        {
            last.text.push_str(&chunk.text);
            continue;
        }
        if chunk.kind == KIND_DELTA && chunk.text.len() > MAX_CHUNK_BYTES {
            let mut rest = chunk.text.as_str();
            while !rest.is_empty() {
                let mut cut = rest.len().min(MAX_CHUNK_BYTES);
                while !rest.is_char_boundary(cut) {
                    cut -= 1;
                }
                joined.push(Chunk {
                    text: rest[..cut].to_owned(),
                    node_id: chunk.node_id.clone(),
                    ..chunk
                });
                rest = &rest[cut..];
            }
            continue;
        }
        joined.push(chunk);
    }
    joined
}

/// Deletes the copy of the relay that a backup snapshot carried along.
pub(crate) fn sanitize_backup(snapshot: &Connection) -> Result<bool> {
    let present: bool = snapshot.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='run_token_chunks')",
        [],
        |row| row.get(0),
    )?;
    Ok(present && snapshot.execute("DELETE FROM run_token_chunks", [])? > 0)
}

impl SqliteStore {
    /// Makes this store announce streaming attempts as it claims them. A
    /// `reddington worker` process calls it once at start; a server that runs
    /// its own workers never does, and so writes nothing to the relay.
    pub fn announce_streams(&mut self) {
        self.announces_streams = true;
    }

    /// Appends relayed events in order. Each row is stored only if its attempt
    /// is still the step's latest, judged in this same transaction. `begin`
    /// and text also need that attempt to be in good standing: its lease not
    /// expired, and the step not cancelled, dead-lettered or waiting for a
    /// retry. `done`, `abandon` and `gap` need only the epoch, so an attempt
    /// can always say it ended. Text past `max_bytes` of stored relay is
    /// dropped and counted.
    pub fn append_run_token_chunks(
        &mut self,
        chunks: &[Chunk],
        max_bytes: usize,
        now: i64,
    ) -> Result<Appended> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut outcome = Appended::default();
        {
            let mut held: i64 = tx.query_row(
                "SELECT COALESCE(SUM(LENGTH(text)), 0) FROM run_token_chunks",
                [],
                |row| row.get(0),
            )?;
            let mut text_allowed = tx.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM steps WHERE run_id=?1 AND node_id=?2 AND epoch=?3
                 AND state NOT IN ('ready','cancelled','dead_letter')
                 AND NOT (state='leased' AND deadline_ms<=?4))",
            )?;
            let mut marker_allowed = tx.prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM steps WHERE run_id=?1 AND node_id=?2 AND epoch=?3)",
            )?;
            let mut insert = tx.prepare_cached(
                "INSERT INTO run_token_chunks(run_id, node_id, epoch, kind, text, created_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for chunk in chunks {
                let carries_text = matches!(chunk.kind, KIND_BEGIN | KIND_DELTA);
                let allowed: bool = if carries_text {
                    text_allowed.query_row(
                        params![chunk.run_id, chunk.node_id, chunk.epoch, now],
                        |row| row.get(0),
                    )?
                } else {
                    marker_allowed
                        .query_row(params![chunk.run_id, chunk.node_id, chunk.epoch], |row| {
                            row.get(0)
                        })?
                };
                if !allowed {
                    outcome.stale += 1;
                    continue;
                }
                if chunk.kind == KIND_DELTA && held as usize + chunk.text.len() > max_bytes {
                    outcome.dropped_bytes += chunk.text.len();
                    continue;
                }
                insert.execute(params![
                    chunk.run_id,
                    chunk.node_id,
                    chunk.epoch,
                    chunk.kind,
                    chunk.text,
                    now
                ])?;
                held += chunk.text.len() as i64;
                outcome.stored += 1;
            }
        }
        // Counted in the store, so a server shows what its worker processes were refused.
        if outcome.stale > 0 {
            crate::queue_workers::bump(&tx, "relay_rows_refused", outcome.stale as i64)?;
        }
        if outcome.dropped_bytes > 0 {
            crate::queue_workers::bump(&tx, "relay_bytes_dropped", outcome.dropped_bytes as i64)?;
        }
        tx.commit()?;
        Ok(outcome)
    }

    /// The id of the newest relayed row, or 0. A server starts reading after it.
    pub fn latest_run_token_chunk_id(&self) -> Result<i64> {
        Ok(self.connection.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM run_token_chunks",
            [],
            |row| row.get(0),
        )?)
    }

    /// Relayed rows newer than `after`, oldest first.
    pub fn run_token_chunks_after(&self, after: i64, limit: usize) -> Result<Vec<StoredChunk>> {
        let mut statement = self.connection.prepare_cached(
            "SELECT id, run_id, node_id, epoch, kind, text FROM run_token_chunks WHERE id > ?1 ORDER BY id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![after, limit as i64], |row| {
            Ok(StoredChunk {
                id: row.get(0)?,
                run_id: row.get(1)?,
                node_id: row.get(2)?,
                epoch: row.get(3)?,
                kind: row.get(4)?,
                text: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Whether relayed text of `run_id` is still on its way to a reader at
    /// `read_up_to`: a row it has not read yet, or a latest attempt that
    /// announced itself (`begin`) and has not yet said `done` or `abandon`.
    /// An attempt the step has since moved past is never waited for.
    pub fn run_token_relay_pending(&self, run_id: i64, read_up_to: i64) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_token_chunks WHERE run_id=?1 AND id>?2)
                 OR EXISTS(
                    SELECT 1 FROM run_token_chunks AS opened
                    JOIN steps ON steps.run_id=opened.run_id AND steps.node_id=opened.node_id
                              AND steps.epoch=opened.epoch
                    WHERE opened.run_id=?1 AND opened.kind='begin'
                      AND NOT EXISTS(
                        SELECT 1 FROM run_token_chunks AS closed
                        WHERE closed.run_id=opened.run_id AND closed.node_id=opened.node_id
                          AND closed.epoch=opened.epoch AND closed.kind IN ('done','abandon')))",
            params![run_id, read_up_to],
            |row| row.get(0),
        )?)
    }

    /// Deletes relayed rows past their keep time: rows of runs that ended
    /// after `retain_ms`, any row after `open_retain_ms`. Deleted text is
    /// overwritten in the database file and the write-ahead log is emptied
    /// when no reader holds it. Returns the rows deleted.
    ///
    /// This removes the text from the live database files. It does not reach
    /// copies made earlier (backups, file-system snapshots) or blocks the
    /// operating system or the storage device may still hold.
    pub fn purge_run_token_chunks(
        &mut self,
        now: i64,
        retain_ms: i64,
        open_retain_ms: i64,
    ) -> Result<usize> {
        let stale: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_token_chunks WHERE created_ms < ?1)",
            [now - retain_ms],
            |row| row.get(0),
        )?;
        if !stale {
            return Ok(0);
        }
        let previous: i64 = self
            .connection
            .query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
        self.connection.pragma_update(None, "secure_delete", 1)?;
        let deleted = self.connection.execute(
            "DELETE FROM run_token_chunks
             WHERE created_ms < ?2
                OR (created_ms < ?1 AND NOT EXISTS(
                      SELECT 1 FROM runs WHERE runs.id=run_token_chunks.run_id
                        AND runs.state IN ('queued','running','waiting_human')))",
            params![now - retain_ms, now - open_retain_ms],
        );
        self.connection
            .pragma_update(None, "secure_delete", previous)?;
        let deleted = deleted?;
        if deleted > 0 {
            let _ = self.connection.execute(
                "INSERT INTO queue_metrics(key,value) VALUES('relay_rows_purged',?1)
                 ON CONFLICT(key) DO UPDATE SET value=value+excluded.value",
                [deleted as i64],
            );
            // Best effort: a reader in another process can keep the log from being emptied now.
            let _ = self
                .connection
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
        Ok(deleted)
    }

    /// Relay numbers for `/api/system/health`: what the store holds now, and
    /// running totals of what it refused, across every process sharing it.
    pub fn run_token_relay_health(&self) -> Result<serde_json::Value> {
        let (rows, bytes) = self.run_token_relay_size()?;
        let metric = |key: &str| -> Result<i64> {
            Ok(self
                .connection
                .query_row(
                    "SELECT value FROM queue_metrics WHERE key=?1",
                    [key],
                    |row| row.get(0),
                )
                .unwrap_or(0))
        };
        Ok(serde_json::json!({
            "rows": rows,
            "bytes": bytes,
            "rows_refused_stale": metric("relay_rows_refused")?,
            "bytes_dropped_full": metric("relay_bytes_dropped")?,
            "rows_purged": metric("relay_rows_purged")?,
        }))
    }

    /// Rows and bytes of text the relay holds right now.
    pub fn run_token_relay_size(&self) -> Result<(i64, i64)> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(text)), 0) FROM run_token_chunks",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(run_id: i64, node: &str, epoch: i64, text: &str) -> Chunk {
        Chunk {
            run_id,
            node_id: node.into(),
            epoch,
            kind: KIND_DELTA,
            text: text.into(),
        }
    }

    fn mark(run_id: i64, node: &str, epoch: i64, kind: &'static str) -> Chunk {
        Chunk {
            run_id,
            node_id: node.into(),
            epoch,
            kind,
            text: String::new(),
        }
    }

    #[test]
    fn neighbouring_text_of_one_attempt_is_joined_and_order_is_kept() {
        let joined = coalesce(vec![
            mark(1, "ask", 1, KIND_BEGIN),
            delta(1, "ask", 1, "Hel"),
            delta(1, "ask", 1, "lo"),
            delta(2, "ask", 1, "other run"),
            delta(1, "ask", 1, "!"),
            delta(1, "ask", 2, "next attempt"),
            mark(1, "ask", 2, KIND_DONE),
            delta(1, "next", 1, "x"),
        ]);
        let shape: Vec<_> = joined
            .iter()
            .map(|chunk| {
                (
                    chunk.run_id,
                    chunk.node_id.as_str(),
                    chunk.epoch,
                    chunk.kind,
                    chunk.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (1, "ask", 1, KIND_BEGIN, ""),
                (1, "ask", 1, KIND_DELTA, "Hello"),
                (2, "ask", 1, KIND_DELTA, "other run"),
                (1, "ask", 1, KIND_DELTA, "!"),
                (1, "ask", 2, KIND_DELTA, "next attempt"),
                (1, "ask", 2, KIND_DONE, ""),
                (1, "next", 1, KIND_DELTA, "x"),
            ]
        );
    }

    #[test]
    fn long_text_is_split_on_character_boundaries_without_loss() {
        let text = "é".repeat(MAX_CHUNK_BYTES);
        let pieces = coalesce(vec![delta(7, "ask", 1, &text)]);
        assert!(pieces.len() >= 2);
        assert!(
            pieces
                .iter()
                .all(|piece| piece.text.len() <= MAX_CHUNK_BYTES)
        );
        assert_eq!(
            pieces
                .iter()
                .map(|piece| piece.text.as_str())
                .collect::<String>(),
            text
        );
    }
}
