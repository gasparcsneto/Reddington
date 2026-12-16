//! Durable, explicitly approved operations against one operator-configured local socket.
use crate::model::{Error, Result, valid_id};
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const LEASE_MS: i64 = 3_000;
const MAX_PENDING: u32 = 32;
pub const TOOL: &str = "local.reservation";
pub(crate) const SCHEMA: &str = "
CREATE TABLE effects (
  id INTEGER PRIMARY KEY, run_id INTEGER NOT NULL REFERENCES runs(id),
  turn_id INTEGER NOT NULL REFERENCES agent_turns(id), request_key TEXT NOT NULL,
  profile TEXT NOT NULL, workflow TEXT NOT NULL, revision INTEGER NOT NULL,
  reservation TEXT NOT NULL, action TEXT NOT NULL,
  target TEXT NOT NULL, wire_key TEXT NOT NULL UNIQUE,
  compensate_of INTEGER UNIQUE REFERENCES effects(id),
  state TEXT NOT NULL, attempt INTEGER NOT NULL DEFAULT 0, epoch INTEGER NOT NULL DEFAULT 0,
  deadline_ms INTEGER, failure TEXT,
  UNIQUE(run_id,turn_id,request_key)
);
CREATE INDEX effects_state ON effects(state,id);
CREATE TABLE effect_audit (
  sequence INTEGER PRIMARY KEY, effect_id INTEGER NOT NULL REFERENCES effects(id),
  kind TEXT NOT NULL, time_ms INTEGER NOT NULL, actor TEXT NOT NULL
);
CREATE INDEX effect_audit_effect ON effect_audit(effect_id,sequence);
PRAGMA user_version=5;
";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub socket: PathBuf,
    pub replay_safe: bool,
    pub grants: Vec<Grant>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub profile: String,
    pub workflow: String,
    pub revision: i64,
    pub tool: String,
    pub compensate: bool,
}

impl Policy {
    pub fn validate(&self) -> Result<()> {
        if !self.socket.is_absolute()
            || self.socket.to_str().is_none_or(|path| path.len() > 100)
            || self.grants.is_empty()
            || self.grants.len() > 64
            || self.grants.iter().any(|g| {
                !valid_id(&g.profile) || !valid_id(&g.workflow) || g.revision < 1 || g.tool != TOOL
            })
        {
            return Err(Error::Invalid("invalid effect policy".into()));
        }
        Ok(())
    }

    fn target(&self) -> Result<&str> {
        self.socket
            .to_str()
            .ok_or_else(|| Error::Invalid("invalid effect socket path".into()))
    }

