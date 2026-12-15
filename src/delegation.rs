//! Durable reservations for explicitly approved, profile-local pure tasks.
use crate::agent::{ToolDescriptor, ToolRegistry};
use crate::model::{Error, Result, valid_id};
use crate::model_turns::ModelTurnLogin;
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, check_scope, decode, encode};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::time::Instant;

pub(crate) const SCHEMA_VERSION: i64 = 15;
pub(crate) const SCHEMA: &str = "
CREATE TABLE agent_delegations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent INTEGER NOT NULL REFERENCES model_turns(id),
    profile TEXT NOT NULL,
    login_digest BLOB NOT NULL CHECK(length(login_digest)=32),
    request_key TEXT NOT NULL,
    request_digest BLOB NOT NULL CHECK(length(request_digest)=32),
    tool TEXT NOT NULL CHECK(tool IN ('math.sum','text.uppercase')),
    manifest TEXT NOT NULL CHECK(length(manifest)=64),
    created_ms INTEGER NOT NULL,
    deadline_ms INTEGER NOT NULL CHECK(deadline_ms>created_ms),
    ready_ms INTEGER NOT NULL,
    epoch INTEGER NOT NULL DEFAULT 0 CHECK(epoch BETWEEN 0 AND 2),
    lease_until INTEGER,
    finished_ms INTEGER CHECK(finished_ms>=created_ms),
    state TEXT NOT NULL CHECK(state IN ('queued','running','succeeded','failed','cancelled','interrupted')),
    reason TEXT,
    UNIQUE(parent,login_digest,request_key),
    CHECK((state='running')=(lease_until IS NOT NULL)),
    CHECK((state IN ('queued','running'))=(finished_ms IS NULL))
);
CREATE UNIQUE INDEX delegation_one_worker ON agent_delegations(state) WHERE state='running';
CREATE UNIQUE INDEX delegation_one_profile ON agent_delegations(profile) WHERE state IN ('queued','running');
CREATE INDEX delegation_active ON agent_delegations(created_ms,id) WHERE state IN ('queued','running');
CREATE INDEX delegation_retention ON agent_delegations(created_ms,id) WHERE finished_ms IS NOT NULL;
CREATE TABLE agent_delegation_payloads (
    job INTEGER PRIMARY KEY REFERENCES agent_delegations(id) ON DELETE CASCADE,
    argument TEXT,
    result TEXT,
    expires_ms INTEGER,
    CHECK((argument IS NOT NULL AND result IS NULL AND expires_ms IS NULL)
       OR (argument IS NULL AND result IS NOT NULL AND expires_ms IS NOT NULL))
);
CREATE TABLE agent_delegation_events (
    seq INTEGER PRIMARY KEY,
    job INTEGER NOT NULL REFERENCES agent_delegations(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    time_ms INTEGER NOT NULL
);
CREATE INDEX delegation_events_job ON agent_delegation_events(job,seq);
PRAGMA user_version=15;
";

const WINDOW: i64 = 30_000;
const LEASE: i64 = 5_000;
const BACKOFF: i64 = 250;
const RESULT_TTL: i64 = 300_000;
const RECEIPT_TTL: i64 = 86_400_000;
const ACTIVE_LIMIT: usize = 4;
const PARENT_LIMIT: u32 = 2;
const ATTEMPTS: u32 = 2;

#[derive(Clone)]
pub struct DelegationScope {
    profile: String,
    parent_digest: [u8; 32],
    digest: [u8; 32],
    expires: Option<Instant>,
}

impl DelegationScope {
    /// Derive from a profile login through the trusted session boundary.
    pub fn from_login(login: &ModelTurnLogin<'_>) -> Result<Self> {
        if !matches!(login.access, SkillAccess::Profile(profile) if profile == login.profile)
            || !valid_id(login.profile)
        {
            return Err(Error::Forbidden);
        }
        let mut hash = Sha256::new();
        hash.update(b"reddington:delegation-login:v1\n");
        hash.update(login.scope_nonce);
        Ok(Self {
            profile: login.profile.into(),
            parent_digest: login.digest(),
            digest: hash.finalize().into(),
            expires: None,
        })
    }

    pub fn expires_at(mut self, deadline: Instant) -> Self {
        self.expires = Some(deadline);
        self
    }

    fn active(&self) -> bool {
        self.expires
            .is_none_or(|deadline| Instant::now() < deadline)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DelegationTool {
    #[serde(rename = "math.sum")]
    Sum,
    #[serde(rename = "text.uppercase")]
    Uppercase,
}

impl DelegationTool {
    pub const ALL: [Self; 2] = [Self::Sum, Self::Uppercase];

    pub fn id(self) -> &'static str {
        match self {
            Self::Sum => "math.sum",
            Self::Uppercase => "text.uppercase",
        }
    }

    pub fn descriptor(self) -> Result<ToolDescriptor> {
        ToolRegistry::local()
            .list()
            .into_iter()
            .find(|tool| {
                tool.id == self.id()
                    && tool.plugin == "core"
                    && tool.manifest_version == 1
                    && tool.effect == "pure"
                    && tool.permission == "local:pure"
            })
            .ok_or_else(|| Error::Storage("delegation tool is unavailable".into()))
    }

    pub fn manifest(self) -> Result<String> {
        let descriptor = self.descriptor()?;
        let mut hash = Sha256::new();
        hash.update(b"reddington:delegation-tool:core-executor-v1\n");
        hash.update(encode(&serde_json::to_value(descriptor).map_err(
            |_| Error::Storage("delegation manifest unavailable".into()),
        )?)?);
        Ok(format!("{:x}", hash.finalize()))
    }

    fn argument_valid(self, argument: &Value) -> bool {
        match self {
            Self::Sum => argument.as_array().is_some_and(|arguments| {
                arguments.len() <= 128 && arguments.iter().all(|item| item.as_i64().is_some())
            }),
            Self::Uppercase => argument.as_str().is_some_and(|text| text.len() <= 2_048),
        }
    }

    fn output_valid(self, result: &Value) -> bool {
        match self {
            Self::Sum => result.as_i64().is_some(),
            Self::Uppercase => result.is_string(),
        }
    }
}

fn parse_tool(id: &str) -> Result<DelegationTool> {
    match id {
        "math.sum" => Ok(DelegationTool::Sum),
        "text.uppercase" => Ok(DelegationTool::Uppercase),
        _ => Err(Error::Storage("unknown stored delegation tool".into())),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelegationRequest {
    pub request_key: String,
    pub tool: DelegationTool,
    pub manifest_sha256: String,
    pub argument: Value,
    pub approved: bool,
}

fn fingerprint(tool: DelegationTool, manifest: &str, argument: &Value) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(b"reddington:delegation-request:v1\n");
    hash.update(encode(
        &json!({"tool":tool,"manifest_sha256":manifest,"argument":argument}),
    )?);
    Ok(hash.finalize().into())
}

impl DelegationRequest {
    fn validate(&self) -> Result<()> {
        if !self.approved
            || !valid_id(&self.request_key)
            || self.manifest_sha256.len() != 64
            || !self
                .manifest_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !self.tool.argument_valid(&self.argument)
        {
            return Err(Error::Invalid("invalid delegation approval".into()));
        }
        Ok(())
    }
}

/// The caller holds or rechecks current session authority while using this read-only view.
pub struct DelegationAuthority<'a> {
    /// Active logins with the current operator grant for their respective profiles.
    pub authorized_logins: &'a [DelegationScope],
}

impl DelegationAuthority<'_> {
    fn allows(&self, profile: &str, digest: &[u8; 32]) -> bool {
        self.authorized_logins
            .iter()
            .any(|scope| scope.profile == profile && &scope.digest == digest && scope.active())
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct DelegationReceipt {
    pub id: i64,
    pub request_key: String,
    pub tool: DelegationTool,
    pub manifest_sha256: String,
    pub state: String,
    pub reason: Option<String>,
    pub attempt: u32,
    pub created_ms: i64,
    pub deadline_ms: i64,
    pub result: Option<Value>,
}

#[derive(Debug, PartialEq)]
pub struct DelegationAdmission {
    pub receipt: DelegationReceipt,
    pub reused: bool,
}

pub struct DelegationClaim {
    id: i64,
    epoch: u32,
    tool: DelegationTool,
    manifest: String,
    argument: Value,
}

impl DelegationClaim {
    pub fn id(&self) -> i64 {
        self.id
    }
    pub fn tool(&self) -> DelegationTool {
        self.tool
    }
    pub fn argument(&self) -> &Value {
        &self.argument
    }

    pub fn manifest_sha256(&self) -> &str {
        &self.manifest
    }
}

pub enum DelegationOutcome {
    Succeeded(Value),
    Transient,
    InvalidOutput,
}

#[derive(Serialize)]
pub struct DelegationEvent {
    pub sequence: i64,
    pub kind: String,
    pub attempt: u32,
    pub time_ms: i64,
}

const ACTIVE_JOB: &str = "SELECT id,profile,login_digest,tool,manifest,request_digest,state,epoch,
                                ready_ms,deadline_ms,lease_until FROM agent_delegations";

struct Job {
    id: i64,
    profile: String,
    login: [u8; 32],
    tool: String,
    manifest: String,
    request_digest: [u8; 32],
    state: String,
    epoch: u32,
    ready: i64,
    deadline: i64,
    lease_until: Option<i64>,
}

impl Job {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            profile: row.get(1)?,
            login: row.get(2)?,
            tool: row.get(3)?,
            manifest: row.get(4)?,
            request_digest: row.get(5)?,
            state: row.get(6)?,
            epoch: row.get(7)?,
            ready: row.get(8)?,
            deadline: row.get(9)?,
            lease_until: row.get(10)?,
        })
    }
}

