//! Conservative, durable ACP protocol-time reservations per chat thread.
//! A grant is charged at admission, not refunded on failure or restart.
//! These are not measured model tokens, billable time, or whole-job runtime.
use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;

pub const SCHEMA_VERSION: i64 = 72;
pub const MIN_TURN: u64 = 10;
pub const MAX_TURN: u64 = 1800;
pub const MAX_THREAD: u64 = 604_800;
pub const EXHAUSTED: &str =
    "this thread has exhausted its ACP protocol-time allowance; the operator may raise the limit";

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub turn_seconds: u64,
    pub thread_seconds: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct View {
    pub limit_seconds: Option<u64>,
    pub reserved_seconds: u64,
    pub remaining_seconds: Option<u64>,
    pub next_turn_seconds: u64,
}

impl Request {
    pub fn view(self, reserved_seconds: u64) -> View {
        let remaining_seconds = self
            .thread_seconds
            .map(|limit| limit.saturating_sub(reserved_seconds));
        let next = remaining_seconds.map_or(self.turn_seconds, |left| left.min(self.turn_seconds));
        View {
            limit_seconds: self.thread_seconds,
            reserved_seconds,
            remaining_seconds,
            next_turn_seconds: if next >= MIN_TURN { next } else { 0 },
        }
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_time(
            session_id TEXT PRIMARY KEY REFERENCES chat_sessions(id) ON DELETE CASCADE,
            reserved_seconds INTEGER NOT NULL CHECK(reserved_seconds >= 0)
        ) STRICT;",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Charge before any process can launch, in the user-message/receipt write.
/// A queue draft consumed by the same transaction is restored on refusal.
pub(crate) fn reserve(tx: &Transaction<'_>, thread: &str, request: Request) -> Result<u64> {
    if !(MIN_TURN..=MAX_TURN).contains(&request.turn_seconds)
        || request
            .thread_seconds
            .is_some_and(|limit| !(MIN_TURN..=MAX_THREAD).contains(&limit))
    {
        return Err(Error::Invalid(
            "invalid ACP protocol-time reservation".into(),
        ));
    }
    let reserved: u64 = tx
        .query_row(
            "SELECT reserved_seconds FROM chat_harness_time WHERE session_id=?1",
            [thread],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let granted = request.view(reserved).next_turn_seconds;
    if granted == 0 {
        return Err(Error::Conflict(EXHAUSTED.into()));
    }
    let total = reserved
        .checked_add(granted)
        .filter(|value| *value <= i64::MAX as u64)
        .ok_or_else(|| Error::Conflict("ACP protocol-time counter exhausted".into()))?;
    tx.execute(
        "INSERT INTO chat_harness_time(session_id,reserved_seconds) VALUES(?1,?2)
         ON CONFLICT(session_id) DO UPDATE SET reserved_seconds=excluded.reserved_seconds",
        params![thread, total],
    )?;
    Ok(granted)
}

impl SqliteStore {
    pub fn harness_time_view(&self, thread: &str, request: Request) -> Result<View> {
        self.chat_session(thread)?;
        let reserved = self
            .connection
            .query_row(
                "SELECT reserved_seconds FROM chat_harness_time WHERE session_id=?1",
                [thread],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(0);
        Ok(request.view(reserved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn reservations_are_independent_bounded_and_transactional() {
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .execute_batch(
                "PRAGMA foreign_keys=ON; CREATE TABLE chat_sessions(id TEXT PRIMARY KEY);
             INSERT INTO chat_sessions VALUES('one'),('two');",
            )
            .unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate(&tx).unwrap();
        let limit = Request {
            turn_seconds: 20,
            thread_seconds: Some(35),
        };
        assert_eq!(reserve(&tx, "one", limit).unwrap(), 20);
        assert_eq!(reserve(&tx, "two", limit).unwrap(), 20);
        tx.commit().unwrap();
        let tx = connection.transaction().unwrap();
        assert_eq!(reserve(&tx, "one", limit).unwrap(), 15);
        assert!(reserve(&tx, "one", limit).is_err());
        tx.rollback().unwrap();
        let tx = connection.transaction().unwrap();
        assert_eq!(reserve(&tx, "one", limit).unwrap(), 15);
        assert!(reserve(&tx, "one", limit).is_err());
        tx.commit().unwrap();
        let tx = connection.transaction().unwrap();
        let unlimited = Request {
            turn_seconds: 20,
            thread_seconds: None,
        };
        assert_eq!(reserve(&tx, "one", unlimited).unwrap(), 20);
        assert!(reserve(&tx, "one", limit).is_err());
        tx.commit().unwrap();
        assert_eq!(limit.view(28).next_turn_seconds, 0);
        connection
            .execute("DELETE FROM chat_sessions WHERE id='one'", [])
            .unwrap();
        assert_eq!(
            connection
                .query_row("SELECT COUNT(*) FROM chat_harness_time", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}
