//! One-use receipts for the bundled pure MCP fixture.
use crate::model::{Error, Result};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const TOOL: &str = "fixture.text_preview";
pub const PROTOCOL: &str = "2025-11-25";
pub const SCHEMA_SHA256: &str = "9bf7d039d93cdbb63b08afab8840f576bebcf2a934776ad6432ea04f65832f45";
pub const MAX_TEXT_CHARS: usize = 1024;
pub const MAX_LIMIT: u16 = 80;
const RECEIPT_TTL_MS: i64 = 120_000;
const MAX_PENDING: u32 = 32;

pub(crate) const SCHEMA: &str = "
CREATE TABLE mcp_pure_approvals (
    id TEXT PRIMARY KEY NOT NULL,
    operator TEXT NOT NULL,
    login_scope BLOB NOT NULL,
    tool TEXT NOT NULL,
    schema_sha256 TEXT NOT NULL,
    arguments_sha256 TEXT NOT NULL,
    approved_ms INTEGER NOT NULL,
    expires_ms INTEGER NOT NULL,
    consumed_ms INTEGER,
    outcome TEXT CHECK(outcome IN ('confirmed', 'failed')),
    CHECK(outcome IS NULL OR consumed_ms IS NOT NULL)
);
CREATE INDEX mcp_pure_pending ON mcp_pure_approvals(expires_ms) WHERE consumed_ms IS NULL;
PRAGMA user_version=6;
";

#[derive(Clone)]
pub struct Scope {
    pub operator: String,
    pub login_scope: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Arguments {
    text: String,
    limit: u16,
}

impl Arguments {
    pub(crate) fn digest(&self) -> Result<String> {
        if self.text.is_empty()
            || self.text.chars().count() > MAX_TEXT_CHARS
            || !(1..=MAX_LIMIT).contains(&self.limit)
        {
            return Err(Error::Invalid(
                "invalid arguments for the pinned preview schema".into(),
            ));
        }
        let canonical = serde_json::to_vec(self).expect("preview arguments are serializable");
        Ok(format!("{:x}", Sha256::digest(canonical)))
    }

    pub fn matches(&self, preview: &str, truncated: bool) -> bool {
        let mut chars = self.text.chars();
        chars
            .by_ref()
            .take(usize::from(self.limit))
            .eq(preview.chars())
            && truncated == chars.next().is_some()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub tool: String,
    pub schema_sha256: String,
    pub arguments: Arguments,
}

#[derive(Debug, Serialize)]
pub struct Receipt {
    id: String,
    operator: String,
    tool: String,
    schema_sha256: String,
    arguments_sha256: String,
    approved_ms: i64,
    expires_ms: i64,
    consumed_ms: Option<i64>,
    outcome: Option<String>,
}

fn read(connection: &Connection, scope: &Scope, id: &str) -> Result<Receipt> {
    connection
        .query_row(
            "SELECT id,operator,tool,schema_sha256,arguments_sha256,approved_ms,expires_ms,consumed_ms,outcome
             FROM mcp_pure_approvals WHERE id=?1 AND operator=?2 AND login_scope=?3",
            params![id, scope.operator, &scope.login_scope[..]],
            |row| Ok(Receipt {
                id: row.get(0)?,
                operator: row.get(1)?,
                tool: row.get(2)?,
                schema_sha256: row.get(3)?,
                arguments_sha256: row.get(4)?,
                approved_ms: row.get(5)?,
                expires_ms: row.get(6)?,
                consumed_ms: row.get(7)?,
                outcome: row.get(8)?,
            }),
        )
        .optional()?
        .ok_or(Error::NotFound)
}

impl SqliteStore {
    pub fn approve_preview(
        &mut self,
        scope: &Scope,
        approval: Approval,
        now: i64,
    ) -> Result<Receipt> {
        if approval.tool != TOOL || approval.schema_sha256 != SCHEMA_SHA256 {
            return Err(Error::Conflict(
                "preview tool or schema did not match".into(),
            ));
        }
        let arguments = approval.arguments.digest()?;
        let tx = self.write()?;
        let pending: u32 = tx.query_row(
            "SELECT count(*) FROM mcp_pure_approvals WHERE consumed_ms IS NULL AND expires_ms>?1",
            [now],
            |r| r.get(0),
        )?;
        if pending >= MAX_PENDING {
            return Err(Error::Capacity);
        }
        let id: String = tx.query_row(
            "INSERT INTO mcp_pure_approvals(id,operator,login_scope,tool,schema_sha256,arguments_sha256,approved_ms,expires_ms)
             VALUES(lower(hex(randomblob(16))),?1,?2,?3,?4,?5,?6,?7) RETURNING id",
            params![scope.operator, &scope.login_scope[..], TOOL, SCHEMA_SHA256,
                    arguments, now, now.saturating_add(RECEIPT_TTL_MS)],
            |row| row.get(0),
        )?;
        let receipt = read(&tx, scope, &id)?;
        tx.commit()?;
        Ok(receipt)
    }

