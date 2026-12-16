//! Durable admission and completion for profile-scoped local model turns.
use crate::agent::MemoryNote;
pub use crate::agent::RecalledMemory;
use crate::context_routing::{ContextRoute, ContextRouteReceipt};
use crate::model::{Error, Result, valid_id};
use crate::skills::{SkillAccess, SkillAttachment, SkillSelection};
use crate::sqlite::{SqliteStore, check_scope, decode, encode, memory_note};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const PROVIDER: &str = "llama-local";
pub const MAX_MODEL_INPUT_BYTES: usize = 4_096;
pub const MAX_MODEL_OUTPUT_BYTES: usize = 65_536;
pub const MODEL_TURN_WINDOW_MS: i64 = 45_000;

pub(crate) const SCHEMA: &str = "
CREATE TABLE model_turns (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    profile TEXT NOT NULL,
    session TEXT NOT NULL,
    request_key TEXT NOT NULL,
    request_digest BLOB NOT NULL CHECK(length(request_digest)=32),
    login_digest BLOB NOT NULL CHECK(length(login_digest)=32),
    provider TEXT NOT NULL,
    config_id TEXT NOT NULL,
    context TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
    finished_ms INTEGER CHECK(finished_ms>=created_ms),
    state TEXT NOT NULL CHECK(state IN ('running','succeeded','cancelled','failed','interrupted')),
    result TEXT,
    reason TEXT,
    UNIQUE(profile,session,request_key),
    CHECK ((state='running')=(finished_ms IS NULL)),
    CHECK ((state='succeeded')=(result IS NOT NULL)),
    CHECK ((state IN ('cancelled','failed','interrupted'))=(reason IS NOT NULL))
);
CREATE INDEX model_turns_deadline ON model_turns(deadline_ms) WHERE state='running';
PRAGMA user_version=9;
";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelTurnRequest {
    pub request_key: String,
    pub input: String,
    pub recall_key: Option<String>,
    pub skill: Option<SkillSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_route: Option<String>,
}

impl ModelTurnRequest {
    fn fingerprint(&self, route_digest: Option<&str>) -> Result<[u8; 32]> {
        if !valid_id(&self.request_key)
            || self.input.trim().is_empty()
            || self.input.len() > MAX_MODEL_INPUT_BYTES
            || self.recall_key.as_deref().is_some_and(|key| !valid_id(key))
            || self
                .context_route
                .as_deref()
                .is_some_and(|task| !valid_id(task))
            || (self.context_route.is_some() && (self.skill.is_some() || self.recall_key.is_some()))
        {
            return Err(Error::Invalid("invalid model turn request".into()));
        }
        if let Some(selection) = &self.skill {
            selection.validate()?;
        }
        let mut digest = Sha256::new();
        digest.update(b"reddington:model-turn:v1\n");
        digest.update(PROVIDER.as_bytes());
        digest.update(b"\n");
        digest.update(encode(self)?.as_bytes());
        if let Some(route_digest) = route_digest {
            digest.update(b"\ncontext-route:\n");
            digest.update(route_digest.as_bytes());
        }
        Ok(digest.finalize().into())
    }
}

/// Supplied by the live-session boundary, never from the user's request body.
pub struct ModelTurnLogin<'a> {
    pub access: SkillAccess<'a>,
    pub profile: &'a str,
    pub scope_nonce: &'a [u8; 32],
}

impl ModelTurnLogin<'_> {
    pub(crate) fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        digest.update(b"reddington:model-turn-login:v1\n");
        digest.update(self.scope_nonce);
        digest.finalize().into()
    }
}

