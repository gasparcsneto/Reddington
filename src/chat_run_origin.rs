//! Workflow-chat origins committed in the same transaction as run admission.
use crate::model::{Error, Result};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

const HISTORY: usize = 100;
const SNIPPET_BYTES: usize = 320;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_run_origins(
            run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
            user_message_id TEXT NOT NULL UNIQUE REFERENCES chat_messages(id) ON DELETE CASCADE,
            workflow_id TEXT NOT NULL,
            workspace_id TEXT NOT NULL
        ) STRICT;
        CREATE INDEX IF NOT EXISTS chat_run_origins_session ON chat_run_origins(session_id);
        CREATE INDEX IF NOT EXISTS chat_messages_origin_window ON chat_messages(session_id);",
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatRunOrigin {
    pub session_id: String,
    pub user_message_id: String,
    pub workflow_id: String,
    pub workspace_id: String,
}

/// Only the server's admitted user message can establish an origin.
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

fn live_origin(connection: &Connection, run_id: i64) -> Result<Option<(ChatRunOrigin, i64)>> {
    Ok(connection
        .query_row(
            "SELECT o.session_id,o.user_message_id,o.workflow_id,o.workspace_id,m.rowid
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
                Ok((
                    ChatRunOrigin {
                        session_id: row.get(0)?,
                        user_message_id: row.get(1)?,
                        workflow_id: row.get(2)?,
                        workspace_id: row.get(3)?,
                    },
                    row.get(4)?,
                ))
            },
        )
        .optional()?)
}

impl SqliteStore {
    /// Internal lookup. A moved or relinked workflow cannot grant chat scope.
    pub fn chat_run_origin(&self, run_id: i64) -> Result<Option<ChatRunOrigin>> {
        Ok(live_origin(&self.connection, run_id)?.map(|(origin, _)| origin))
    }

    /// Search only the conversation that admitted this run. Both origin and
    /// messages are read in one transaction against the same SQLite snapshot.
    pub fn search_chat_messages(
        &mut self,
        run_id: i64,
        query: &str,
        limit: usize,
    ) -> Result<Value> {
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
        let tx = self.connection.transaction()?;
        let (origin, anchor) = live_origin(&tx, run_id)?.ok_or_else(|| {
            Error::Invalid("message search requires a current workflow chat origin".into())
        })?;
        crate::run_expiry::require_content(&tx, run_id, "chat origin content is unavailable")?;
        // The session index includes rowid. The fence excludes the user prompt
        // and all later inserts, regardless of timestamp. Previous messages
        // also need an origin in this workflow and workspace: a thread can
        // retain messages from an earlier link or from before this migration.
        let mut statement = tx.prepare(
            "SELECT h.id,h.role,CASE WHEN length(CAST(h.content AS BLOB))<=?3 AND EXISTS (
                 SELECT 1 FROM chat_run_origins p
                 WHERE p.session_id=?1 AND p.workflow_id=?5 AND p.workspace_id=?6
                   AND NOT EXISTS (
                       SELECT 1 FROM events e WHERE e.run_id=p.run_id AND e.kind=?7
                   )
                   AND p.run_id=CASE WHEN h.role='user' THEN (
                       SELECT run_id FROM chat_run_origins WHERE user_message_id=h.id
                   ) ELSE h.run_id END
             ) THEN h.content END
             FROM chat_messages h WHERE h.session_id=?1 AND h.rowid<?2
               AND h.role IN ('user','assistant') ORDER BY h.rowid DESC LIMIT ?4",
        )?;
        let mut rows = statement.query(params![
            origin.session_id,
            anchor,
            crate::studio_chat::MAX_CONTENT,
            HISTORY + 1,
            origin.workflow_id,
            origin.workspace_id,
            crate::run_expiry::EVENT,
        ])?;
        let needle = query.to_ascii_lowercase();
        let mut inspected = 0;
        let mut truncated = false;
        let mut messages = Vec::new();
        while let Some(row) = rows.next()? {
            inspected += 1;
            if inspected > HISTORY {
                truncated = true;
                break;
            }
            let Some(content) = row.get::<_, Option<String>>(2)? else {
                continue;
            };
            if contains_secret_material(&content) {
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
            if messages.len() == limit {
                truncated = true;
                break;
            }
            let mut start = at.saturating_sub(80);
            while !safe.is_char_boundary(start) {
                start += 1;
            }
            let mut end = (start + SNIPPET_BYTES).min(safe.len());
            while !safe.is_char_boundary(end) {
                end -= 1;
            }
            messages.push(json!({
                "message_id": row.get::<_, String>(0)?,
                "role": row.get::<_, String>(1)?,
                "snippet": &safe[start..end],
                "snippet_truncated": start > 0 || end < safe.len(),
            }));
        }
        Ok(json!({
            "messages": messages,
            "scope": "prior_100_messages_in_origin_thread",
            "truncated": truncated,
            "untrusted": true,
        }))
    }
}
