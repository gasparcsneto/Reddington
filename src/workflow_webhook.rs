//! Store for a revision-pinned, authenticated ingress to the local workflow queue.
mod payload;

use crate::model::{
    Admission, Error, MAX_JSON_REVISION, MAX_OPEN_RUNS, Result, Revision, StartRun, valid_id,
};
use crate::profile_routines::validate_ms;
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, encode, enqueue_run, open_run_count, revision};
pub use payload::MAX_BODY_BYTES;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub(crate) const SCHEMA_VERSION: i64 = 21;
pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_webhooks (
    id INTEGER PRIMARY KEY,
    endpoint TEXT NOT NULL UNIQUE,
    workflow_id TEXT NOT NULL,
    publication INTEGER NOT NULL,
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 9007199254740991),
    state TEXT NOT NULL CHECK(state IN ('paused','enabled','revoked')),
    verifier BLOB UNIQUE CHECK(length(verifier)=32),
    CHECK(state<>'enabled' OR verifier IS NOT NULL),
    CHECK(state<>'revoked' OR verifier IS NULL),
    FOREIGN KEY(workflow_id,publication) REFERENCES revisions(workflow_id,revision)
);
CREATE TABLE workflow_webhook_receipts (
    webhook INTEGER NOT NULL REFERENCES workflow_webhooks(id),
    key_digest BLOB NOT NULL CHECK(length(key_digest)=32),
    body_digest BLOB NOT NULL CHECK(length(body_digest)=32),
    run INTEGER NOT NULL UNIQUE REFERENCES runs(id),
    PRIMARY KEY(webhook,key_digest)
);
CREATE TABLE workflow_webhook_audit (
    id INTEGER PRIMARY KEY,
    webhook INTEGER NOT NULL REFERENCES workflow_webhooks(id),
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 9007199254740991),
    kind TEXT NOT NULL CHECK(kind IN ('create','enable','rotate','revoke','admit','backup_pause')),
    actor_ref TEXT,
    run INTEGER REFERENCES runs(id),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN 0 AND 253402300799999),
    CHECK((kind='admit')=(run IS NOT NULL)),
    CHECK((kind IN ('admit','backup_pause'))=(actor_ref IS NULL))
);
PRAGMA user_version=21;
";

/// A canonical unpadded base64url representation of 32 bytes. Kept in memory only.
pub struct WebhookCredential {
    token: Box<str>,
    verifier: [u8; 32],
}

impl WebhookCredential {
    pub fn issue() -> Result<Self> {
        use std::io::Read;

        let mut raw = [0; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut device| device.read_exact(&mut raw))
            .map_err(|_| Error::Storage("webhook credential generation unavailable".into()))?;
        let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut token = String::with_capacity(43);
        for chunk in raw.chunks(3) {
            let [a, b] = [chunk[0], chunk[1]];
            token.push(char::from(alphabet[usize::from(a >> 2)]));
            token.push(char::from(alphabet[usize::from(((a & 3) << 4) | (b >> 4))]));
            let third = chunk.get(2).copied().unwrap_or_default();
            token.push(char::from(
                alphabet[usize::from(((b & 15) << 2) | (third >> 6))],
            ));
            if chunk.len() == 3 {
                token.push(char::from(alphabet[usize::from(third & 63)]));
            }
        }
        Ok(Self {
            token: token.into(),
            verifier: Sha256::digest(raw).into(),
        })
    }

    /// Consume an issued credential for its one-time provisioning response.
    pub fn into_token(self) -> Box<str> {
        self.token
    }

    pub(crate) fn matches_verifier(&self, stored: &[u8]) -> bool {
        bool::from(self.verifier.as_slice().ct_eq(stored))
    }

    pub(crate) fn parse_event(&self, body: &[u8]) -> Result<Value> {
        payload::event(body, &self.token).map(Value::Object)
    }