fn active(connection: &Connection) -> Result<Vec<Job>> {
    let mut sql = connection.prepare_cached(&format!(
        "{ACTIVE_JOB} WHERE state IN ('queued','running') ORDER BY created_ms,id"
    ))?;
    Ok(sql
        .query_map([], Job::read)?
        .collect::<rusqlite::Result<_>>()?)
}

fn event(connection: &Connection, id: i64, kind: &str, epoch: u32, now: i64) -> Result<()> {
    connection.execute(
        "INSERT INTO agent_delegation_events(job,kind,epoch,time_ms) VALUES(?1,?2,?3,?4)",
        params![id, kind, epoch, now],
    )?;
    Ok(())
}

fn end(
    connection: &Connection,
    job: &Job,
    state: &str,
    reason: Option<&str>,
    now: i64,
) -> Result<()> {
    connection.execute(
        "UPDATE agent_delegations SET state=?2,reason=?3,lease_until=NULL,finished_ms=MAX(created_ms,?4)
         WHERE id=?1",
        params![job.id, state, reason, now],
    )?;
    connection.execute(
        "DELETE FROM agent_delegation_payloads WHERE job=?1",
        [job.id],
    )?;
    event(connection, job.id, reason.unwrap_or(state), job.epoch, now)
}

fn defer(connection: &Connection, job: &Job, now: i64) -> Result<()> {
    let ready = now.saturating_add(BACKOFF);
    if job.epoch >= ATTEMPTS {
        return end(
            connection,
            job,
            "interrupted",
            Some("attempts_exhausted"),
            now,
        );
    }
    if ready >= job.deadline {
        return end(connection, job, "failed", Some("deadline"), now);
    }
    connection.execute(
        "UPDATE agent_delegations SET state='queued',ready_ms=?2,lease_until=NULL WHERE id=?1",
        params![job.id, ready],
    )?;
    event(connection, job.id, "retry_wait", job.epoch, now)
}