    fn permits(&self, profile: &str, workflow: &str, revision: i64, compensate: bool) -> bool {
        self.grants.iter().any(|g| {
            g.profile == profile
                && g.workflow == workflow
                && g.revision == revision
                && g.tool == TOOL
                && (!compensate || g.compensate)
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectRequest {
    pub run_id: i64,
    pub turn_id: i64,
    pub request_key: String,
    pub reservation: String,
    pub compensate_of: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Effect {
    pub id: i64,
    pub run_id: i64,
    pub turn_id: i64,
    pub profile: String,
    pub workflow: String,
    pub revision: i64,
    pub reservation: String,
    pub action: String,
    pub compensate_of: Option<i64>,
    pub state: String,
    pub attempt: u32,
    pub failure: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AuditEvent {
    pub sequence: i64,
    pub kind: String,
    pub time_ms: i64,
    pub actor: String,
}

#[derive(Debug, Clone)]
pub struct Claim {
    pub id: i64,
    pub epoch: i64,
    pub key: String,
    pub reservation: String,
    pub action: String,
}

fn audit(db: &Connection, id: i64, kind: &str, now: i64, actor: &str) -> Result<()> {
    db.execute(
        "INSERT INTO effect_audit(effect_id,kind,time_ms,actor) VALUES(?1,?2,?3,?4)",
        params![id, kind, now, actor],
    )?;
    Ok(())
}

fn view(db: &Connection, id: i64) -> Result<Effect> {
    db.query_row(
        "SELECT id,run_id,turn_id,profile,workflow,revision,action,compensate_of,state,attempt,failure,reservation
         FROM effects WHERE id=?1", [id], |r| {
            Ok(Effect {id:r.get(0)?,run_id:r.get(1)?,turn_id:r.get(2)?,profile:r.get(3)?,
                workflow:r.get(4)?,revision:r.get(5)?,action:r.get(6)?,compensate_of:r.get(7)?,
                state:r.get(8)?,attempt:r.get(9)?,failure:r.get(10)?,reservation:r.get(11)?})
        },
    ).optional()?.ok_or(Error::NotFound)
}

fn binding(db: &Connection, id: i64) -> Result<(String, String, String, i64)> {
    Ok(db.query_row(
        "SELECT target,wire_key,reservation,epoch FROM effects WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?)
}

fn permitted(policy: &Policy, effect: &Effect, target: &str) -> Result<()> {
    if target != policy.target()?
        || !policy.permits(
            &effect.profile,
            &effect.workflow,
            effect.revision,
            effect.compensate_of.is_some(),
        )
    {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn expire_or_fail(db: &Connection, id: i64, retry: bool, reason: &str, now: i64) -> Result<()> {
    let state = if retry { "queued" } else { "dead_letter" };
    db.execute(
        "UPDATE effects SET state=?2,deadline_ms=NULL,failure=?3 WHERE id=?1",
        params![id, state, reason],
    )?;
    audit(
        db,
        id,
        if retry {
            "retry_scheduled"
        } else {
            "dead_letter"
        },
        now,
        "dispatcher",
    )
}

impl SqliteStore {
    pub fn request_effect(
        &mut self,
        request: EffectRequest,
        policy: &Policy,
        now: i64,
        actor: &str,
    ) -> Result<Effect> {
        if !valid_id(&request.reservation) || !valid_id(&request.request_key) {
            return Err(Error::Invalid(
                "invalid effect request key or reservation".into(),
            ));
        }
        let target = policy.target()?;
        let tx = self.write()?;
        crate::workflow_run_retention::ensure_available(&tx, request.run_id)?;
        if crate::workflow_partial::includes(&tx, request.run_id)?
            || crate::workflow_failure_handler::source_run(&tx, request.run_id)?.is_some()
        {
            return Err(Error::Forbidden);
        }
        // Effects remain detached from workflow execution. The persisted revision and turn
        // provide scope without allowing prompts or checkpoints to grant permissions.
        let (profile, workflow, revision): (String, String, i64) = tx
            .query_row(
                "SELECT t.profile,r.workflow_id,r.revision FROM runs r,agent_turns t
             WHERE r.id=?1 AND t.id=?2 AND r.state='succeeded'",
                params![request.run_id, request.turn_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if !policy.permits(
            &profile,
            &workflow,
            revision,
            request.compensate_of.is_some(),
        ) {
            return Err(Error::Forbidden);
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM effects WHERE run_id=?1 AND turn_id=?2 AND request_key=?3",
                params![request.run_id, request.turn_id, request.request_key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            let before = view(&tx, id)?;
            let (old_target, _, reservation, _) = binding(&tx, id)?;
            if reservation != request.reservation
                || before.compensate_of != request.compensate_of
                || old_target != target
            {
                return Err(Error::Conflict(
                    "effect key already belongs to a different operation".into(),
                ));
            }
            tx.commit()?;
            return Ok(before);
        }
        if let Some(original) = request.compensate_of {
            let before = view(&tx, original)?;
            let (old_target, _, reservation, _) = binding(&tx, original)?;
            if before.action != "reserve"
                || before.state != "confirmed"
                || before.run_id != request.run_id
                || before.profile != profile
                || reservation != request.reservation
                || target != old_target
            {
                return Err(Error::Conflict(
                    "compensation requires a matching confirmed reservation".into(),
                ));
            }
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM effects WHERE compensate_of=?1)",
                [original],
                |r| r.get(0),
            )?;
            if exists {
                return Err(Error::Conflict("compensation already requested".into()));
            }
        }
        let pending: u32 = tx.query_row(
            "SELECT count(*) FROM effects WHERE state IN ('awaiting_approval','queued','leased')",
            [],
            |r| r.get(0),
        )?;
        if pending >= MAX_PENDING {
            return Err(Error::Capacity);
        }
        let action = if request.compensate_of.is_some() {
            "release"
        } else {
            "reserve"
        };
        tx.execute("INSERT INTO effects(run_id,turn_id,request_key,profile,workflow,revision,reservation,
                    action,target,wire_key,compensate_of,state)
                    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,lower(hex(randomblob(16))),?10,'awaiting_approval')",
            params![request.run_id,request.turn_id,request.request_key,profile,workflow,revision,
                request.reservation,action,target,request.compensate_of])?;
        let id = tx.last_insert_rowid();
        audit(&tx, id, "requested", now, actor)?;
        let result = view(&tx, id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn effect(&self, id: i64) -> Result<Effect> {
        view(&self.connection, id)
    }

    pub fn effect_audit(&self, id: i64) -> Result<Vec<AuditEvent>> {
        view(&self.connection, id)?;
        let mut stmt=self.connection.prepare(
            "SELECT sequence,kind,time_ms,actor FROM effect_audit WHERE effect_id=?1 ORDER BY sequence"
        )?;
        let rows = stmt.query_map([id], |r| {
            Ok(AuditEvent {
                sequence: r.get(0)?,
                kind: r.get(1)?,
                time_ms: r.get(2)?,
                actor: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn decide_effect(
        &mut self,
        id: i64,
        approve: bool,
        policy: &Policy,
        now: i64,
        actor: &str,
    ) -> Result<Effect> {
        let tx = self.write()?;
        let effect = view(&tx, id)?;
        if approve {
            permitted(policy, &effect, &binding(&tx, id)?.0)?;
        }
        let state = if approve { "queued" } else { "cancelled" };
        if effect.state == state {
            tx.commit()?;
            return Ok(effect);
        }
        if effect.state != "awaiting_approval"
            && (approve || effect.state != "queued" || effect.attempt != 0)
        {
            return Err(Error::Conflict(
                "effect cannot be approved or cancelled in its current state".into(),
            ));
        }
        tx.execute(
            "UPDATE effects SET state=?2 WHERE id=?1",
            params![id, state],
        )?;
        audit(
            &tx,
            id,
            if approve { "approved" } else { "cancelled" },
            now,
            actor,
        )?;
        let result = view(&tx, id)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn claim_effect(&mut self, policy: &Policy, now: i64) -> Result<Option<Claim>> {
        let tx = self.write()?;
        let expired:Option<i64>=tx.query_row(
            "SELECT id FROM effects WHERE state='leased' AND deadline_ms<=?1 ORDER BY id LIMIT 1",
            [now],|r|r.get(0)
        ).optional()?;
        if let Some(id) = expired {
            let effect = view(&tx, id)?;
            let target = binding(&tx, id)?.0;
            expire_or_fail(
                &tx,
                id,
                policy.replay_safe
                    && effect.attempt < 3
                    && permitted(policy, &effect, &target).is_ok(),
                "lease_expired_outcome_unknown",
                now,
            )?;
        }
        let id:Option<i64>=tx.query_row(
            "SELECT id FROM effects WHERE state='queued' AND NOT EXISTS(SELECT 1 FROM effects WHERE state='leased')
             ORDER BY id LIMIT 1", [],|r|r.get(0)
        ).optional()?;
        let Some(id) = id else {
            tx.commit()?;
            return Ok(None);
        };
        let effect = view(&tx, id)?;
        let (target, key, reservation, epoch) = binding(&tx, id)?;
        if permitted(policy, &effect, &target).is_err() {
            expire_or_fail(&tx, id, false, "policy_revoked", now)?;
            tx.commit()?;
            return Ok(None);
        }
        tx.execute(
            "UPDATE effects SET state='leased',epoch=epoch+1,attempt=attempt+1,deadline_ms=?2
                    WHERE id=?1",
            params![id, now.saturating_add(LEASE_MS)],
        )?;
        audit(&tx, id, "claimed", now, "dispatcher")?;
        tx.commit()?;
        Ok(Some(Claim {
            id,
            epoch: epoch + 1,
            key,
            reservation,
            action: effect.action,
        }))
    }

    pub fn settle_effect(
        &mut self,
        claim: &Claim,
        confirmed: bool,
        policy: &Policy,
        now: i64,
    ) -> Result<()> {
        let tx = self.write()?;
        let owned: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM effects WHERE id=?1 AND epoch=?2
            AND state='leased' AND deadline_ms>?3)",
            params![claim.id, claim.epoch, now],
            |r| r.get(0),
        )?;
        if !owned {
            return Err(Error::StaleLease);
        }
        if confirmed {
            tx.execute(
                "UPDATE effects SET state='confirmed',failure=NULL,deadline_ms=NULL WHERE id=?1",
                [claim.id],
            )?;
            audit(&tx, claim.id, "confirmed", now, "dispatcher")?;
        } else {
            let effect = view(&tx, claim.id)?;
            expire_or_fail(
                &tx,
                claim.id,
                policy.replay_safe && effect.attempt < 3,
                "transport_outcome_unknown",
                now,
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(unix)]
pub async fn send(policy: &Policy, claim: &Claim) -> bool {
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let exchange = async {
        let mut socket = tokio::net::UnixStream::connect(&policy.socket).await.ok()?;
        let request = serde_json::json!({"version":1,"key":claim.key,"reservation":claim.reservation,"action":claim.action});
        let mut frame = serde_json::to_vec(&request).ok()?;
        frame.push(b'\n');
        socket.write_all(&frame).await.ok()?;
        socket.shutdown().await.ok()?;
        let mut response = Vec::new();
        socket.take(2049).read_to_end(&mut response).await.ok()?;
        if response.len() > 2048 {
            return None;
        }
        let response: serde_json::Value = serde_json::from_slice(&response).ok()?;
        Some(
            response["version"] == 1
                && response["key"].as_str() == Some(&claim.key)
                && response["confirmed"] == true,
        )
    };
    tokio::time::timeout(Duration::from_secs(1), exchange)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

#[cfg(not(unix))]
pub async fn send(_: &Policy, _: &Claim) -> bool {
    false
}