    pub fn parse(token: &str) -> Result<Self> {
        if token.len() != 43 {
            return Err(Error::Forbidden);
        }
        let mut raw = [0_u8; 32];
        let mut bits = 0;
        let mut carry = 0_u16;
        let mut written = 0;
        for byte in token.bytes() {
            let digit = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'-' => 62,
                b'_' => 63,
                _ => return Err(Error::Forbidden),
            };
            carry = (carry << 6) | u16::from(digit);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                raw[written] = (carry >> bits) as u8;
                written += 1;
                carry &= (1 << bits) - 1;
            }
        }
        if carry != 0 {
            return Err(Error::Forbidden);
        }
        Ok(Self {
            token: token.into(),
            verifier: Sha256::digest(raw).into(),
        })
    }
}

/// Revalidate this authorization inside the admission transaction after reading the event.
pub struct WebhookAuthorization {
    endpoint: String,
    id: i64,
    generation: i64,
    credential: WebhookCredential,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct WorkflowWebhook {
    pub endpoint: String,
    pub workflow_id: String,
    pub publication: i64,
    pub generation: i64,
    pub state: String,
    pub credential_configured: bool,
}

#[derive(Serialize)]
pub struct WorkflowWebhookPage {
    pub items: Vec<WorkflowWebhook>,
    pub next_after: Option<String>,
}

pub enum WorkflowWebhookCommand<'a> {
    Enable,
    Rotate(&'a WebhookCredential),
    Revoke,
}

struct RegisteredWebhook {
    id: i64,
    metadata: WorkflowWebhook,
    verifier: Option<Vec<u8>>,
}

const METADATA: &str = "endpoint,workflow_id,publication,generation,state,verifier IS NOT NULL";

fn metadata(row: &Row<'_>) -> rusqlite::Result<WorkflowWebhook> {
    Ok(WorkflowWebhook {
        endpoint: row.get(0)?,
        workflow_id: row.get(1)?,
        publication: row.get(2)?,
        generation: row.get(3)?,
        state: row.get(4)?,
        credential_configured: row.get(5)?,
    })
}

fn find(db: &Connection, endpoint: &str) -> Result<RegisteredWebhook> {
    db.query_row(
        &format!("SELECT {METADATA},id,verifier FROM workflow_webhooks WHERE endpoint=?1"),
        [endpoint],
        |row| {
            Ok(RegisteredWebhook {
                id: row.get(6)?,
                metadata: metadata(row)?,
                verifier: row.get(7)?,
            })
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn validate_pin(db: &Connection, workflow_id: &str, publication: i64) -> Result<Revision> {
    if !valid_id(workflow_id) || !(1..=MAX_JSON_REVISION).contains(&publication) {
        return Err(Error::Invalid("invalid webhook publication".into()));
    }
    let pinned = revision(db, workflow_id, Some(publication))?;
    pinned.workflow.validate()?;
    Ok(pinned)
}

fn ensure_fresh_verifier(db: &Connection, credential: &WebhookCredential) -> Result<()> {
    let exists: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_webhooks WHERE verifier=?1)",
        [&credential.verifier],
        |row| row.get(0),
    )?;
    if exists {
        return Err(Error::Conflict("webhook credential unavailable".into()));
    }
    Ok(())
}

fn keep_credential_out_of_metadata(credential: &WebhookCredential, fields: &[&str]) -> Result<()> {
    if fields
        .iter()
        .any(|field| field.contains(&*credential.token))
    {
        return Err(Error::Invalid(
            "credential overlaps webhook metadata".into(),
        ));
    }
    Ok(())
}

fn record(
    db: &Connection,
    webhook: i64,
    generation: i64,
    kind: &str,
    actor: Option<&str>,
    run: Option<i64>,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO workflow_webhook_audit(webhook,generation,kind,actor_ref,run,recorded_ms)
                VALUES (?1,?2,?3,?4,?5,?6)",
        params![webhook, generation, kind, actor, run, now],
    )?;
    Ok(())
}

fn authenticate(
    db: &Connection,
    endpoint: &str,
    credential: &WebhookCredential,
) -> Result<RegisteredWebhook> {
    let registration = find(db, endpoint).map_err(|error| match error {
        Error::NotFound => Error::Forbidden,
        other => other,
    })?;
    let Some(stored) = registration.verifier.as_deref() else {
        return Err(Error::Forbidden);
    };
    if registration.metadata.state != "enabled"
        || !bool::from(stored.ct_eq(credential.verifier.as_slice()))
    {
        return Err(Error::Forbidden);
    }
    Ok(registration)
}

pub(crate) fn sanitize_backup(db: &mut Connection, now: i64) -> Result<bool> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute(
        "INSERT INTO workflow_webhook_audit(webhook,generation,kind,recorded_ms)
         SELECT id, MIN(generation+1,?1), 'backup_pause', ?2 FROM workflow_webhooks WHERE verifier IS NOT NULL",
        params![MAX_JSON_REVISION, validate_ms(now)?],
    )?;
    let wiped = tx.execute(
        "UPDATE workflow_webhooks SET state='paused',verifier=NULL,generation=MIN(generation+1,?1)
         WHERE verifier IS NOT NULL",
        [MAX_JSON_REVISION],
    )?;
    tx.commit()?;
    Ok(wiped != 0)
}

