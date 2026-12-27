//! Explicit thread context compaction. The transcript and Git sandbox are
//! unchanged; the next ACP session is new, with a reviewed textual briefing.
use crate::model::{Error, Result};
use crate::model_providers::{ModelProvider, contains_secret_material};
use crate::sqlite::SqliteStore;
use crate::studio_chat::ChatMessage;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;

pub const SCHEMA_VERSION: i64 = 70;
pub const MAX_SUMMARY: usize = 4_000;
const MAX_DRAFT_SOURCE: usize = 32_000;
const MAX_DRAFT_MESSAGES: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Compaction {
    pub through_message_id: String,
    pub summary: String,
    pub covered_messages: i64,
    pub created_ms: i64,
}

pub struct DraftSource {
    pub through_message_id: String,
    pub text: String,
}

pub fn validate_summary(text: &str) -> Result<&str> {
    let text = text.trim();
    if text.is_empty()
        || text.len() > MAX_SUMMARY
        || contains_secret_material(text)
        || text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(Error::Invalid(
            "invalid or too large ACP context summary".into(),
        ));
    }
    Ok(text)
}

/// The environment name comes only from the stored provider configuration.
pub fn reviewable_draft(mut response: String, provider: &ModelProvider) -> Result<String> {
    if let Some(name) = provider.api_key_env.as_deref()
        && let Ok(secret) = std::env::var(name)
        && !secret.is_empty()
    {
        response = response.replace(&secret, "[redacted]");
    }
    Ok(validate_summary(&response)?.to_owned())
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_compactions(
            session_id TEXT PRIMARY KEY REFERENCES chat_sessions(id) ON DELETE CASCADE,
            through_message_id TEXT NOT NULL REFERENCES chat_messages(id) ON DELETE CASCADE,
            summary TEXT NOT NULL CHECK(length(CAST(summary AS BLOB)) BETWEEN 1 AND 4000),
            covered_messages INTEGER NOT NULL CHECK(covered_messages > 0),
            created_ms INTEGER NOT NULL
        ) STRICT;",
    )?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

/// Use a summary only if its anchor is in the earlier transcript; never
/// discard any messages on a missing/mismatched anchor.
pub fn split_context<'a>(
    earlier: &'a [ChatMessage],
    compaction: Option<&'a Compaction>,
) -> (Option<&'a str>, &'a [ChatMessage]) {
    if let Some(compaction) = compaction
        && let Some(index) = earlier
            .iter()
            .position(|item| item.id == compaction.through_message_id)
    {
        return (Some(&compaction.summary), &earlier[index + 1..]);
    }
    (None, earlier)
}

impl SqliteStore {
    pub fn harness_compaction(&self, session: &str) -> Result<Option<Compaction>> {
        Ok(self
            .connection
            .query_row(
                "SELECT c.through_message_id,c.summary,c.covered_messages,c.created_ms
             FROM chat_harness_compactions c JOIN chat_messages m ON m.id=c.through_message_id
             WHERE c.session_id=?1 AND m.session_id=?1",
                [session],
                |row| {
                    Ok(Compaction {
                        through_message_id: row.get(0)?,
                        summary: row.get(1)?,
                        covered_messages: row.get(2)?,
                        created_ms: row.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Exclude the actual admitted user message by receipt, rather than
    /// assuming random message ids preserve insertion order within one ms.
    pub fn harness_prior_messages(&self, session: &str) -> Result<Vec<ChatMessage>> {
        let current: String = self.connection.query_row(
            "SELECT user_message_id FROM chat_harness_turns WHERE session_id=?1 AND state='running'",
            [session],
            |row| row.get(0),
        ).optional()?.ok_or_else(|| Error::Conflict("no active ACP receipt for context".into()))?;
        let mut history = self.list_chat_messages(session)?;
        history.retain(|message| message.id != current);
        Ok(history)
    }

    /// The preview is non-mutating. A bounded local model may summarize
    /// the previous note and recent messages, not an unbounded transcript.
    pub fn harness_compaction_source(&self, session: &str) -> Result<DraftSource> {
        self.chat_session(session)?;
        let previous = self.harness_compaction(session)?;
        let anchor = previous
            .as_ref()
            .map(|value| value.through_message_id.as_str());
        let mut statement = self.connection.prepare(
            "SELECT id,role,content FROM chat_messages WHERE session_id=?1
             AND (?2 IS NULL OR (created_at,id) > (SELECT created_at,id FROM chat_messages WHERE id=?2 AND session_id=?1))
             ORDER BY created_at,id LIMIT ?3",
        )?;
        let mut rows = statement.query(params![session, anchor, MAX_DRAFT_MESSAGES as i64 + 1])?;
        let mut text = String::new();
        if let Some(previous) = &previous {
            text.push_str("Previous reviewed summary:\n");
            text.push_str(&previous.summary);
            text.push_str("\n\nNew conversation:\n");
        }
        let mut latest = None;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let role: String = row.get(1)?;
            let content: String = row.get(2)?;
            count += 1;
            if count > MAX_DRAFT_MESSAGES
                || text.len() + role.len() + content.len() + 3 > MAX_DRAFT_SOURCE
            {
                return Err(Error::Invalid(
                    "too much context to draft at once; write a reviewed summary manually".into(),
                ));
            }
            text.push_str(&role);
            text.push_str(": ");
            text.push_str(&content);
            text.push('\n');
            latest = Some(id);
        }
        let through_message_id =
            latest.ok_or_else(|| Error::Invalid("no newer messages to compact".into()))?;
        Ok(DraftSource {
            through_message_id,
            text,
        })
    }

    /// Applying a reviewed summary and forgetting the old native ACP session
    /// are one transaction. The exact latest message fences a stale preview.
    pub fn apply_harness_compaction(
        &mut self,
        session: &str,
        through: &str,
        summary: &str,
        now: i64,
    ) -> Result<Compaction> {
        let summary = validate_summary(summary)?.to_owned();
        let tx = self.write()?;
        let latest: Option<String> = tx.query_row(
            "SELECT id FROM chat_messages WHERE session_id=?1 ORDER BY created_at DESC,id DESC LIMIT 1",
            [session],
            |row| row.get(0),
        ).optional()?;
        if latest.as_deref() != Some(through) {
            return Err(Error::Conflict(
                "the conversation changed; review the latest messages before compacting".into(),
            ));
        }
        let covered: i64 = tx.query_row(
            "SELECT COUNT(*) FROM chat_messages WHERE session_id=?1",
            [session],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO chat_harness_compactions(session_id,through_message_id,summary,covered_messages,created_ms)
             VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(session_id) DO UPDATE SET through_message_id=excluded.through_message_id,
             summary=excluded.summary,covered_messages=excluded.covered_messages,created_ms=excluded.created_ms",
            params![session, through, summary, covered, now],
        )?;
        tx.execute(
            "UPDATE chat_harness_sessions SET acp_session_id=NULL WHERE session_id=?1",
            [session],
        )?;
        tx.commit()?;
        Ok(Compaction {
            through_message_id: through.to_owned(),
            summary,
            covered_messages: covered,
            created_ms: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compaction_is_bounded_and_refuses_credential_shapes() {
        assert_eq!(validate_summary("  brief\nnext  ").unwrap(), "brief\nnext");
        assert!(validate_summary("").is_err());
        assert!(validate_summary(&"é".repeat(MAX_SUMMARY)).is_err());
        assert!(validate_summary(&format!("sk-{}", "word".repeat(8))).is_err());
        assert!(validate_summary("bad\u{1b}").is_err());
    }
}
