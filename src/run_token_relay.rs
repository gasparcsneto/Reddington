//! Carries streamed model text from a separate `reddington worker` process to
//! the server that relays it to the canvas and chat.
//!
//! The two processes share only the SQLite file, so the worker appends short
//! batches of text here and the server reads them in order. Rows are a
//! transient relay, not a record: the step's final output is stored as before,
//! and rows are deleted a few minutes after they are written.
use crate::model::Result;
use crate::sqlite::SqliteStore;
use rusqlite::{Transaction, params};

pub(crate) const SCHEMA_VERSION: i64 = 59;
const _: () = assert!(SCHEMA_VERSION > crate::studio_packages::SCHEMA_VERSION);

/// How long a relayed row is kept. A server reads rows within a second.
pub const RETAIN_MS: i64 = 5 * 60 * 1000;
/// The largest text one row carries; longer text is split across rows.
pub const MAX_CHUNK_BYTES: usize = 8 * 1024;

pub const KIND_BEGIN: &str = "begin";
pub const KIND_DELTA: &str = "delta";
pub const KIND_DONE: &str = "done";
pub const KIND_ABANDON: &str = "abandon";

/// One relayed event of a run's node. `text` is empty unless `kind` is `delta`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub run_id: i64,
    pub node_id: String,
    pub kind: &'static str,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredChunk {
    pub id: i64,
    pub run_id: i64,
    pub node_id: String,
    pub kind: String,
    pub text: String,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_token_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('begin','delta','done','abandon')),
            text TEXT NOT NULL,
            created_ms INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS run_token_chunks_created ON run_token_chunks(created_ms);
        PRAGMA user_version=59;",
    )?;
    Ok(())
}

/// Joins neighbouring text of the same node into one row, keeping the order
/// of everything else, and splits text longer than a row holds.
pub fn coalesce(chunks: Vec<Chunk>) -> Vec<Chunk> {
    let mut joined: Vec<Chunk> = Vec::with_capacity(chunks.len());
    for chunk in chunks {
        if chunk.kind == KIND_DELTA
            && let Some(last) = joined.last_mut()
            && last.kind == KIND_DELTA
            && last.run_id == chunk.run_id
            && last.node_id == chunk.node_id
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

impl SqliteStore {
    /// Appends relayed events in order and forgets rows past their keep time.
    pub fn append_run_token_chunks(&mut self, chunks: &[Chunk], now: i64) -> Result<()> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "DELETE FROM run_token_chunks WHERE created_ms < ?1",
            [now - RETAIN_MS],
        )?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO run_token_chunks(run_id, node_id, kind, text, created_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for chunk in chunks {
                insert.execute(params![
                    chunk.run_id,
                    chunk.node_id,
                    chunk.kind,
                    chunk.text,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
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
            "SELECT id, run_id, node_id, kind, text FROM run_token_chunks WHERE id > ?1 ORDER BY id LIMIT ?2",
        )?;
        let rows = statement.query_map(params![after, limit as i64], |row| {
            Ok(StoredChunk {
                id: row.get(0)?,
                run_id: row.get(1)?,
                node_id: row.get(2)?,
                kind: row.get(3)?,
                text: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delta(run_id: i64, node: &str, text: &str) -> Chunk {
        Chunk {
            run_id,
            node_id: node.into(),
            kind: KIND_DELTA,
            text: text.into(),
        }
    }

    fn mark(run_id: i64, node: &str, kind: &'static str) -> Chunk {
        Chunk {
            run_id,
            node_id: node.into(),
            kind,
            text: String::new(),
        }
    }

    #[test]
    fn neighbouring_text_of_one_node_is_joined_and_order_is_kept() {
        let joined = coalesce(vec![
            mark(1, "ask", KIND_BEGIN),
            delta(1, "ask", "Hel"),
            delta(1, "ask", "lo"),
            delta(2, "ask", "other run"),
            delta(1, "ask", "!"),
            mark(1, "ask", KIND_DONE),
            delta(1, "next", "x"),
        ]);
        let shape: Vec<_> = joined
            .iter()
            .map(|chunk| {
                (
                    chunk.run_id,
                    chunk.node_id.as_str(),
                    chunk.kind,
                    chunk.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (1, "ask", KIND_BEGIN, ""),
                (1, "ask", KIND_DELTA, "Hello"),
                (2, "ask", KIND_DELTA, "other run"),
                (1, "ask", KIND_DELTA, "!"),
                (1, "ask", KIND_DONE, ""),
                (1, "next", KIND_DELTA, "x"),
            ]
        );
    }

    #[test]
    fn long_text_is_split_on_character_boundaries_without_loss() {
        let text = "é".repeat(MAX_CHUNK_BYTES);
        let pieces = coalesce(vec![delta(7, "ask", &text)]);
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

    #[test]
    fn rows_are_read_in_order_after_a_cursor_and_old_rows_are_forgotten() {
        let directory =
            std::env::temp_dir().join(format!("reddington-relay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let mut store = SqliteStore::open(directory.join("relay.sqlite")).unwrap();
        assert_eq!(store.latest_run_token_chunk_id().unwrap(), 0);
        store
            .append_run_token_chunks(&[mark(3, "ask", KIND_BEGIN), delta(3, "ask", "Hi")], 1_000)
            .unwrap();
        let first = store.run_token_chunks_after(0, 10).unwrap();
        assert_eq!(first.len(), 2);
        assert_eq!(
            (first[0].kind.as_str(), first[1].text.as_str()),
            ("begin", "Hi")
        );
        let cursor = store.latest_run_token_chunk_id().unwrap();
        assert_eq!(cursor, first[1].id);
        assert!(store.run_token_chunks_after(cursor, 10).unwrap().is_empty());
        assert_eq!(store.run_token_chunks_after(0, 1).unwrap().len(), 1);
        // A later write drops what is past its keep time and keeps ids increasing.
        store
            .append_run_token_chunks(&[mark(3, "ask", KIND_DONE)], 1_000 + RETAIN_MS + 1)
            .unwrap();
        let rest = store.run_token_chunks_after(0, 10).unwrap();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].kind, "done");
        assert!(rest[0].id > cursor);
        drop(store);
        let _ = std::fs::remove_dir_all(&directory);
    }
}