impl SqliteStore {
    pub fn workflow_webhooks(
        &self,
        access: SkillAccess<'_>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<WorkflowWebhookPage> {
        access.operator()?;
        if !(1..=32).contains(&limit) || after.is_some_and(|cursor| !valid_id(cursor)) {
            return Err(Error::Invalid("invalid webhook page".into()));
        }
        let mut items = self.connection.prepare(&format!(
            "SELECT {METADATA} FROM workflow_webhooks WHERE endpoint>?1 ORDER BY endpoint LIMIT ?2",
        ))?.query_map(params![after.unwrap_or_default(), limit+1], metadata)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut next_after = None;
        if items.len() > limit as usize {
            items.pop();
            next_after = items.last().map(|item| item.endpoint.clone());
        }
        Ok(WorkflowWebhookPage { items, next_after })
    }

    pub fn workflow_webhook(
        &self,
        access: SkillAccess<'_>,
        endpoint: &str,
    ) -> Result<WorkflowWebhook> {
        access.operator()?;
        Ok(find(&self.connection, endpoint)?.metadata)
    }

    pub fn create_workflow_webhook(
        &mut self,
        access: SkillAccess<'_>,
        endpoint: &str,
        workflow_id: &str,
        publication: i64,
        credential: &WebhookCredential,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<WorkflowWebhook> {
        let actor = access.operator()?;
        if !valid_id(endpoint) {
            return Err(Error::Invalid("invalid webhook endpoint".into()));
        }
        keep_credential_out_of_metadata(credential, &[endpoint, workflow_id, actor])?;
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        validate_pin(&tx, workflow_id, publication)?;
        ensure_fresh_verifier(&tx, credential)?;
        let id: i64 = tx.query_row(
            "INSERT INTO workflow_webhooks(endpoint,workflow_id,publication,generation,state,verifier)
             VALUES (?1,?2,?3,1,'paused',?4) ON CONFLICT(endpoint) DO NOTHING RETURNING id",
            params![endpoint,workflow_id,publication,credential.verifier], |row| row.get(0),
        ).optional()?.ok_or_else(|| Error::Conflict("webhook endpoint unavailable".into()))?;
        record(&tx, id, 1, "create", Some(actor), None, now)?;
        let metadata = find(&tx, endpoint)?.metadata;
        clock()?;
        tx.commit()?;
        Ok(metadata)
    }

    pub fn change_workflow_webhook(
        &mut self,
        access: SkillAccess<'_>,
        endpoint: &str,
        expected: i64,
        command: WorkflowWebhookCommand<'_>,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<WorkflowWebhook> {
        let actor = access.operator()?;
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let registration = find(&tx, endpoint)?;
        let metadata = &registration.metadata;
        let conflict = || Error::Conflict("webhook generation or state changed".into());
        if metadata.generation != expected
            || expected >= MAX_JSON_REVISION
            || metadata.state == "revoked"
        {
            return Err(conflict());
        }
        let (kind, state, verifier) = match command {
            WorkflowWebhookCommand::Enable
                if metadata.state == "paused" && metadata.credential_configured =>
            {
                validate_pin(&tx, &metadata.workflow_id, metadata.publication)?;
                ("enable", "enabled", registration.verifier)
            }
            WorkflowWebhookCommand::Rotate(credential) => {
                keep_credential_out_of_metadata(
                    credential,
                    &[endpoint, &metadata.workflow_id, actor],
                )?;
                ensure_fresh_verifier(&tx, credential)?;
                (
                    "rotate",
                    metadata.state.as_str(),
                    Some(credential.verifier.to_vec()),
                )
            }
            WorkflowWebhookCommand::Revoke => ("revoke", "revoked", None),
            _ => return Err(conflict()),
        };
        let generation = expected + 1;
        tx.execute(
            "UPDATE workflow_webhooks SET generation=?1,state=?2,verifier=?3 WHERE id=?4",
            params![generation, state, verifier, registration.id],
        )?;
        record(
            &tx,
            registration.id,
            generation,
            kind,
            Some(actor),
            None,
            now,
        )?;
        let metadata = find(&tx, endpoint)?.metadata;
        clock()?;
        tx.commit()?;
        Ok(metadata)
    }

    pub fn authorize_workflow_webhook(
        &self,
        enabled: bool,
        endpoint: &str,
        credential: WebhookCredential,
    ) -> Result<WebhookAuthorization> {
        if !enabled || !valid_id(endpoint) {
            return Err(Error::Forbidden);
        }
        let registration = authenticate(&self.connection, endpoint, &credential)?;
        Ok(WebhookAuthorization {
            endpoint: endpoint.into(),
            id: registration.id,
            generation: registration.metadata.generation,
            credential,
        })
    }

    pub fn admit_workflow_webhook(
        &mut self,
        enabled: bool,
        auth: &WebhookAuthorization,
        key: &str,
        body: &[u8],
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<Admission> {
        if !enabled {
            return Err(Error::Forbidden);
        }
        let payload = payload::prepare(&auth.endpoint, &auth.credential.token, key, body)?;
        let tx = self.write()?;
        let registration = authenticate(&tx, &auth.endpoint, &auth.credential)?;
        if registration.id != auth.id || registration.metadata.generation != auth.generation {
            return Err(Error::Forbidden);
        }
        let webhook = registration.metadata;
        let receipt: Option<(i64, Vec<u8>)> = tx.query_row(
            "SELECT run,body_digest FROM workflow_webhook_receipts WHERE webhook=?1 AND key_digest=?2",
            params![auth.id,payload.key_digest], |row| Ok((row.get(0)?, row.get(1)?)),
        ).optional()?;
        if let Some((run_id, digest)) = receipt {
            if !bool::from(digest.ct_eq(payload.body_digest.as_slice())) {
                return Err(Error::Conflict(
                    "webhook key already has another event".into(),
                ));
            }
            return Ok(Admission {
                run_id,
                revision: webhook.publication,
                reused: true,
            });
        }
        if open_run_count(&tx)? >= MAX_OPEN_RUNS {
            return Err(Error::Capacity);
        }
        let pinned = validate_pin(&tx, &webhook.workflow_id, webhook.publication)?;
        let now = validate_ms(clock()?)?;
        let request = StartRun {
            stop_after: None,
            workflow_id: webhook.workflow_id,
            revision: Some(webhook.publication),
            input: payload.input,
            idempotency_key: None,
        };
        let run_id = enqueue_run(&tx, &request, &pinned, &encode(&request.input)?, now, None)?;
        crate::workflow_static_data::admit(&tx, run_id, &pinned.workflow)?;
        tx.execute("INSERT INTO workflow_webhook_receipts(webhook,key_digest,body_digest,run) VALUES (?1,?2,?3,?4)",
                   params![auth.id,payload.key_digest,payload.body_digest,run_id])?;
        record(
            &tx,
            auth.id,
            auth.generation,
            "admit",
            None,
            Some(run_id),
            now,
        )?;
        tx.commit()?;
        Ok(Admission {
            run_id,
            revision: pinned.revision,
            reused: false,
        })
    }
}
