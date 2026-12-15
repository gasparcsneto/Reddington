//! Durable, recipient-scoped receipts for transient shared-memory inference.
use crate::agent::MemoryNote;
use crate::memory_sharing::{MemoryMember, SharedMemory, share_id, shared_memory_for_turn};
use crate::model::{Error, Result, valid_id};
use crate::model_turns::{
    MAX_MODEL_INPUT_BYTES, MAX_MODEL_OUTPUT_BYTES, MODEL_TURN_WINDOW_MS, ModelFinish, ModelOutput,
    ModelTurnLogin, ModelTurnPolicy, ModelTurnStop, ModelUsage, PROVIDER,
};
use crate::sqlite::{SqliteStore, check_scope, decode, encode};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub(crate) const SCHEMA_VERSION: i64 = 13;
pub(crate) const SCHEMA: &str = "
CREATE TABLE shared_model_turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    recipient_digest BLOB NOT NULL CHECK(length(recipient_digest)=32),
    session TEXT NOT NULL,
    request_key TEXT NOT NULL,
    request_digest BLOB NOT NULL CHECK(length(request_digest)=32),
    login_digest BLOB NOT NULL CHECK(length(login_digest)=32),
    config_id TEXT NOT NULL,
    provenance TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
    finished_ms INTEGER CHECK(finished_ms>=created_ms),
    state TEXT NOT NULL CHECK(state IN ('running','succeeded','cancelled','failed','interrupted')),
    completion TEXT,
    reason TEXT,
    UNIQUE(recipient_digest,session,request_key),
    CHECK ((state='running')=(finished_ms IS NULL)),
    CHECK ((state='succeeded')=(completion IS NOT NULL)),
    CHECK ((state IN ('cancelled','failed','interrupted'))=(reason IS NOT NULL))
);
CREATE INDEX shared_model_turns_deadline ON shared_model_turns(deadline_ms) WHERE state='running';
PRAGMA user_version=13;
";

pub struct SharedTurnLogin<'a> {
    pub model: ModelTurnLogin<'a>,
    pub recipient: &'a MemoryMember,
    pub configured: &'a [MemoryMember],
}

