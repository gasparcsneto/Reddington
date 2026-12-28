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
}
