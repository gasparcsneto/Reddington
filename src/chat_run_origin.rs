//! Workflow-chat origins committed in the same transaction as run admission.
use crate::model::{Error, NodeKind, Result, Workflow, valid_id};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HISTORY: usize = 100;
const SNIPPET_BYTES: usize = 320;
const MAX_SESSION_GRANTS: i64 = 16;
const MAX_READER_GRANTS: i64 = 64;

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
    let has_shared_scope = tx
        .prepare(
            "SELECT 1 FROM pragma_table_info('chat_run_origins') WHERE name='shared_scope_valid'",
        )?
        .exists([])?;
    if !has_shared_scope {
        tx.execute_batch(
            "ALTER TABLE chat_run_origins ADD COLUMN shared_scope_valid INTEGER NOT NULL DEFAULT 1
                CHECK(shared_scope_valid IN (0,1));",
        )?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_search_grants(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            workspace_id TEXT NOT NULL REFERENCES studio_workspaces(id) ON DELETE CASCADE,
            session_id TEXT NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
            target_workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
            reader_workflow_id TEXT NOT NULL REFERENCES workflows(id) ON DELETE CASCADE,
            reader_revision INTEGER NOT NULL CHECK(reader_revision>0),
            granted_by TEXT NOT NULL,
            UNIQUE(session_id,reader_workflow_id,reader_revision),
            FOREIGN KEY(reader_workflow_id,reader_revision)
                REFERENCES revisions(workflow_id,revision) ON DELETE CASCADE
        ) STRICT;
        CREATE INDEX IF NOT EXISTS chat_search_grants_reader ON chat_search_grants(
            reader_workflow_id, reader_revision, workspace_id
        );
        CREATE TRIGGER IF NOT EXISTS chat_search_after_relink
            AFTER UPDATE OF mode, workflow_id, workspace_id ON chat_sessions
            WHEN OLD.mode IS NOT NEW.mode OR OLD.workflow_id IS NOT NEW.workflow_id
                OR OLD.workspace_id IS NOT NEW.workspace_id
        BEGIN
            DELETE FROM chat_search_grants WHERE session_id=OLD.id;
            UPDATE chat_run_origins SET shared_scope_valid=0 WHERE session_id=OLD.id;
        END;
        CREATE TRIGGER IF NOT EXISTS chat_search_after_workflow_move
            AFTER UPDATE OF workspace_id ON workflows
            WHEN COALESCE(OLD.workspace_id,'default') IS NOT COALESCE(NEW.workspace_id,'default')
        BEGIN
            DELETE FROM chat_search_grants WHERE target_workflow_id=OLD.id OR reader_workflow_id=OLD.id;
            UPDATE chat_run_origins SET shared_scope_valid=0 WHERE workflow_id=OLD.id;
        END;",
    )?;
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSearchGrantDraft {
    pub reader_workflow_id: String,
    pub reader_revision: i64,
}

#[derive(Debug, Serialize)]
pub struct ChatSearchGrant {
    pub id: i64,
    pub workspace_id: String,
    pub session_id: String,
    pub reader_workflow_id: String,
    pub reader_revision: i64,
}

const GRANT_SELECT: &str =
    "SELECT id,workspace_id,session_id,reader_workflow_id,reader_revision FROM chat_search_grants";