fn reconcile(connection: &Connection, authority: &DelegationAuthority<'_>, now: i64) -> Result<()> {
    for job in active(connection)? {
        if !authority.allows(&job.profile, &job.login) {
            end(
                connection,
                &job,
                "cancelled",
                Some("authorization_ended"),
                now,
            )?;
        } else if job.deadline <= now {
            end(connection, &job, "failed", Some("deadline"), now)?;
        } else if parse_tool(&job.tool)?.manifest().ok().as_deref() != Some(job.manifest.as_str()) {
            end(connection, &job, "failed", Some("catalog_changed"), now)?;
        } else if job.lease_until.is_some_and(|deadline| deadline <= now) {
            defer(connection, &job, now)?;
        }
    }
    let live: Vec<_> = authority
        .authorized_logins
        .iter()
        .filter(|scope| scope.active())
        .map(|scope| {
            let hex: String = scope
                .digest
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            format!("{}:{hex}", scope.profile)
        })
        .collect();
    connection.execute(
        "DELETE FROM agent_delegation_payloads WHERE job IN (
            SELECT p.job FROM agent_delegation_payloads p JOIN agent_delegations d ON d.id=p.job
            WHERE p.expires_ms IS NOT NULL AND (p.expires_ms<=?1 OR
                 d.profile || ':' || lower(hex(d.login_digest)) NOT IN (SELECT value FROM json_each(?2)))
            ORDER BY p.expires_ms,p.job LIMIT 128)",
        params![now, encode(&live)?],
    )?;
    connection.execute(
        "DELETE FROM agent_delegations WHERE id IN (
             SELECT id FROM agent_delegations WHERE finished_ms IS NOT NULL AND created_ms<=?1
             ORDER BY created_ms,id LIMIT 128)",
        [now.saturating_sub(RECEIPT_TTL)],
    )?;
    Ok(())
}

