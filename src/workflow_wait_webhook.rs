//! A grant to resume one sleeping step without a Studio session.
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use crate::workflow_wait::resume_wait_in_transaction;
use crate::workflow_webhook::WebhookCredential;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;

const MAX_TTL_MS: i64 = 3_600_000;
const MAX_GRANTS_PER_WAIT: u32 = 8;

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS wait_webhook_grants (
             run_id INTEGER NOT NULL,
             node_id TEXT NOT NULL,
             epoch INTEGER NOT NULL,
             workspace_id TEXT NOT NULL,
             verifier BLOB NOT NULL PRIMARY KEY CHECK(length(verifier)=32),
             state TEXT NOT NULL CHECK(state IN ('active','revoked','consumed')),
             expires_ms INTEGER NOT NULL,
             FOREIGN KEY(run_id,node_id) REFERENCES steps(run_id,node_id)
                 ON DELETE CASCADE
         );
         CREATE INDEX IF NOT EXISTS wait_webhook_steps ON wait_webhook_grants(run_id,node_id);
         CREATE UNIQUE INDEX IF NOT EXISTS wait_webhook_active
             ON wait_webhook_grants(run_id,node_id) WHERE state='active';
         CREATE TRIGGER IF NOT EXISTS revoke_wait_webhooks_on_workspace_change
         AFTER UPDATE OF workspace_id ON workflows
         WHEN OLD.workspace_id IS NOT NEW.workspace_id
         BEGIN
             UPDATE wait_webhook_grants SET state='revoked'
             WHERE state='active' AND run_id IN (SELECT id FROM runs WHERE workflow_id=NEW.id);
         END;",
    )?;
    Ok(())
}

pub(crate) fn sanitize_backup(tx: &Connection) -> Result<bool> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='wait_webhook_grants' AND type='table')",
        [],
        |row| row.get(0),
    )?;
    Ok(exists && tx.execute("DELETE FROM wait_webhook_grants", [])? != 0)
}

#[derive(Serialize)]
pub struct WaitWebhookGrant {
    pub expires_ms: i64,
}

fn authorize(
    db: &Connection,
    run: i64,
    node: &str,
    credential: &WebhookCredential,
    now: i64,
) -> Result<()> {
    let verifier: Option<Vec<u8>> = db
        .query_row(
            "SELECT g.verifier FROM wait_webhook_grants g
             JOIN workflow_wait_timers t
                 ON t.run_id=g.run_id AND t.node_id=g.node_id AND t.epoch=g.epoch
             JOIN steps s
                 ON s.run_id=t.run_id AND s.node_id=t.node_id AND s.epoch=t.epoch
             JOIN runs r ON r.id=g.run_id
             JOIN workflows w ON w.id=r.workflow_id
             WHERE g.run_id=?1 AND g.node_id=?2 AND g.state='active' AND g.expires_ms>?3
               AND g.workspace_id=COALESCE(w.workspace_id,'default')
               AND t.state='pending' AND t.signal=1 AND (t.wake_ms IS NULL OR t.wake_ms>?3)
               AND s.state='sleeping' AND r.state='running'",
            params![run, node, now],
            |row| row.get(0),
        )
        .optional()?;
    if !verifier.is_some_and(|stored| credential.matches_verifier(&stored)) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

impl SqliteStore {
    pub fn grant_wait_webhook(
        &mut self,
        run: i64,
        node: &str,
        workspace: &str,
        verifier: &[u8; 32],
        ttl_ms: i64,
        now: i64,
    ) -> Result<WaitWebhookGrant> {
        if !valid_id(node) || !valid_id(workspace) || !(1_000..=MAX_TTL_MS).contains(&ttl_ms) {
            return Err(Error::Invalid("invalid wait webhook grant".into()));
        }
        let expires_ms = now
            .checked_add(ttl_ms)
            .ok_or_else(|| Error::Invalid("invalid wait webhook deadline".into()))?;
        let tx = self.write()?;
        let granted_until: Option<i64> = tx
            .query_row(
                "INSERT OR IGNORE INTO wait_webhook_grants
                     (run_id,node_id,epoch,workspace_id,verifier,state,expires_ms)
                 SELECT t.run_id,t.node_id,t.epoch,?3,?4,'active',MIN(?5, COALESCE(t.wake_ms,?5))
                 FROM workflow_wait_timers t
                 JOIN steps s ON s.run_id=t.run_id AND s.node_id=t.node_id AND s.epoch=t.epoch
                 JOIN runs r ON r.id=t.run_id
                 JOIN workflows w ON w.id=r.workflow_id
                 WHERE t.run_id=?1 AND t.node_id=?2 AND COALESCE(w.workspace_id,'default')=?3
                   AND t.state='pending' AND t.signal=1 AND (t.wake_ms IS NULL OR t.wake_ms>?7)
                   AND s.state='sleeping' AND r.state='running'
                   AND (SELECT COUNT(*) FROM wait_webhook_grants WHERE run_id=?1 AND node_id=?2) < ?6
                 RETURNING expires_ms",
                params![run, node, workspace, verifier, expires_ms, MAX_GRANTS_PER_WAIT, now],
                |row| row.get(0),
            )
            .optional()?;
        let expires_ms = granted_until
            .ok_or_else(|| Error::Conflict("wait webhook grant unavailable".into()))?;
        tx.commit()?;
        Ok(WaitWebhookGrant { expires_ms })
    }

    pub fn revoke_wait_webhook(&mut self, run: i64, node: &str, workspace: &str) -> Result<()> {
        let tx = self.write()?;
        let count = tx.execute(
            "UPDATE wait_webhook_grants SET state='revoked'
             WHERE run_id=?1 AND node_id=?2 AND workspace_id=?3 AND state='active'
               AND EXISTS (
                    SELECT 1 FROM runs r JOIN workflows w ON w.id=r.workflow_id
                    WHERE r.id=?1 AND COALESCE(w.workspace_id,'default')=?3
               )",
            params![run, node, workspace],
        )?;
        if count != 1 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn authorize_wait_webhook(
        &self,
        run: i64,
        node: &str,
        credential: &WebhookCredential,
        now: i64,
    ) -> Result<()> {
        authorize(&self.connection, run, node, credential, now)
    }

    pub fn deliver_wait_webhook(
        &mut self,
        run: i64,
        node: &str,
        credential: &WebhookCredential,
        bytes: &[u8],
        now: i64,
    ) -> Result<()> {
        let event = credential.parse_event(bytes)?;
        let tx = self.write()?;
        authorize(&tx, run, node, credential, now)?;
        resume_wait_in_transaction(&tx, run, node, Some(event), now)?;
        tx.execute(
            "UPDATE wait_webhook_grants SET state='consumed' WHERE run_id=?1 AND node_id=?2 AND state='active'",
            params![run, node],
        )?;
        tx.commit()?;
        Ok(())
    }
}
