//! Inert recovery drafts for bounded ACP follow-up prompts. No login authority
//! or model credentials are written here. A receipt consumes a live draft in
//! the same transaction as the admitted user message.
use crate::model::{Error, Result};
use crate::model_providers::{ModelProvider, contains_secret_material};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use sha2::{Digest, Sha256};

pub const SCHEMA_VERSION: i64 = 71;
pub const MAX_PER_THREAD: usize = 8;
pub const MAX_TOTAL: usize = 64 * MAX_PER_THREAD;

#[derive(Clone, Debug)]
pub struct Draft {
    pub id: String,
    pub session_id: String,
    pub actor: String,
    pub content: String,
    pub permission_mode: String,
    pub created_ms: i64,
    pub recovered: bool,
    fingerprint: String,
}

impl Draft {
    pub fn matches_configuration(&self, provider: &ModelProvider, mode: &str) -> Result<bool> {
        Ok(self.permission_mode == mode && self.fingerprint == fingerprint(provider)?)
    }
}

fn fingerprint(provider: &ModelProvider) -> Result<String> {
    // ModelProvider contains only registry data (including the name, never
    // the value, of a credential environment variable).
    let data = serde_json::to_vec(provider).map_err(|e| Error::Storage(e.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(data)))
}

pub fn valid_prompt(content: &str) -> bool {
    !content.is_empty()
        && content.len() <= 8 * 1024
        && !content
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
        && !contains_secret_material(content)
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_queue_drafts(
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
            actor TEXT NOT NULL,
            content TEXT NOT NULL,
            fingerprint TEXT NOT NULL,
            permission_mode TEXT NOT NULL,
            ordinal INTEGER NOT NULL,
            created_ms INTEGER NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('live','recovered'))
        );
        CREATE INDEX IF NOT EXISTS harness_queue_drafts_thread
            ON chat_harness_queue_drafts(session_id,state,ordinal,id);",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

const SELECT: &str = "SELECT id,session_id,actor,content,permission_mode,created_ms,
    state,fingerprint FROM chat_harness_queue_drafts";

fn read(row: &Row<'_>) -> rusqlite::Result<Draft> {
    Ok(Draft {
        id: row.get(0)?,
        session_id: row.get(1)?,
        actor: row.get(2)?,
        content: row.get(3)?,
        permission_mode: row.get(4)?,
        created_ms: row.get(5)?,
        recovered: row.get::<_, String>(6)? == "recovered",
        fingerprint: row.get(7)?,
    })
}

fn next_ordinal(tx: &Transaction<'_>, thread: &str) -> Result<i64> {
    let value = tx.query_row(
        "SELECT COALESCE(MAX(ordinal),0)+1 FROM chat_harness_queue_drafts WHERE session_id=?1",
        [thread],
        |row| row.get(0),
    )?;
    Ok(value)
}

pub struct NewDraft<'a> {
    pub thread: &'a str,
    pub actor: &'a str,
    pub content: &'a str,
    pub provider: &'a ModelProvider,
    pub mode: &'a str,
    pub now: i64,
}