pub struct ModelTurnPolicy<'a> {
    pub config_id: &'a str,
    pub granted: bool,
    pub slot_reserved: bool,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelTurnContext {
    pub skill: Option<SkillSelection>,
    pub memory: Option<RecalledMemory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_route: Option<ContextRouteReceipt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelFinish {
    Stop,
    Length,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelUsage {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
}

#[derive(Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct ModelOutput {
    pub text: String,
    pub finish: ModelFinish,
    pub usage: Option<ModelUsage>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ModelTurn {
    pub id: i64,
    pub profile: String,
    pub session: String,
    pub request_key: String,
    pub provider: String,
    pub config_id: String,
    pub context: ModelTurnContext,
    pub created_ms: i64,
    pub deadline_ms: i64,
    pub finished_ms: Option<i64>,
    pub state: String,
    pub result: Option<ModelOutput>,
    pub reason: Option<String>,
}

/// Private dispatch data. Only the receipt is stored or available to history.
pub struct ModelTurnDispatch {
    pub receipt: ModelTurn,
    pub input: String,
    pub memory: Option<Box<MemoryNote>>,
    pub skill: Option<SkillAttachment>,
}

pub enum ModelTurnAdmission {
    Admitted(ModelTurnDispatch),
    Existing(ModelTurn),
}

#[derive(Clone, Copy)]
pub enum ModelTurnStop {
    Disconnected,
    SessionEnded,
    Timeout,
    ProviderFailed,
    InvalidOutput,
    ContextLimit,
    ContextUnverified,
}

impl ModelTurnStop {
    pub fn code(self) -> &'static str {
        self.terminal().1
    }

    pub(crate) fn terminal(self) -> (&'static str, &'static str) {
        match self {
            Self::Disconnected => ("cancelled", "disconnected"),
            Self::SessionEnded => ("cancelled", "session_ended"),
            Self::Timeout => ("failed", "timeout"),
            Self::ProviderFailed => ("failed", "provider_failed"),
            Self::InvalidOutput => ("failed", "invalid_output"),
            Self::ContextLimit => ("failed", "context_limit"),
            Self::ContextUnverified => ("failed", "context_unverified"),
        }
    }
}

fn find_turn(
    connection: &Connection,
    profile: &str,
    session: &str,
    request_key: &str,
) -> Result<Option<(Vec<u8>, ModelTurn)>> {
    let row = connection
        .query_row(
            "SELECT id,request_digest,provider,config_id,context,created_ms,deadline_ms,
                finished_ms,state,result,reason
         FROM model_turns WHERE profile=?1 AND session=?2 AND request_key=?3",
            params![profile, session, request_key],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get::<_, String>(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get(10)?,
                ))
            },
        )
        .optional()?;
    let Some((
        id,
        digest,
        provider,
        config_id,
        context,
        created_ms,
        deadline_ms,
        finished_ms,
        state,
        result,
        reason,
    )) = row
    else {
        return Ok(None);
    };
    Ok(Some((
        digest,
        ModelTurn {
            id,
            profile: profile.into(),
            session: session.into(),
            request_key: request_key.into(),
            provider,
            config_id,
            context: decode(&context)?,
            created_ms,
            deadline_ms,
            finished_ms,
            state,
            result: result.as_deref().map(decode).transpose()?,
            reason,
        },
    )))
}

impl SqliteStore {
    pub fn admit_model_turn(
        &mut self,
        login: ModelTurnLogin<'_>,
        session: &str,
        request: ModelTurnRequest,
        policy: ModelTurnPolicy<'_>,
        live_clock: impl FnOnce() -> Result<i64>,
    ) -> Result<ModelTurnAdmission> {
        self.admit_model_turn_with_route(login, session, request, policy, None, live_clock)
    }