fn parent(
    connection: &Connection,
    scope: &DelegationScope,
    session: &str,
    key: &str,
) -> Result<i64> {
    check_scope(&scope.profile, session)?;
    if !valid_id(key) {
        return Err(Error::Invalid("invalid parent turn key".into()));
    }
    connection
        .query_row(
            "SELECT id FROM model_turns WHERE profile=?1 AND session=?2 AND request_key=?3
         AND login_digest=?4 AND state='succeeded'",
            params![scope.profile, session, key, scope.parent_digest],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)
}

fn receipt(
    connection: &Connection,
    scope: &DelegationScope,
    parent: i64,
    id: i64,
    now: i64,
) -> Result<DelegationReceipt> {
    let (key, tool, manifest, state, reason, epoch, created, deadline, result) = connection
        .query_row(
            "SELECT d.request_key,d.tool,d.manifest,d.state,d.reason,d.epoch,d.created_ms,
                d.deadline_ms,p.result FROM agent_delegations d
         LEFT JOIN agent_delegation_payloads p ON p.job=d.id AND p.expires_ms>?4
         WHERE d.id=?1 AND d.parent=?2 AND d.login_digest=?3",
            params![id, parent, scope.digest, now],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, String>(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get::<_, Option<String>>(8)?,
                ))
            },
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    Ok(DelegationReceipt {
        id,
        request_key: key,
        tool: parse_tool(&tool)?,
        manifest_sha256: manifest,
        state,
        reason,
        attempt: epoch,
        created_ms: created,
        deadline_ms: deadline,
        result: result.as_deref().map(decode).transpose()?,
    })
}

pub struct DelegationParent<'a> {
    pub scope: &'a DelegationScope,
    pub session: &'a str,
    pub request_key: &'a str,
}

impl DelegationParent<'_> {
    fn resolve(&self, connection: &Connection, authority: &DelegationAuthority<'_>) -> Result<i64> {
        if !authority.allows(&self.scope.profile, &self.scope.digest) {
            return Err(Error::Forbidden);
        }
        parent(connection, self.scope, self.session, self.request_key)
    }
}

impl SqliteStore {
    pub fn verify_delegation_parent(
        &self,
        origin: DelegationParent<'_>,
        authority: &DelegationAuthority<'_>,
    ) -> Result<()> {
        origin.resolve(&self.connection, authority).map(|_| ())
    }