impl SharedTurnLogin<'_> {
    fn scope(&self) -> Result<[u8; 32]> {
        self.model.access.require_profile(self.model.profile)?;
        self.recipient.require_current(self.configured)?;
        if self.recipient.profile != self.model.profile {
            return Err(Error::Forbidden);
        }
        let mut hash = Sha256::new();
        hash.update(b"reddington:shared-model-recipient:v1\n");
        hash.update(encode(self.recipient)?);
        Ok(hash.finalize().into())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharedTurnRequest {
    pub request_key: String,
    pub input: String,
    pub grant_id: String,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SharedTurnProvenance {
    pub grant_id: String,
    pub owner: String,
    pub key: String,
    pub revision: String,
    pub expires_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct SharedTurnCompletion {
    pub finish: ModelFinish,
    pub usage: Option<ModelUsage>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SharedModelTurn {
    pub id: i64,
    pub profile: String,
    pub session: String,
    pub request_key: String,
    pub provider: &'static str,
    pub config_id: String,
    pub provenance: SharedTurnProvenance,
    pub created_ms: i64,
    pub deadline_ms: i64,
    pub finished_ms: Option<i64>,
    pub state: String,
    pub completion: Option<SharedTurnCompletion>,
    pub reason: Option<String>,
}

pub struct SharedTurnDispatch {
    pub receipt: SharedModelTurn,
    pub input: String,
    pub memory: MemoryNote,
}

pub enum SharedTurnAdmission {
    Admitted(SharedTurnDispatch),
    Existing(SharedModelTurn),
}

fn find(
    db: &Connection,
    scope: &[u8; 32],
    profile: &str,
    session: &str,
    key: &str,
) -> Result<Option<(Vec<u8>, SharedModelTurn)>> {
    let saved = db
        .query_row(
            "SELECT id,request_digest,config_id,provenance,created_ms,deadline_ms,
                finished_ms,state,completion,reason FROM shared_model_turns
         WHERE recipient_digest=?1 AND session=?2 AND request_key=?3",
            params![scope, session, key],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, String>(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get::<_, Option<String>>(8)?,
                    r.get(9)?,
                ))
            },
        )
        .optional()?;
    saved
        .map(
            |(
                id,
                digest,
                config_id,
                provenance,
                created_ms,
                deadline_ms,
                finished_ms,
                state,
                completion,
                reason,
            )| {
                Ok((
                    digest,
                    SharedModelTurn {
                        id,
                        profile: profile.into(),
                        session: session.into(),
                        request_key: key.into(),
                        provider: PROVIDER,
                        config_id,
                        provenance: decode(&provenance)?,
                        created_ms,
                        deadline_ms,
                        finished_ms,
                        state,
                        completion: completion.as_deref().map(decode).transpose()?,
                        reason,
                    },
                ))
            },
        )
        .transpose()
}

impl SqliteStore {
    pub fn admit_shared_model_turn(
        &mut self,
        login: &SharedTurnLogin<'_>,
        session: &str,
        request: SharedTurnRequest,
        policy: ModelTurnPolicy<'_>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<SharedTurnAdmission> {
        let profile = login.model.profile;
        let scope = login.scope()?;
        check_scope(profile, session)?;
        if !policy.granted {
            return Err(Error::Forbidden);
        }
        if !valid_id(&request.request_key)
            || !valid_id(policy.config_id)
            || request.input.trim().is_empty()
            || request.input.len() > MAX_MODEL_INPUT_BYTES
        {
            return Err(Error::Invalid("invalid shared model turn request".into()));
        }
        if !share_id(&request.grant_id) {
            return Err(Error::NotFound);
        }
        let mut digest = Sha256::new();
        digest.update(b"reddington:shared-model-turn:v1\n");
        digest.update(encode(&request)?);
        let fingerprint: [u8; 32] = digest.finalize().into();
        let tx = self.write()?;
        let now = clock()?;
        if let Some((previous, receipt)) =
            find(&tx, &scope, profile, session, &request.request_key)?
        {
            if previous != fingerprint {
                return Err(Error::Conflict(
                    "shared model turn key already has a different request".into(),
                ));
            }
            return Ok(SharedTurnAdmission::Existing(receipt));
        }
        let SharedMemory { share, value } = shared_memory_for_turn(
            &tx,
            login.recipient,
            login.configured,
            &request.grant_id,
            now,
        )?;
        if !policy.slot_reserved {
            return Err(Error::Capacity);
        }
        // The grant deadline is at or before the pinned note deadline.
        let deadline_ms = now
            .saturating_add(MODEL_TURN_WINDOW_MS)
            .min(share.expires_ms);
        let provenance = SharedTurnProvenance {
            grant_id: share.id,
            owner: share.owner,
            key: share.key.clone(),
            revision: share.revision,
            expires_ms: share.expires_ms,
        };
        tx.execute(
            "INSERT INTO shared_model_turns(recipient_digest,session,request_key,request_digest,
                    login_digest,config_id,provenance,created_ms,deadline_ms,state)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,'running')",
            params![
                scope,
                session,
                request.request_key,
                fingerprint,
                login.model.digest(),
                policy.config_id,
                encode(&provenance)?,
                now,
                deadline_ms
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(SharedTurnAdmission::Admitted(SharedTurnDispatch {
            receipt: SharedModelTurn {
                id,
                profile: profile.into(),
                session: session.into(),
                request_key: request.request_key,
                provider: PROVIDER,
                config_id: policy.config_id.into(),
                provenance,
                created_ms: now,
                deadline_ms,
                finished_ms: None,
                state: "running".into(),
                completion: None,
                reason: None,
            },
            input: request.input,
            memory: MemoryNote {
                key: share.key,
                value,
                updated_ms: share.updated_ms,
                expires_ms: Some(share.expires_ms),
            },
        }))
    }

    pub fn shared_model_turn(
        &self,
        login: &SharedTurnLogin<'_>,
        session: &str,
        key: &str,
    ) -> Result<SharedModelTurn> {
        let scope = login.scope()?;
        check_scope(login.model.profile, session)?;
        if !valid_id(key) {
            return Err(Error::Invalid("invalid shared model turn key".into()));
        }
        find(&self.connection, &scope, login.model.profile, session, key)?
            .map(|(_, turn)| turn)
            .ok_or(Error::NotFound)
    }

    pub fn complete_shared_model_turn(
        &mut self,
        login: &SharedTurnLogin<'_>,
        id: i64,
        output: ModelOutput,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        let scope = login.scope()?;
        if output.text.len() > MAX_MODEL_OUTPUT_BYTES {
            return Err(Error::Invalid("model output exceeds 64 KiB".into()));
        }
        let completion = encode(&SharedTurnCompletion {
            finish: output.finish,
            usage: output.usage,
        })?;
        let tx = self.write()?;
        let now = clock()?;
        let changed = tx.execute(
            "UPDATE shared_model_turns SET state='succeeded',finished_ms=?1,completion=?2
                    WHERE id=?3 AND recipient_digest=?4 AND login_digest=?5 AND state='running'
                      AND created_ms<=?1 AND deadline_ms>?1",
            params![now, completion, id, scope, login.model.digest()],
        )?;
        if changed != 1 {
            return Err(Error::StaleLease);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn stop_shared_model_turn(&self, id: i64, stop: ModelTurnStop, now: i64) -> Result<()> {
        let (state, reason) = stop.terminal();
        if self.connection.execute(
            "UPDATE shared_model_turns SET state=?1,reason=?2,finished_ms=?3
                     WHERE id=?4 AND state='running' AND created_ms<=?3",
            params![state, reason, now, id],
        )? != 1
        {
            return Err(Error::StaleLease);
        }
        Ok(())
    }

    pub fn recover_shared_model_turns(&self, now: i64) -> Result<usize> {
        Ok(self.connection.execute(
            "UPDATE shared_model_turns SET state='interrupted',reason='deadline_elapsed',
            finished_ms=?1 WHERE state='running' AND deadline_ms<=?1",
            [now],
        )?)
    }
}