    pub fn preview_receipt(&self, scope: &Scope, id: &str) -> Result<Receipt> {
        read(&self.connection, scope, id)
    }

    pub fn consume_preview(
        &mut self,
        scope: &Scope,
        id: &str,
        args: &Arguments,
        now: i64,
    ) -> Result<()> {
        let digest = args.digest()?;
        let tx = self.write()?;
        let receipt = read(&tx, scope, id)?;
        if receipt.consumed_ms.is_some() || now < receipt.approved_ms || now >= receipt.expires_ms {
            return Err(Error::Conflict("preview receipt is used or expired".into()));
        }
        if receipt.tool != TOOL
            || receipt.schema_sha256 != SCHEMA_SHA256
            || receipt.arguments_sha256 != digest
        {
            return Err(Error::Conflict(
                "preview receipt does not match this invocation".into(),
            ));
        }
        tx.execute(
            "UPDATE mcp_pure_approvals SET consumed_ms=?2 WHERE id=?1",
            params![id, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn finish_preview(&mut self, scope: &Scope, id: &str, success: bool) -> Result<Receipt> {
        let tx = self.write()?;
        let outcome = if success { "confirmed" } else { "failed" };
        let written = tx.execute(
            "UPDATE mcp_pure_approvals SET outcome=?4
             WHERE id=?1 AND operator=?2 AND login_scope=?3 AND consumed_ms IS NOT NULL AND outcome IS NULL",
            params![id,scope.operator, &scope.login_scope[..],outcome],
        )?;
        if written != 1 {
            return Err(Error::Conflict("preview receipt cannot be settled".into()));
        }
        let receipt = read(&tx, scope, id)?;
        tx.commit()?;
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            operator: "operator".into(),
            login_scope: [7; 32],
        }
    }

    fn request(text: &str) -> Approval {
        Approval {
            tool: TOOL.into(),
            schema_sha256: SCHEMA_SHA256.into(),
            arguments: Arguments {
                text: text.into(),
                limit: 2,
            },
        }
    }

    #[test]
    fn receipt_binds_login_schema_arguments_and_expiry() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let scope = scope();
        let mut changed_schema = request("text");
        changed_schema.schema_sha256 = "wrong".into();
        assert!(matches!(
            store.approve_preview(&scope, changed_schema, 10),
            Err(Error::Conflict(_))
        ));
        let receipt = store
            .approve_preview(&scope, request("original"), 10)
            .unwrap();
        let mut new_login = scope.clone();
        new_login.login_scope[0] = 9;
        let args = request("original").arguments;
        assert!(matches!(
            store.consume_preview(&new_login, &receipt.id, &args, 11),
            Err(Error::NotFound)
        ));
        assert!(matches!(
            store.consume_preview(&scope, &receipt.id, &request("different").arguments, 11),
            Err(Error::Conflict(_))
        ));
        assert!(matches!(
            store.consume_preview(&scope, &receipt.id, &args, receipt.expires_ms),
            Err(Error::Conflict(_))
        ));
        assert!(
            store
                .preview_receipt(&scope, &receipt.id)
                .unwrap()
                .consumed_ms
                .is_none()
        );
    }

    #[test]
    fn failed_invocation_still_consumes_the_receipt() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let scope = scope();
        let receipt = store
            .approve_preview(&scope, request("sample"), 30)
            .unwrap();
        let args = request("sample").arguments;
        store
            .consume_preview(&scope, &receipt.id, &args, 31)
            .unwrap();
        let failed = store.finish_preview(&scope, &receipt.id, false).unwrap();
        assert_eq!(failed.consumed_ms, Some(31));
        assert_eq!(failed.outcome.as_deref(), Some("failed"));
        assert!(matches!(
            store.consume_preview(&scope, &receipt.id, &args, 32),
            Err(Error::Conflict(_))
        ));
        assert!(matches!(
            store.finish_preview(&scope, &receipt.id, true),
            Err(Error::Conflict(_))
        ));
    }
}