    pub fn admit_model_turn_with_route(
        &mut self,
        login: ModelTurnLogin<'_>,
        session: &str,
        request: ModelTurnRequest,
        policy: ModelTurnPolicy<'_>,
        route: Option<&ContextRoute>,
        live_clock: impl FnOnce() -> Result<i64>,
    ) -> Result<ModelTurnAdmission> {
        let profile = login.profile;
        login.access.require_profile(profile)?;
        if !policy.granted {
            return Err(Error::Forbidden);
        }
        check_scope(profile, session)?;
        if !valid_id(policy.config_id) {
            return Err(Error::Invalid("invalid model configuration ID".into()));
        }
        if request.context_route.as_deref() != route.map(|route| route.task.as_str())
            || route.is_some_and(|route| route.profile != profile)
        {
            return Err(Error::Forbidden);
        }
        if let Some(route) = route {
            route.validate()?;
        }
        let route_digest = route.map(ContextRoute::digest).transpose()?;
        let fingerprint = request.fingerprint(route_digest.as_deref())?;
        let skill_selection = route
            .and_then(|route| route.skill.as_ref())
            .or(request.skill.as_ref());
        let memory_key = route
            .and_then(|route| route.recall_key.as_deref())
            .or(request.recall_key.as_deref());
        let tx = self.write()?;
        let now = live_clock()?;
        let authorized_skill = skill_selection
            .map(|selection| selection.admit(&tx, login.access, profile))
            .transpose()?;
        if let Some((fingerprint_before, receipt)) =
            find_turn(&tx, profile, session, &request.request_key)?
        {
            if fingerprint_before != fingerprint {
                return Err(Error::Conflict(
                    "model turn key already has a different request".into(),
                ));
            }
            return Ok(ModelTurnAdmission::Existing(receipt));
        }
        if !policy.slot_reserved {
            return Err(Error::Capacity);
        }
        let deadline_ms = now
            .checked_add(MODEL_TURN_WINDOW_MS)
            .ok_or_else(|| Error::Invalid("invalid model turn deadline".into()))?;
        let skill = authorized_skill
            .map(|admission| admission.attach(&tx, login.access))
            .transpose()?;
        let memory = memory_key
            .map(|key| memory_note(&tx, profile, key, now)?.ok_or(Error::NotFound))
            .transpose()?;
        let context_route = route
            .zip(route_digest)
            .map(|(route, digest)| route.receipt(digest, skill.as_ref(), memory.as_ref()))
            .transpose()?;
        let context = ModelTurnContext {
            skill: skill_selection.cloned(),
            memory: memory.as_ref().map(RecalledMemory::from),
            context_route,
        };
        tx.execute(
            "INSERT INTO model_turns(profile,session,request_key,request_digest,login_digest,
                 provider,config_id,context,created_ms,deadline_ms,state)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'running')",
            params![
                profile,
                session,
                request.request_key,
                fingerprint,
                login.digest(),
                PROVIDER,
                policy.config_id,
                encode(&context)?,
                now,
                deadline_ms
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(ModelTurnAdmission::Admitted(ModelTurnDispatch {
            receipt: ModelTurn {
                id,
                profile: profile.into(),
                session: session.into(),
                request_key: request.request_key,
                provider: PROVIDER.into(),
                config_id: policy.config_id.into(),
                context,
                created_ms: now,
                deadline_ms,
                finished_ms: None,
                state: "running".into(),
                result: None,
                reason: None,
            },
            input: request.input,
            memory: memory.map(Box::new),
            skill,
        }))
    }

    pub fn model_turn(
        &self,
        access: SkillAccess<'_>,
        profile: &str,
        session: &str,
        request_key: &str,
    ) -> Result<ModelTurn> {
        access.require_profile(profile)?;
        check_scope(profile, session)?;
        if !valid_id(request_key) {
            return Err(Error::Invalid("invalid model turn request key".into()));
        }
        find_turn(&self.connection, profile, session, request_key)?
            .map(|(_, receipt)| receipt)
            .ok_or(Error::NotFound)
    }

    pub fn complete_model_turn(
        &mut self,
        login: ModelTurnLogin<'_>,
        id: i64,
        output: ModelOutput,
        live_clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        login.access.require_profile(login.profile)?;
        if output.text.len() > MAX_MODEL_OUTPUT_BYTES {
            return Err(Error::Invalid("model output exceeds 64 KiB".into()));
        }
        let encoded = encode(&output)?;
        let tx = self.write()?;
        let now = live_clock()?;
        let changed = tx.execute(
            "UPDATE model_turns SET state='succeeded',finished_ms=?1,result=?2
             WHERE id=?3 AND profile=?4 AND login_digest=?5 AND state='running'
               AND created_ms<=?1 AND deadline_ms>?1",
            params![now, encoded, id, login.profile, login.digest()],
        )?;
        if changed != 1 {
            return Err(Error::StaleLease);
        }
        tx.commit()?;
        Ok(())
    }

    /// The supervisor can stop its attempt after login revocation or stream closure.
    pub fn stop_model_turn(&self, id: i64, stop: ModelTurnStop, now: i64) -> Result<()> {
        let (state, reason) = stop.terminal();
        let changed = self.connection.execute(
            "UPDATE model_turns SET state=?1,reason=?2,finished_ms=?3
             WHERE id=?4 AND state='running' AND created_ms<=?3",
            params![state, reason, now, id],
        )?;
        if changed != 1 {
            return Err(Error::StaleLease);
        }
        Ok(())
    }

    /// Expire attempts left behind by a supervisor without redispatching them.
    pub fn recover_model_turns(&self, now: i64) -> Result<usize> {
        Ok(self.connection.execute(
            "UPDATE model_turns SET state='interrupted',reason='deadline_elapsed',finished_ms=?1
             WHERE state='running' AND deadline_ms<=?1",
            [now],
        )?)
    }
}