    pub fn admit_delegation(
        &mut self,
        origin: DelegationParent<'_>,
        request: DelegationRequest,
        authority: &DelegationAuthority<'_>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<DelegationAdmission> {
        let tx = self.write()?;
        let parent = origin.resolve(&tx, authority)?;
        let now = clock()?;
        request.validate()?;
        let digest = fingerprint(request.tool, &request.manifest_sha256, &request.argument)?;
        reconcile(&tx, authority, now)?;
        let previous = tx.query_row(
            "SELECT id,request_digest FROM agent_delegations WHERE parent=?1 AND login_digest=?2 AND request_key=?3",
            params![parent, origin.scope.digest, request.request_key],
            |row| Ok((row.get(0)?, row.get::<_, [u8; 32]>(1)?)),
        ).optional()?;
        if let Some((id, stored)) = previous {
            if stored != digest {
                return Err(Error::Conflict(
                    "delegation key has a different approved request".into(),
                ));
            }
            let receipt = receipt(&tx, origin.scope, parent, id, now)?;
            tx.commit()?;
            return Ok(DelegationAdmission {
                receipt,
                reused: true,
            });
        }
        if request.tool.manifest()? != request.manifest_sha256 {
            return Err(Error::Conflict("delegation tool manifest changed".into()));
        }
        let active_jobs = active(&tx)?;
        let parent_total: u32 = tx.query_row(
            "SELECT COUNT(*) FROM agent_delegations WHERE parent=?1",
            [parent],
            |row| row.get(0),
        )?;
        if active_jobs.len() >= ACTIVE_LIMIT
            || parent_total >= PARENT_LIMIT
            || active_jobs
                .iter()
                .any(|job| job.profile == origin.scope.profile)
        {
            tx.commit()?;
            return Err(Error::Capacity);
        }
        let deadline = now
            .checked_add(WINDOW)
            .ok_or_else(|| Error::Invalid("invalid delegation deadline".into()))?;
        let id = tx.query_row(
            "INSERT INTO agent_delegations
                (parent,profile,login_digest,request_key,request_digest,tool,manifest,created_ms,deadline_ms,ready_ms,state)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?8,'queued') RETURNING id",
            params![parent,origin.scope.profile,origin.scope.digest,request.request_key,
                    digest,request.tool.id(),request.manifest_sha256,now,deadline],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT INTO agent_delegation_payloads(job,argument) VALUES(?1,?2)",
            params![id, encode(&request.argument)?],
        )?;
        event(&tx, id, "queued", 0, now)?;
        let receipt = receipt(&tx, origin.scope, parent, id, now)?;
        tx.commit()?;
        Ok(DelegationAdmission {
            receipt,
            reused: false,
        })
    }

    pub fn claim_delegation(
        &mut self,
        authority: &DelegationAuthority<'_>,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<Option<DelegationClaim>> {
        let tx = self.write()?;
        let now = clock()?;
        reconcile(&tx, authority, now)?;
        let active_jobs = active(&tx)?;
        if active_jobs.iter().any(|job| job.state == "running") {
            tx.commit()?;
            return Ok(None);
        }
        for job in active_jobs.into_iter().filter(|job| job.ready <= now) {
            let tool = parse_tool(&job.tool)?;
            let stored: Option<String> = tx
                .query_row(
                    "SELECT argument FROM agent_delegation_payloads WHERE job=?1",
                    [job.id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            let argument = stored.as_deref().and_then(|raw| decode::<Value>(raw).ok());
            let Some(argument) = argument else {
                end(&tx, &job, "failed", Some("argument_changed"), now)?;
                continue;
            };
            if !tool.argument_valid(&argument)
                || fingerprint(tool, &job.manifest, &argument)? != job.request_digest
            {
                end(&tx, &job, "failed", Some("argument_changed"), now)?;
                continue;
            }
            let epoch = job.epoch + 1;
            tx.execute(
                "UPDATE agent_delegations SET state='running',epoch=?2,lease_until=?3 WHERE id=?1",
                params![job.id, epoch, now.saturating_add(LEASE).min(job.deadline)],
            )?;
            event(&tx, job.id, "running", epoch, now)?;
            tx.commit()?;
            return Ok(Some(DelegationClaim {
                id: job.id,
                epoch,
                tool,
                manifest: job.manifest,
                argument,
            }));
        }
        tx.commit()?;
        Ok(None)
    }

    pub fn settle_delegation(
        &mut self,
        authority: &DelegationAuthority<'_>,
        claim: &DelegationClaim,
        outcome: DelegationOutcome,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<()> {
        let tx = self.write()?;
        let now = clock()?;
        reconcile(&tx, authority, now)?;
        let job = tx.query_row(
            &format!("{ACTIVE_JOB} WHERE id=?1 AND state='running' AND epoch=?2 AND manifest=?3 AND tool=?4"),
            params![claim.id, claim.epoch, claim.manifest, claim.tool.id()], Job::read,
        ).optional()?;
        let Some(job) = job else {
            tx.commit()?;
            return Err(Error::StaleLease);
        };
        match outcome {
            DelegationOutcome::Succeeded(result) if claim.tool.output_valid(&result) => {
                let encoded = encode(&result)?;
                if encoded.len() > 8_192 {
                    end(&tx, &job, "failed", Some("invalid_output"), now)?;
                } else {
                    end(&tx, &job, "succeeded", None, now)?;
                    tx.execute(
                        "INSERT INTO agent_delegation_payloads(job,result,expires_ms) VALUES(?1,?2,?3)",
                        params![job.id, encoded, now.saturating_add(RESULT_TTL)],
                    )?;
                }
            }
            DelegationOutcome::Succeeded(_) | DelegationOutcome::InvalidOutput => {
                end(&tx, &job, "failed", Some("invalid_output"), now)?;
            }
            DelegationOutcome::Transient => defer(&tx, &job, now)?,
        }
        tx.commit()?;
        Ok(())
    }

    pub fn delegation_claim_is_current(
        &self,
        authority: &DelegationAuthority<'_>,
        claim: &DelegationClaim,
        now: i64,
    ) -> Result<bool> {
        let owner = self.connection.query_row(
            "SELECT profile,login_digest FROM agent_delegations
             WHERE id=?1 AND state='running' AND epoch=?2 AND tool=?3 AND manifest=?4 AND lease_until>?5",
            params![claim.id, claim.epoch, claim.tool.id(), claim.manifest, now],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, [u8; 32]>(1)?)),
        ).optional()?;
        Ok(owner.is_some_and(|(profile, digest)| authority.allows(&profile, &digest)))
    }

    pub fn delegation(
        &self,
        origin: DelegationParent<'_>,
        authority: &DelegationAuthority<'_>,
        id: i64,
        now: i64,
    ) -> Result<DelegationReceipt> {
        let snapshot = self.connection.unchecked_transaction()?;
        let parent = origin.resolve(&snapshot, authority)?;
        receipt(&snapshot, origin.scope, parent, id, now)
    }

    pub fn cancel_delegation(
        &mut self,
        origin: DelegationParent<'_>,
        authority: &DelegationAuthority<'_>,
        id: i64,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<DelegationReceipt> {
        let tx = self.write()?;
        let parent = origin.resolve(&tx, authority)?;
        let now = clock()?;
        receipt(&tx, origin.scope, parent, id, now)?;
        reconcile(&tx, authority, now)?;
        if let Some(job) = active(&tx)?.into_iter().find(|job| job.id == id) {
            end(&tx, &job, "cancelled", Some("user_cancelled"), now)?;
        }
        let receipt = receipt(&tx, origin.scope, parent, id, now)?;
        tx.commit()?;
        Ok(receipt)
    }

    pub fn delegation_events(
        &self,
        origin: DelegationParent<'_>,
        authority: &DelegationAuthority<'_>,
        id: i64,
    ) -> Result<Vec<DelegationEvent>> {
        let snapshot = self.connection.unchecked_transaction()?;
        let parent = origin.resolve(&snapshot, authority)?;
        snapshot
            .query_row(
                "SELECT 1 FROM agent_delegations WHERE id=?1 AND parent=?2 AND login_digest=?3",
                params![id, parent, origin.scope.digest],
                |_| Ok(()),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let mut statement = snapshot.prepare_cached(
            "SELECT seq,kind,epoch,time_ms FROM agent_delegation_events WHERE job=?1 ORDER BY seq",
        )?;
        Ok(statement
            .query_map([id], |row| {
                Ok(DelegationEvent {
                    sequence: row.get(0)?,
                    kind: row.get(1)?,
                    attempt: row.get(2)?,
                    time_ms: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Reconcile at worker ticks under current authorization, including when no job is claimed.
    pub fn recover_delegations(
        &mut self,
        authority: &DelegationAuthority<'_>,
        now: i64,
    ) -> Result<()> {
        let tx = self.write()?;
        reconcile(&tx, authority, now)?;
        tx.commit()?;
        Ok(())
    }

    pub fn delegation_recovery_needed(&self) -> Result<bool> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_delegation_payloads)
                    OR EXISTS(SELECT 1 FROM agent_delegations WHERE state IN ('queued','running'))",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn delegation_database_file(&self) -> Result<Option<&Path>> {
        let path = self
            .connection
            .path()
            .ok_or_else(|| Error::Storage("database path unavailable".into()))?;
        Ok((!path.is_empty()).then(|| Path::new(path)))
    }

    /// Run on restart of the session owner. Open of a worker connection never invalidates logins.
    pub fn interrupt_delegations(&mut self, now: i64) -> Result<()> {
        let tx = self.write()?;
        discard_active(&tx, "server_restarted", now)?;
        tx.commit()?;
        Ok(())
    }
}

fn discard_active(connection: &Connection, reason: &str, now: i64) -> Result<bool> {
    let payloads: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_delegation_payloads)",
        [],
        |row| row.get(0),
    )?;
    for job in active(connection)? {
        end(connection, &job, "interrupted", Some(reason), now)?;
    }
    connection.execute("DELETE FROM agent_delegation_payloads", [])?;
    Ok(payloads)
}

pub(crate) fn sanitize_backup(connection: &mut Connection, now: i64) -> Result<bool> {
    let tx = connection.transaction()?;
    let compact = discard_active(&tx, "backup_interrupted", now)?;
    let unsafe_data: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_delegation_payloads)
                OR EXISTS(SELECT 1 FROM agent_delegations WHERE state IN ('queued','running'))",
        [],
        |row| row.get(0),
    )?;
    if unsafe_data {
        return Err(Error::Storage(
            "backup contains active delegation data".into(),
        ));
    }
    tx.commit()?;
    Ok(compact)
}