impl SqliteStore {
    /// Called only by the Studio holding its database authority.
    pub fn recover_harness_drafts(&mut self) -> Result<usize> {
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE chat_harness_queue_drafts SET state='recovered' WHERE state='live'",
            [],
        )?;
        tx.commit()?;
        Ok(changed)
    }

    pub fn harness_draft_count(&self, thread: &str) -> Result<usize> {
        Ok(self.connection.query_row(
            "SELECT COUNT(*) FROM chat_harness_queue_drafts WHERE session_id=?1",
            [thread],
            |row| row.get(0),
        )?)
    }

    pub fn harness_recovered_drafts(&self, thread: &str) -> Result<Vec<Draft>> {
        let mut stmt = self.connection.prepare(&format!(
            "{SELECT} WHERE session_id=?1 AND state='recovered' ORDER BY ordinal,id"
        ))?;
        let rows = stmt.query_map([thread], read)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn harness_draft(&self, thread: &str, id: &str) -> Result<Draft> {
        self.connection
            .query_row(
                &format!("{SELECT} WHERE session_id=?1 AND id=?2"),
                params![thread, id],
                read,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_harness_draft(&mut self, draft: NewDraft<'_>) -> Result<String> {
        if !valid_prompt(draft.content) {
            return Err(Error::Invalid("invalid queued prompt".into()));
        }
        let hash = fingerprint(draft.provider)?;
        let tx = self.write()?;
        let total: usize = tx.query_row(
            "SELECT COUNT(*) FROM chat_harness_queue_drafts",
            [],
            |row| row.get(0),
        )?;
        let count: usize = tx.query_row(
            "SELECT COUNT(*) FROM chat_harness_queue_drafts WHERE session_id=?1",
            [draft.thread],
            |row| row.get(0),
        )?;
        if total >= MAX_TOTAL || count >= MAX_PER_THREAD {
            return Err(Error::Conflict(
                "the durable harness prompt queue is full".into(),
            ));
        }
        let id: String = tx.query_row(
            "SELECT 'queued-' || lower(hex(randomblob(16)))",
            [],
            |row| row.get(0),
        )?;
        let ordinal = next_ordinal(&tx, draft.thread)?;
        tx.execute(
            "INSERT INTO chat_harness_queue_drafts
             (id,session_id,actor,content,fingerprint,permission_mode,ordinal,created_ms,state)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'live')",
            params![
                id,
                draft.thread,
                draft.actor,
                draft.content,
                hash,
                draft.mode,
                ordinal,
                draft.now
            ],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// A recovered draft is only activated explicitly by its original actor,
    /// using the currently authenticated editor login. The caller checks that
    /// role and the current thread configuration under the store lock.
    pub fn activate_harness_draft(&mut self, thread: &str, id: &str, actor: &str) -> Result<()> {
        let tx = self.write()?;
        let ordinal = next_ordinal(&tx, thread)?;
        if tx.execute(
            "UPDATE chat_harness_queue_drafts SET state='live',ordinal=?4
             WHERE session_id=?1 AND id=?2 AND actor=?3 AND state='recovered'",
            params![thread, id, actor, ordinal],
        )? != 1
        {
            return Err(Error::Conflict(
                "the recovery draft is no longer available".into(),
            ));
        }
        tx.commit()?;
        Ok(())
    }

    /// A local snapshot of live entries after an authorized edit/reorder.
    /// Apply only if every expected row is still live; never change recovered
    /// drafts or their actor/configuration fences.
    pub fn update_harness_draft_order(
        &mut self,
        thread: &str,
        entries: &[(String, String)],
    ) -> Result<()> {
        if entries.len() > MAX_PER_THREAD
            || entries.iter().any(|(_, content)| !valid_prompt(content))
        {
            return Err(Error::Invalid("invalid queued prompt update".into()));
        }
        let tx = self.write()?;
        // New order comes after every recovered draft, which itself retains
        // its original order relative to the other recovered drafts.
        let first = next_ordinal(&tx, thread)?;
        for (index, (id, content)) in entries.iter().enumerate() {
            if tx.execute(
                "UPDATE chat_harness_queue_drafts SET content=?3,ordinal=?4
                 WHERE session_id=?1 AND id=?2 AND state='live'",
                params![thread, id, content, first + index as i64],
            )? != 1
            {
                return Err(Error::Conflict(
                    "a queued draft changed during the update".into(),
                ));
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn discard_harness_draft(&mut self, thread: &str, id: &str) -> Result<bool> {
        let tx = self.write()?;
        let changed = tx.execute(
            "DELETE FROM chat_harness_queue_drafts WHERE session_id=?1 AND id=?2",
            params![thread, id],
        )?;
        tx.commit()?;
        Ok(changed == 1)
    }
}

/// Transfer ownership to the durable turn receipt, not to a process-local
/// queue. Any mismatch rolls back the message and its receipt too.
pub(crate) fn consume(
    tx: &Transaction<'_>,
    thread: &str,
    id: &str,
    actor: &str,
    content: &str,
) -> Result<()> {
    if tx.execute(
        "DELETE FROM chat_harness_queue_drafts
         WHERE session_id=?1 AND id=?2 AND actor=?3 AND content=?4 AND state='live'",
        params![thread, id, actor, content],
    )? != 1
    {
        return Err(Error::Conflict("the queued draft is no longer live".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    #[test]
    fn only_matching_live_draft_can_be_consumed_and_rollback_restores_it() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA foreign_keys=ON; CREATE TABLE chat_sessions(id TEXT PRIMARY KEY);
            INSERT INTO chat_sessions VALUES('thread');",
        )
        .unwrap();
        let tx = db.transaction().unwrap();
        migrate(&tx).unwrap();
        migrate(&tx).unwrap();
        tx.execute_batch(
            "INSERT INTO chat_harness_queue_drafts VALUES
            ('one','thread','author','hello','fingerprint','manual',1,100,'live'),
            ('two','thread','author','hello','fingerprint','manual',2,100,'recovered');",
        )
        .unwrap();
        assert!(consume(&tx, "thread", "one", "other", "hello").is_err());
        assert!(consume(&tx, "thread", "one", "author", "different").is_err());
        assert!(consume(&tx, "thread", "two", "author", "hello").is_err());
        tx.commit().unwrap();
        let tx = db.transaction().unwrap();
        consume(&tx, "thread", "one", "author", "hello").unwrap();
        assert!(consume(&tx, "thread", "one", "author", "hello").is_err());
        tx.rollback().unwrap();
        let tx = db.transaction().unwrap();
        consume(&tx, "thread", "one", "author", "hello").unwrap();
        tx.commit().unwrap();
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM chat_harness_queue_drafts",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        db.execute("DELETE FROM chat_sessions WHERE id='thread'", [])
            .unwrap();
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM chat_harness_queue_drafts",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn prompt_bounds_reject_empty_controls_and_shaped_credentials() {
        assert!(valid_prompt("a normal prompt"));
        assert!(!valid_prompt(""));
        assert!(!valid_prompt("a\u{1b}"));
        assert!(!valid_prompt(&"a".repeat(8193)));
        assert!(!valid_prompt(&format!("sk-{}", "word".repeat(8))));
    }
}
