//! Durable receipts for actual streaming ACP attempts, not prompt replays.
//! Message rows own these receipts; they carry no prompt, output, or login token.
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::path::Path;

pub const SCHEMA_VERSION: i64 = 68;

/// Only one Studio HTTP server may recover/control ACP turns in this local
/// database. Independent workers and headless runs do not take this lock.
/// Canonicalize aliases (including symlinks) before naming the sidecar.
/// The lock file stays in place; the operating system releases its lock when
/// the server is gone. Never remove a lock file to take an existing lock.
pub fn lock_studio(database: &Path) -> Result<Option<File>> {
    if database == Path::new(":memory:") {
        return Ok(None);
    }
    let authority =
        |error| Error::Storage(format!("cannot establish Studio turn authority: {error}"));
    let mut path = database.canonicalize().map_err(authority)?.into_os_string();
    path.push(".studio-harness.lock");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options.open(path).map_err(authority)?;
    lock.try_lock().map_err(|_| {
        Error::Conflict(
            "another Studio server owns this database or its turn authority cannot be acquired"
                .into(),
        )
    })?;
    Ok(Some(lock))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Cancelled,
    Failed,
    Stopped,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Receipt {
    pub user_message_id: String,
    pub assistant_message_id: Option<String>,
    pub provider_id: String,
    pub state: String,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_turns(
            user_message_id TEXT PRIMARY KEY REFERENCES chat_messages(id) ON DELETE CASCADE,
            session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
            assistant_message_id TEXT REFERENCES chat_messages(id) ON DELETE SET NULL,
            provider_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('running','completed','cancelled','failed','stopped','interrupted')),
            started_ms INTEGER NOT NULL,
            finished_ms INTEGER CHECK(finished_ms >= started_ms),
            CHECK((state='running')=(finished_ms IS NULL))
         ) STRICT;
         CREATE UNIQUE INDEX IF NOT EXISTS chat_harness_turn_active
            ON chat_harness_turns(session_id) WHERE state='running';
         CREATE INDEX IF NOT EXISTS chat_harness_turn_recent
            ON chat_harness_turns(session_id, started_ms DESC, user_message_id DESC);",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Called in the transaction that inserts the user message. A second active
/// receipt must not silently replace the first, even after a storage failure.
pub(crate) fn begin(
    tx: &Transaction<'_>,
    session: &str,
    user: &str,
    provider: &str,
    now: i64,
) -> Result<()> {
    if !valid_id(provider) {
        return Err(Error::Invalid("invalid ACP provider id".into()));
    }
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_harness_turns WHERE session_id=?1 AND state='running')",
        [session],
        |row| row.get(0),
    )?;
    if active {
        return Err(Error::Conflict("a durable harness turn is still active; restart the server to recover an interrupted turn".into()));
    }
    tx.execute(
        "INSERT INTO chat_harness_turns(user_message_id,session_id,provider_id,state,started_ms)
            VALUES(?1,?2,?3,'running',?4)",
        params![user, session, provider, now],
    )?;
    Ok(())
}

/// Called in the same transaction as the assistant message, if any.
/// The user message identifies the attempt; it cannot settle another turn.
pub(crate) fn finish(
    tx: &Transaction<'_>,
    session: &str,
    user: &str,
    assistant: Option<&str>,
    outcome: Outcome,
    now: i64,
) -> Result<()> {
    if tx.execute(
        "UPDATE chat_harness_turns SET state=?3,assistant_message_id=?4,
              finished_ms=MAX(started_ms,?5)
         WHERE session_id=?1 AND user_message_id=?2 AND state='running'",
        params![session, user, outcome.as_str(), assistant, now],
    )? != 1
    {
        return Err(Error::Conflict(
            "the durable harness turn is no longer active".into(),
        ));
    }
    Ok(())
}

impl SqliteStore {
    pub fn last_harness_turn(&self, session: &str) -> Result<Option<Receipt>> {
        self.chat_session(session)?;
        Ok(self
            .connection
            .query_row(
                "SELECT user_message_id,assistant_message_id,provider_id,state,started_ms,finished_ms
                 FROM chat_harness_turns WHERE session_id=?1
                 ORDER BY started_ms DESC,rowid DESC LIMIT 1",
                [session],
                |row| {
                    Ok(Receipt {
                        user_message_id: row.get(0)?,
                        assistant_message_id: row.get(1)?,
                        provider_id: row.get(2)?,
                        state: row.get(3)?,
                        started_ms: row.get(4)?,
                        finished_ms: row.get(5)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn finish_harness_turn_without_reply(
        &mut self,
        session: &str,
        user: &str,
        outcome: Outcome,
        now: i64,
        archive: Option<&crate::harness_event_archive::Archive>,
    ) -> Result<()> {
        let tx = self.write()?;
        finish(&tx, session, user, None, outcome, now)?;
        crate::harness_event_archive::record(&tx, session, user, archive)?;
        tx.commit()?;
        Ok(())
    }

    /// Only the Studio server calls this after binding its listening port.
    /// A subprocess and its permission requests cannot survive as a live turn.
    /// Never auto-replay it, and discard the ambiguous ACP resume identifier.
    pub fn interrupt_harness_turns(&mut self, now: i64) -> Result<usize> {
        let tx = self.write()?;
        tx.execute(
            "UPDATE chat_harness_sessions SET acp_session_id=NULL,last_stop_reason='interrupted'
             WHERE session_id IN (SELECT session_id FROM chat_harness_turns WHERE state='running')",
            [],
        )?;
        let changed = tx.execute(
            "UPDATE chat_harness_turns SET state='interrupted',finished_ms=MAX(started_ms,?1)
             WHERE state='running'",
            [now],
        )?;
        tx.commit()?;
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_is_fenced_by_the_message_and_cascades_with_it() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=ON;
             CREATE TABLE chat_sessions(id TEXT PRIMARY KEY);
             CREATE TABLE chat_messages(id TEXT PRIMARY KEY);
             INSERT INTO chat_sessions VALUES('chat-one');
             INSERT INTO chat_messages VALUES('user-one'),('user-two'),('reply-one');",
            )
            .unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate(&tx).unwrap();
        begin(&tx, "chat-one", "user-one", "provider", 10).unwrap();
        assert!(begin(&tx, "chat-one", "user-two", "provider", 11).is_err());
        assert!(finish(&tx, "chat-one", "user-two", None, Outcome::Cancelled, 12).is_err());
        finish(
            &tx,
            "chat-one",
            "user-one",
            Some("reply-one"),
            Outcome::Completed,
            9,
        )
        .unwrap();
        assert!(finish(&tx, "chat-one", "user-one", None, Outcome::Failed, 15).is_err());
        begin(&tx, "chat-one", "user-two", "provider", 12).unwrap();
        tx.commit().unwrap();
        let finished: i64 = connection
            .query_row(
                "SELECT finished_ms FROM chat_harness_turns WHERE user_message_id='user-one'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(finished, 10);
        connection
            .execute("DELETE FROM chat_messages WHERE id='user-one'", [])
            .unwrap();
        let rows: i64 = connection
            .query_row("SELECT COUNT(*) FROM chat_harness_turns", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1);
        connection
            .execute("DELETE FROM chat_sessions WHERE id='chat-one'", [])
            .unwrap();
        let rows: i64 = connection
            .query_row("SELECT COUNT(*) FROM chat_harness_turns", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0);
    }
}