fn read_grant(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatSearchGrant> {
    Ok(ChatSearchGrant {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        session_id: row.get(2)?,
        reader_workflow_id: row.get(3)?,
        reader_revision: row.get(4)?,
    })
}

fn share_target(connection: &Connection, workspace: &str, session: &str) -> Result<String> {
    if !valid_id(workspace) || !valid_id(session) {
        return Err(Error::Invalid("invalid chat search grant scope".into()));
    }
    connection
        .query_row(
            "SELECT s.workflow_id FROM chat_sessions s JOIN workflows w ON w.id=s.workflow_id
             WHERE s.id=?1 AND s.workspace_id=?2 AND s.mode='workflow'
               AND COALESCE(w.workspace_id,'default')=?2",
            params![session, workspace],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)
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

fn message_query(query: &str, limit: usize) -> Result<String> {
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
    Ok(query.to_ascii_lowercase())
}

fn message_excerpt(content: &str, needle: &str) -> Option<(String, bool)> {
    if contains_secret_material(content) {
        return None;
    }
    let plain: String = content
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let safe = crate::workspace_knowledge::redact_secrets(&plain);
    if contains_secret_material(&safe) {
        return None;
    }
    let at = safe.to_ascii_lowercase().find(needle)?;
    let mut start = at.saturating_sub(80);
    while !safe.is_char_boundary(start) {
        start += 1;
    }
    let mut end = (start + SNIPPET_BYTES).min(safe.len());
    while !safe.is_char_boundary(end) {
        end -= 1;
    }
    Some((safe[start..end].to_owned(), start > 0 || end < safe.len()))
}

impl SqliteStore {
    pub fn chat_search_grants(
        &self,
        workspace: &str,
        session: &str,
    ) -> Result<Vec<ChatSearchGrant>> {
        let tx = self.connection.unchecked_transaction()?;
        let target = share_target(&tx, workspace, session)?;
        let grants = {
            let mut statement = tx.prepare(&format!(
                "{GRANT_SELECT} WHERE workspace_id=?1 AND session_id=?2 AND target_workflow_id=?3
                 ORDER BY id"
            ))?;
            statement
                .query_map(params![workspace, session, target], read_grant)?
                .collect::<rusqlite::Result<_>>()?
        };
        tx.commit()?;
        Ok(grants)
    }

    pub fn grant_chat_search(
        &mut self,
        workspace: &str,
        session: &str,
        actor: &str,
        draft: &ChatSearchGrantDraft,
    ) -> Result<ChatSearchGrant> {
        if !valid_id(&draft.reader_workflow_id) || draft.reader_revision <= 0 || !valid_id(actor) {
            return Err(Error::Invalid("invalid reader revision or owner".into()));
        }
        let tx = self.write()?;
        let target = share_target(&tx, workspace, session)?;
        let reader = &draft.reader_workflow_id;
        let revision = draft.reader_revision;
        let document: String = tx
            .query_row(
                "SELECT r.document FROM revisions r JOIN workflows w ON w.id=r.workflow_id
                 WHERE r.workflow_id=?1 AND r.revision=?2 AND COALESCE(w.workspace_id,'default')=?3",
                params![reader, revision, workspace],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let workflow: Workflow = serde_json::from_str(&document)
            .map_err(|_| Error::Storage("saved reader revision could not be checked".into()))?;
        if !workflow.nodes.iter().any(|node| {
            node.kind == NodeKind::Agent
                && node.agent.as_ref().is_some_and(|agent| {
                    agent.allowed_tools.as_ref().is_some_and(|tools| {
                        tools
                            .iter()
                            .any(|id| id == crate::agent_tools::SHARED_SESSION_SEARCH)
                    })
                })
        }) {
            return Err(Error::Invalid(
                "reader revision does not explicitly enable shared session search".into(),
            ));
        }
        let existing = tx.query_row(
            &format!(
                "{GRANT_SELECT} WHERE session_id=?1 AND reader_workflow_id=?2 AND reader_revision=?3"
            ),
            params![session, reader, revision],
            read_grant,
        ).optional()?;
        if let Some(grant) = existing {
            tx.commit()?;
            return Ok(grant);
        }
        let capacity: bool = tx.query_row(
            "SELECT (SELECT COUNT(*) FROM chat_search_grants WHERE session_id=?1)>=?4 OR
                    (SELECT COUNT(*) FROM chat_search_grants
                     WHERE reader_workflow_id=?2 AND reader_revision=?3)>=?5",
            params![
                session,
                reader,
                revision,
                MAX_SESSION_GRANTS,
                MAX_READER_GRANTS
            ],
            |row| row.get(0),
        )?;
        if capacity {
            return Err(Error::Capacity);
        }
        tx.execute(
            "INSERT INTO chat_search_grants(
                workspace_id,session_id,target_workflow_id,reader_workflow_id,reader_revision,granted_by
             ) VALUES (?1,?2,?3,?4,?5,?6)",
            params![workspace, session, target, reader, revision, actor],
        )?;
        let grant = ChatSearchGrant {
            id: tx.last_insert_rowid(),
            workspace_id: workspace.into(),
            session_id: session.into(),
            reader_workflow_id: reader.clone(),
            reader_revision: revision,
        };
        tx.commit()?;
        Ok(grant)
    }

    pub fn revoke_chat_search(&mut self, workspace: &str, session: &str, grant: i64) -> Result<()> {
        let tx = self.write()?;
        let target = share_target(&tx, workspace, session)?;
        if tx.execute(
            "DELETE FROM chat_search_grants
             WHERE id=?1 AND session_id=?2 AND workspace_id=?3 AND target_workflow_id=?4",
            params![grant, session, workspace, target],
        )? != 1
        {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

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
        let needle = message_query(query, limit)?;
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
            let Some((snippet, snippet_truncated)) = message_excerpt(&content, &needle) else {
                continue;
            };
            if messages.len() == limit {
                truncated = true;
                break;
            }
            messages.push(json!({
                "message_id": row.get::<_, String>(0)?,
                "role": row.get::<_, String>(1)?,
                "snippet": snippet,
                "snippet_truncated": snippet_truncated,
            }));
        }
        Ok(json!({
            "messages": messages,
            "scope": "prior_100_messages_in_origin_thread",
            "truncated": truncated,
            "untrusted": true,
        }))
    }

    /// A grant covers only certified messages of the chosen session, visible
    /// to the exact admitted reader revision in its current workspace.
    pub fn search_shared_chat_messages(
        &self,
        run_id: i64,
        query: &str,
        limit: usize,
    ) -> Result<Value> {
        use crate::workspace_vars::{contains_export_secret, known_sensitive_values};

        let needle = message_query(query, limit)?;
        let tx = self.connection.unchecked_transaction()?;
        let (origin, anchor) = live_origin(&tx, run_id)?.ok_or_else(|| {
            Error::Invalid("message search requires a current workflow chat origin".into())
        })?;
        crate::run_expiry::require_content(&tx, run_id, "chat origin content is unavailable")?;
        let reader_revision: i64 = tx
            .query_row(
                "SELECT r.revision FROM runs r JOIN chat_run_origins o ON o.run_id=r.id
             WHERE o.shared_scope_valid=1 AND r.id=?1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Invalid("chat search scope is no longer current".into()))?;
        let variables = self.list_workspace_variables(&origin.workspace_id)?;
        let known = known_sensitive_values(&variables);
        if contains_export_secret(query, &known) {
            return Err(Error::Invalid("invalid message search query".into()));
        }
        let mut statement = tx.prepare(
            "SELECT h.session_id,h.id,h.role,h.content
             FROM chat_search_grants g
             JOIN chat_sessions s ON s.id=g.session_id AND s.workflow_id=g.target_workflow_id
             JOIN workflows w ON w.id=s.workflow_id
             JOIN chat_messages h ON h.session_id=s.id
             JOIN chat_run_origins p ON p.run_id=CASE WHEN h.role='user' THEN (
                   SELECT run_id FROM chat_run_origins WHERE user_message_id=h.id
             ) ELSE h.run_id END
             JOIN runs r ON r.id=p.run_id AND r.workflow_id=s.workflow_id
             JOIN chat_messages u ON u.id=p.user_message_id AND u.session_id=s.id
             WHERE g.reader_workflow_id=?1 AND g.reader_revision=?2 AND g.workspace_id=?3
               AND s.workspace_id=?3 AND s.mode='workflow' AND s.id<>?4
               AND COALESCE(w.workspace_id,'default')=?3
               AND h.role IN ('user','assistant') AND h.rowid<?5
               AND u.role='user' AND u.run_id IS NULL AND u.rowid<=h.rowid
               AND p.session_id=s.id AND p.workflow_id=s.workflow_id AND p.workspace_id=?3
               AND p.shared_scope_valid=1
               AND r.replay_of IS NULL AND r.idempotency_key IS NULL AND r.idempotency_domain IS NULL
               AND length(CAST(h.content AS BLOB))<=?6
               AND NOT EXISTS (SELECT 1 FROM events e WHERE e.run_id=r.id AND e.kind=?7)
             ORDER BY h.rowid DESC LIMIT ?8",
        )?;
        let mut rows = statement.query(params![
            origin.workflow_id,
            reader_revision,
            origin.workspace_id,
            origin.session_id,
            anchor,
            crate::studio_chat::MAX_CONTENT,
            crate::run_expiry::EVENT,
            HISTORY + 1,
        ])?;
        let mut messages = Vec::new();
        let mut truncated = false;
        for index in 0..=HISTORY {
            let Some(row) = rows.next()? else { break };
            if index == HISTORY {
                truncated = true;
                break;
            }
            let session: String = row.get(0)?;
            let message: String = row.get(1)?;
            let content: String = row.get(3)?;
            if [&session, &message, &content]
                .into_iter()
                .any(|text| contains_export_secret(text, &known))
            {
                continue;
            }
            let Some((snippet, snippet_truncated)) = message_excerpt(&content, &needle) else {
                continue;
            };
            if contains_export_secret(&snippet, &known) {
                continue;
            }
            if messages.len() == limit {
                truncated = true;
                break;
            }
            messages.push(json!({
                "session_id": session,
                "message_id": message,
                "role": row.get::<_, String>(2)?,
                "snippet": snippet,
                "snippet_truncated": snippet_truncated,
            }));
        }
        Ok(json!({
            "messages": messages,
            "scope": "prior_100_messages_in_granted_sessions",
            "truncated": truncated,
            "untrusted": true,
        }))
    }
}
