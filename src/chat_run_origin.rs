//! Trusted workflow-chat provenance, committed before a worker can claim a step.
use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};

pub const SCHEMA_VERSION: i64 = 73;
const _: () = assert!(SCHEMA_VERSION > crate::harness_time::SCHEMA_VERSION);

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_run_origins(
            run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
            user_message_id TEXT NOT NULL UNIQUE REFERENCES chat_messages(id) ON DELETE CASCADE,
            workflow_id TEXT NOT NULL,
            workspace_id TEXT NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS chat_run_origins_session ON chat_run_origins(session_id);",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatRunOrigin {
    pub session_id: String,
    pub user_message_id: String,
    pub workflow_id: String,
    pub workspace_id: String,
}

/// Only the server's admitted user message can be the origin of a new run.
/// A changed link, workspace, missing message, or duplicate origin fails the
/// enclosing admission transaction. Never infer an origin from a transcript.
pub(crate) fn record(
    tx: &Transaction<'_>,
    run_id: i64,
    session_id: &str,
    user_message_id: &str,
    workspace_id: &str,
) -> Result<()> {
    let count = tx.execute(
        "INSERT INTO chat_run_origins(run_id,session_id,user_message_id,workflow_id,workspace_id)
         SELECT r.id,s.id,m.id,r.workflow_id,s.workspace_id
         FROM runs r
         JOIN chat_sessions s ON s.id=?2
         JOIN chat_messages m ON m.id=?3 AND m.session_id=s.id
         JOIN workflows w ON w.id=r.workflow_id
         WHERE r.id=?1 AND s.mode='workflow' AND s.workflow_id=r.workflow_id
           AND s.workspace_id=?4 AND COALESCE(w.workspace_id,'default')=s.workspace_id
           AND m.role='user' AND m.run_id IS NULL AND r.replay_of IS NULL
           AND r.idempotency_key IS NULL AND r.idempotency_domain IS NULL",
        params![run_id, session_id, user_message_id, workspace_id],
    )?;
    if count != 1 {
        return Err(Error::Conflict(
            "workflow chat origin no longer matches".into(),
        ));
    }
    Ok(())
}

impl SqliteStore {
    /// Internal lookup, not a public HTTP endpoint. Recheck the live scope:
    /// a moved or relinked thread/workflow does not grant access to history.
    pub fn chat_run_origin(&self, run_id: i64) -> Result<Option<ChatRunOrigin>> {
        Ok(self
            .connection
            .query_row(
                "SELECT o.session_id,o.user_message_id,o.workflow_id,o.workspace_id
                 FROM chat_run_origins o
                 JOIN chat_sessions s ON s.id=o.session_id
                 JOIN chat_messages m ON m.id=o.user_message_id AND m.session_id=s.id
                 JOIN runs r ON r.id=o.run_id AND r.workflow_id=o.workflow_id
                 JOIN workflows w ON w.id=o.workflow_id
                 WHERE o.run_id=?1 AND s.mode='workflow' AND s.workflow_id=o.workflow_id
                   AND s.workspace_id=o.workspace_id AND COALESCE(w.workspace_id,'default')=o.workspace_id
                   AND m.role='user' AND m.run_id IS NULL AND r.replay_of IS NULL
                   AND r.idempotency_key IS NULL AND r.idempotency_domain IS NULL",
                [run_id],
                |row| {
                    Ok(ChatRunOrigin {
                        session_id: row.get(0)?,
                        user_message_id: row.get(1)?,
                        workflow_id: row.get(2)?,
                        workspace_id: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Explicit history access is available only to the admitted workflow-chat
    /// run. Recheck scope and the anchor in the same SQL statement as the read.
    pub fn search_chat_messages(
        &self,
        run_id: i64,
        query: &str,
        limit: usize,
    ) -> Result<serde_json::Value> {
        use crate::model_providers::contains_secret_material;
        use serde_json::json;

        let query = query.trim();
        if query.is_empty()
            || query.len() > 120
            || query.chars().any(char::is_control)
            || contains_secret_material(query)
            || !(1..=5).contains(&limit)
        {
            return Err(Error::Invalid(
                "message search requires a bounded literal query and limit 1–5".into(),
            ));
        }
        // The existing session index bounds the recent-history selection.
        // The rowid fence excludes the admitted user message and later inserts,
        // even if their wall-clock timestamp is equal or moves backwards.
        let mut statement = self.connection.prepare(
            "WITH origin AS (
                SELECT s.id AS session_id, m.rowid AS anchor
                FROM chat_run_origins o
                JOIN chat_sessions s ON s.id=o.session_id
                JOIN chat_messages m ON m.id=o.user_message_id AND m.session_id=s.id
                JOIN runs r ON r.id=o.run_id AND r.workflow_id=o.workflow_id
                JOIN workflows w ON w.id=o.workflow_id
                WHERE o.run_id=?1 AND s.mode='workflow' AND s.workflow_id=o.workflow_id
                  AND s.workspace_id=o.workspace_id
                  AND COALESCE(w.workspace_id,'default')=o.workspace_id
                  AND m.role='user' AND m.run_id IS NULL AND r.replay_of IS NULL
                  AND r.idempotency_key IS NULL AND r.idempotency_domain IS NULL
             )
             SELECT h.id,h.role,h.content
             FROM origin o
             LEFT JOIN chat_messages h ON h.rowid IN (
                SELECT rowid FROM chat_messages
                WHERE session_id=o.session_id AND rowid<o.anchor
                  AND role IN ('user','assistant')
                ORDER BY created_at DESC,id DESC LIMIT 101
             )
             ORDER BY h.created_at DESC,h.id DESC",
        )?;
        let mut rows = statement.query([run_id])?;
        let needle = query.to_ascii_lowercase();
        let mut admitted = false;
        let mut inspected = 0;
        let mut truncated = false;
        let mut matches = Vec::new();
        while let Some(row) = rows.next()? {
            admitted = true;
            let Some(id) = row.get::<_, Option<String>>(0)? else {
                continue;
            };
            inspected += 1;
            if inspected > 100 {
                truncated = true;
                break;
            }
            let role: String = row.get(1)?;
            let content: String = row.get(2)?;
            // Never search credential-shaped text, even for a non-secret
            // substring. Redact before deriving a window around a match.
            if contains_secret_material(&content) || content.len() > crate::studio_chat::MAX_CONTENT
            {
                continue;
            }
            let plain: String = content
                .chars()
                .map(|ch| if ch.is_control() { ' ' } else { ch })
                .collect();
            let safe = crate::workspace_knowledge::redact_secrets(&plain);
            if contains_secret_material(&safe) {
                continue;
            }
            let Some(at) = safe.to_ascii_lowercase().find(&needle) else {
                continue;
            };
            if matches.len() == limit {
                truncated = true;
                break;
            }
            let mut start = at.saturating_sub(80);
            while !safe.is_char_boundary(start) {
                start += 1;
            }
            let mut end = (start + 320).min(safe.len());
            while !safe.is_char_boundary(end) {
                end -= 1;
            }
            matches.push(json!({
                "message_id": id,
                "role": role,
                "snippet": &safe[start..end],
                "snippet_truncated": start > 0 || end < safe.len(),
            }));
        }
        if !admitted {
            return Err(Error::Invalid(
                "message search requires a current workflow chat origin".into(),
            ));
        }
        Ok(json!({
            "messages": matches,
            "scope": "prior_100_messages_in_origin_thread",
            "truncated": truncated,
        }))
    }
}
