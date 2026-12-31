//! A grant to resume one sleeping step without a Studio session.
use crate::model::{Error, Payload, Result, valid_id};
use crate::sqlite::{SqliteStore, decode, encode};
use crate::workflow_wait::resume_wait_in_transaction;
use crate::workflow_webhook::WebhookCredential;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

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
    let has_response: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('wait_webhook_grants') WHERE name='response_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_response {
        tx.execute_batch("ALTER TABLE wait_webhook_grants ADD COLUMN response_json TEXT;")?;
    }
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

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WaitWebhookReply {
    pub status: u16,
    pub body: Option<Payload>,
}

impl Default for WaitWebhookReply {
    fn default() -> Self {
        Self {
            status: 204,
            body: None,
        }
    }
}

impl WaitWebhookReply {
    fn validate(&self) -> Result<()> {
        match (self.status, &self.body) {
            (204, None) => Ok(()),
            (200 | 202, Some(response)) if encode(response)?.len() <= 4096 => {
                crate::workflow_nodes::reject_secret_value(&serde_json::json!(response)).map_err(
                    |_| Error::Invalid("the callback response cannot contain a secret".into()),
                )
            }
            _ => Err(Error::Invalid("invalid wait webhook response".into())),
        }
    }
}

pub struct WaitWebhookOptions {
    pub ttl_ms: i64,
    pub response: WaitWebhookReply,
}

fn authorize(
    db: &Connection,
    run: i64,
    node: &str,
    credential: &WebhookCredential,
    now: i64,
) -> Result<WaitWebhookReply> {
    let found: Option<(Vec<u8>, Option<String>)> = db
        .query_row(
            "SELECT g.verifier,g.response_json FROM wait_webhook_grants g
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
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (_, response) = found
        .filter(|(stored, _)| credential.matches_verifier(stored))
        .ok_or(Error::Forbidden)?;
    let reply: WaitWebhookReply = response
        .as_deref()
        .map(decode)
        .transpose()?
        .unwrap_or_default();
    reply.validate()?;
    Ok(reply)
}

impl SqliteStore {
    pub fn grant_wait_webhook(
        &mut self,
        run: i64,
        node: &str,
        workspace: &str,
        verifier: &[u8; 32],
        options: WaitWebhookOptions,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<WaitWebhookGrant> {
        let WaitWebhookOptions { ttl_ms, response } = options;
        if !valid_id(node) || !valid_id(workspace) || !(1_000..=MAX_TTL_MS).contains(&ttl_ms) {
            return Err(Error::Invalid("invalid wait webhook grant".into()));
        }
        response.validate()?;
        let response = encode(&response)?;
        // The operator submits a verifier. Check the bounded reply for its
        // canonical credential, including a credential embedded in a string.
        if response
            .as_bytes()
            .windows(43)
            .filter_map(|part| std::str::from_utf8(part).ok())
            .filter_map(|part| WebhookCredential::parse(part).ok())
            .any(|candidate| candidate.matches_verifier(verifier))
        {
            return Err(Error::Invalid(
                "the callback response cannot contain its credential".into(),
            ));
        }
        let tx = self.write()?;
        let now = clock()?;
        let expires_ms = now
            .checked_add(ttl_ms)
            .ok_or_else(|| Error::Invalid("invalid wait webhook deadline".into()))?;
        let granted_until: Option<i64> = tx
            .query_row(
                "INSERT OR IGNORE INTO wait_webhook_grants
                     (run_id,node_id,epoch,workspace_id,verifier,state,expires_ms,response_json)
                 SELECT t.run_id,t.node_id,t.epoch,?3,?4,'active',MIN(?5, COALESCE(t.wake_ms,?5)),?8
                 FROM workflow_wait_timers t
                 JOIN steps s ON s.run_id=t.run_id AND s.node_id=t.node_id AND s.epoch=t.epoch
                 JOIN runs r ON r.id=t.run_id
                 JOIN workflows w ON w.id=r.workflow_id
                 WHERE t.run_id=?1 AND t.node_id=?2 AND COALESCE(w.workspace_id,'default')=?3
                   AND t.state='pending' AND t.signal=1 AND (t.wake_ms IS NULL OR t.wake_ms>?7)
                   AND s.state='sleeping' AND r.state='running'
                   AND (SELECT COUNT(*) FROM wait_webhook_grants WHERE run_id=?1 AND node_id=?2) < ?6
                 RETURNING expires_ms",
                params![run, node, workspace, verifier, expires_ms, MAX_GRANTS_PER_WAIT, now, response],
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
        authorize(&self.connection, run, node, credential, now).map(drop)
    }

    pub fn deliver_wait_webhook(
        &mut self,
        run: i64,
        node: &str,
        credential: &WebhookCredential,
        bytes: &[u8],
        clock: impl FnOnce() -> i64,
    ) -> Result<WaitWebhookReply> {
        let event = credential.parse_event(bytes)?;
        let tx = self.write()?;
        let now = clock();
        let response = authorize(&tx, run, node, credential, now)?;
        resume_wait_in_transaction(&tx, run, node, Some(event), now)?;
        tx.execute(
            "UPDATE wait_webhook_grants SET state='consumed' WHERE run_id=?1 AND node_id=?2 AND state='active'",
            params![run, node],
        )?;
        tx.commit()?;
        Ok(response)
    }
}
