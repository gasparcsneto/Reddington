//! Bounded terminal ACP event metadata. No harness-provided text, IDs, or
//! permission requests survive: the scrubbed chat reply is the text record.
use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SCHEMA_VERSION: i64 = 69;
const MAX_WINDOWS: usize = 1024;
const MAX_EVENTS: usize = 128;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum Kind {
    Harness,
    Session { resumed: bool },
    Token,
    Thought,
    Tool,
    Plan,
    Permission,
    PermissionResolved { allowed: bool },
    Notice,
    Omitted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Entry {
    pub sequence: u64,
    #[serde(flatten)]
    pub kind: Kind,
}

impl Entry {
    pub fn project(sequence: u64, name: &str, data: &Value) -> Self {
        let kind = match name {
            "harness" => Kind::Harness,
            "session" => data["resumed"]
                .as_bool()
                .map_or(Kind::Omitted, |resumed| Kind::Session { resumed }),
            "token" => Kind::Token,
            "thought" => Kind::Thought,
            "tool" => Kind::Tool,
            "plan" => Kind::Plan,
            "permission" => Kind::Permission,
            "permission_resolved" => data["allowed"].as_bool().map_or(Kind::Omitted, |allowed| {
                Kind::PermissionResolved { allowed }
            }),
            "notice" => Kind::Notice,
            _ => Kind::Omitted,
        };
        Self { sequence, kind }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Archive {
    pub next: u64,
    pub gap: bool,
    pub events: Vec<Entry>,
}

impl Archive {
    pub fn capture(next: u64, events: Vec<Entry>) -> Option<Self> {
        if next == 0 {
            return None;
        }
        let window = Self {
            next,
            gap: events.first().is_none_or(|event| event.sequence > 1),
            events,
        };
        window.encoded().ok().map(|_| window)
    }

    fn encoded(&self) -> Result<String> {
        let invalid = || Error::Invalid("invalid ACP event archive".into());
        if self.next == 0
            || self.next > i64::MAX as u64
            || self.events.len() > MAX_EVENTS
            || self.events.len() as u64 > self.next
            || self.gap != (self.events.len() as u64 != self.next)
            || self.events.iter().enumerate().any(|(index, event)| {
                event.sequence != self.next - self.events.len() as u64 + index as u64 + 1
            })
        {
            return Err(invalid());
        }
        let encoded = serde_json::to_string(self).map_err(|_| invalid())?;
        if encoded.len() > MAX_BYTES {
            return Err(invalid());
        }
        Ok(encoded)
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_event_windows(
            user_message_id TEXT PRIMARY KEY REFERENCES chat_harness_turns(user_message_id) ON DELETE CASCADE,
            window_json TEXT NOT NULL CHECK(length(CAST(window_json AS BLOB)) <= 65536 AND json_valid(window_json))
        ) STRICT;",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Called only as part of terminal receipt settlement; the same receipt owns
/// the archive and the transcript. Eviction never affects either of them.
pub(crate) fn record(
    tx: &Transaction<'_>,
    session: &str,
    user: &str,
    archive: Option<&Archive>,
) -> Result<()> {
    let Some(archive) = archive else {
        return Ok(());
    };
    if tx.execute(
        "INSERT INTO chat_harness_event_windows(user_message_id,window_json)
         SELECT user_message_id,?3 FROM chat_harness_turns
         WHERE session_id=?1 AND user_message_id=?2 AND state!='running' AND state!='interrupted'",
        params![session, user, archive.encoded()?],
    )? != 1
    {
        return Err(Error::Conflict(
            "ACP archive requires a settled receipt".into(),
        ));
    }
    tx.execute(
        "DELETE FROM chat_harness_event_windows WHERE rowid IN
         (SELECT rowid FROM chat_harness_event_windows ORDER BY rowid DESC LIMIT -1 OFFSET ?1)",
        [MAX_WINDOWS as i64],
    )?;
    Ok(())
}

impl SqliteStore {
    pub fn harness_event_archive(&self, session: &str, user: &str) -> Result<Archive> {
        let encoded: String = self
            .connection
            .query_row(
                "SELECT w.window_json FROM chat_harness_event_windows w
                 JOIN chat_harness_turns t ON t.user_message_id=w.user_message_id
                 WHERE t.session_id=?1 AND t.user_message_id=?2",
                params![session, user],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if encoded.len() > MAX_BYTES {
            return Err(Error::Storage("invalid ACP event archive".into()));
        }
        let archive: Archive = serde_json::from_str(&encoded)
            .map_err(|_| Error::Storage("invalid ACP event archive".into()))?;
        archive.encoded()?;
        Ok(archive)
    }

    pub fn harness_event_archive_ids(&self, session: &str) -> Result<Vec<String>> {
        let mut statement = self.connection.prepare(
            "SELECT t.user_message_id FROM chat_harness_turns t
             JOIN chat_harness_event_windows w ON t.user_message_id=w.user_message_id
             WHERE t.session_id=?1",
        )?;
        Ok(statement
            .query_map([session], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn projection_cannot_store_harness_control_data_or_text() {
        let input = json!({"delta":"private text","request_id":"private id","allowed":true});
        let archive = Archive::capture(
            4,
            vec![
                Entry::project(2, "token", &input),
                Entry::project(3, "permission", &input),
                Entry::project(4, "permission_resolved", &input),
            ],
        )
        .unwrap();
        let encoded = archive.encoded().unwrap();
        assert!(!encoded.contains("private"));
        assert!(archive.gap);
        assert_eq!(
            archive.events[2].kind,
            Kind::PermissionResolved { allowed: true }
        );
        assert!(Archive::capture(4, vec![Entry::project(2, "token", &input)]).is_none());
        assert!(Archive::capture(4, vec![]).unwrap().gap);
    }

    #[test]
    fn eviction_and_receipt_cascade_keep_the_transcript() {
        let mut connection = rusqlite::Connection::open_in_memory().unwrap();
        connection
            .execute_batch("PRAGMA foreign_keys=ON;
                CREATE TABLE chat_harness_turns(user_message_id TEXT PRIMARY KEY, session_id TEXT, state TEXT);")
            .unwrap();
        let tx = connection.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate(&tx).unwrap();
        let archive = Archive::capture(1, vec![Entry::project(1, "token", &Value::Null)]).unwrap();
        for number in 0..=MAX_WINDOWS {
            let user = format!("user-{number}");
            tx.execute(
                "INSERT INTO chat_harness_turns VALUES(?1,'chat','completed')",
                [&user],
            )
            .unwrap();
            record(&tx, "chat", &user, Some(&archive)).unwrap();
        }
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM chat_harness_event_windows",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, MAX_WINDOWS as i64);
        let receipts: i64 = tx
            .query_row("SELECT COUNT(*) FROM chat_harness_turns", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(receipts, MAX_WINDOWS as i64 + 1);
        assert!(record(&tx, "other", "user-0", Some(&archive)).is_err());
        tx.execute(
            "DELETE FROM chat_harness_turns WHERE user_message_id='user-1'",
            [],
        )
        .unwrap();
        let remaining: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM chat_harness_event_windows",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, MAX_WINDOWS as i64 - 1);
    }
}
