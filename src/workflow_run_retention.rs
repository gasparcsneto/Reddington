//! Bounded compaction of terminal workflow runs after operator confirmation.

use crate::mcp_approval::Scope;
use crate::model::{Error, MAX_JSON_REVISION, Result, valid_id};
use crate::profile_routines::validate_ms;
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, decode, encode, event};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 28;
pub(crate) const REVIEW_SCHEMA_VERSION: i64 = 29;
const REVIEW_TTL_MS: i64 = 5 * 60 * 1000;
const MAX_REVIEWS: usize = 128;
const SCAN: usize = 128;
const MAX_BATCH: usize = 16;

pub(crate) const SCHEMA: &str = "
ALTER TABLE runs ADD COLUMN expired_ms INTEGER
    CHECK(expired_ms IS NULL OR (typeof(expired_ms)='integer' AND expired_ms>=finished_ms));
CREATE INDEX retention_candidates ON runs(workflow_id,finished_ms,id)
    WHERE expired_ms IS NULL AND state IN ('succeeded','dead_letter','cancelled');
CREATE INDEX retention_replay_refs ON runs(replay_of) WHERE replay_of IS NOT NULL;
CREATE INDEX retention_event_refs ON events(related_run) WHERE related_run IS NOT NULL;
CREATE INDEX retention_webhook_audit_refs ON workflow_webhook_audit(run) WHERE run IS NOT NULL;
CREATE TABLE workflow_run_retention (
    workflow_id TEXT PRIMARY KEY REFERENCES workflows(id),
    policy_revision INTEGER NOT NULL CHECK(policy_revision BETWEEN 1 AND 9007199254740991),
    age_ms INTEGER CHECK(age_ms IS NULL OR (typeof(age_ms)='integer' AND age_ms>0))
);
CREATE TABLE workflow_run_retention_receipts (
    sha256 TEXT PRIMARY KEY CHECK(length(sha256)=64),
    workflow_id TEXT NOT NULL REFERENCES workflows(id),
    run_ids TEXT NOT NULL,
    applied_ms INTEGER NOT NULL,
    actor TEXT NOT NULL
);
PRAGMA user_version=28;
";

pub(crate) const REVIEW_SCHEMA: &str = "
CREATE TABLE workflow_run_retention_reviews (
    actor TEXT NOT NULL,
    workflow_id TEXT NOT NULL REFERENCES workflows(id),
    login_digest BLOB NOT NULL CHECK(length(login_digest)=32),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64),
    expires_ms INTEGER NOT NULL,
    PRIMARY KEY(actor,workflow_id)
);
PRAGMA user_version=29;
";

fn login_digest(scope: &Scope) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"reddington.retention-review-login-v1:");
    digest.update(scope.login_scope);
    digest.finalize().into()
}

const CANDIDATES: &str = "
SELECT r.id,r.revision,r.state,r.finished_ms,(
    r.idempotency_key IS NOT NULL OR r.replay_of IS NOT NULL OR (v.ir_version<>1 AND v.ir_version NOT BETWEEN 3 AND 9)
    OR EXISTS (SELECT 1 FROM runs p WHERE p.replay_of=r.id)
    OR EXISTS (SELECT 1 FROM events e WHERE e.related_run=r.id AND e.run_id<>r.id)
    OR EXISTS (SELECT 1 FROM events e WHERE e.run_id=r.id AND e.related_run IS NOT NULL)
    OR EXISTS (SELECT 1 FROM effects e WHERE e.run_id=r.id)
    OR EXISTS (SELECT 1 FROM workflow_mcp_steps m WHERE m.run_id=r.id)
    OR EXISTS (SELECT 1 FROM workflow_call_groups c WHERE c.root_id=r.id)
    OR EXISTS (SELECT 1 FROM workflow_call_members c WHERE c.run_id=r.id)
    OR EXISTS (SELECT 1 FROM workflow_failure_deliveries f
               WHERE f.source_run=r.id AND f.state IN ('armed','pending','admitted'))
    OR EXISTS (SELECT 1 FROM workflow_failure_deliveries f WHERE f.handler_run=r.id)
    OR EXISTS (SELECT 1 FROM workflow_schedule_admissions s WHERE s.run=r.id)
    OR EXISTS (SELECT 1 FROM workflow_webhook_receipts w WHERE w.run=r.id)
    OR EXISTS (SELECT 1 FROM workflow_webhook_audit w WHERE w.run=r.id)
)
FROM runs r JOIN revisions v ON v.workflow_id=r.workflow_id AND v.revision=r.revision
WHERE r.workflow_id=?1 AND r.finished_ms<?2 AND r.expired_ms IS NULL
    AND r.state IN ('succeeded','dead_letter','cancelled')";

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub workflow_id: String,
    pub revision: i64,
    pub age_ms: Option<i64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionCursor {
    workflow_id: String,
    policy_revision: i64,
    cutoff_ms: i64,
    finished_ms: i64,
    run_id: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RetentionCandidate {
    pub run_id: i64,
    pub revision: i64,
    pub state: String,
    pub finished_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RetentionPlan {
    pub workflow_id: String,
    pub policy_revision: i64,
    pub cutoff_ms: i64,
    pub candidates: Vec<RetentionCandidate>,
}

impl RetentionPlan {
    fn digest(&self) -> Result<String> {
        let serialized = encode(self)?;
        let data = format!("reddington.retention-plan-v1:{serialized}");
        Ok(format!("{:x}", Sha256::digest(data)))
    }
}

#[derive(Debug, Serialize)]
pub struct RetentionPage {
    pub plan: RetentionPlan,
    pub confirmation: String,
    pub next: Option<RetentionCursor>,
    pub examined: usize,
    pub protected: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RetentionReceipt {
    pub run_ids: Vec<i64>,
    pub applied_ms: i64,
    pub reused: bool,
}

fn policy(db: &Connection, workflow_id: &str) -> Result<RetentionPolicy> {
    if !valid_id(workflow_id) {
        return Err(Error::Invalid("invalid workflow id".into()));
    }
    db.query_row(
        "SELECT COALESCE(p.policy_revision,0),p.age_ms FROM workflows w
         LEFT JOIN workflow_run_retention p ON p.workflow_id=w.id WHERE w.id=?1",
        [workflow_id],
        |row| {
            Ok(RetentionPolicy {
                workflow_id: workflow_id.to_owned(),
                revision: row.get(0)?,
                age_ms: row.get(1)?,
            })
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn cutoff(policy: &RetentionPolicy, now: i64) -> Result<i64> {
    let age = policy
        .age_ms
        .ok_or_else(|| Error::Conflict("workflow retention is disabled".into()))?;
    Ok(now - age)
}

fn candidate(row: &Row<'_>) -> rusqlite::Result<(RetentionCandidate, bool)> {
    Ok((
        RetentionCandidate {
            run_id: row.get(0)?,
            revision: row.get(1)?,
            state: row.get(2)?,
            finished_ms: row.get(3)?,
        },
        row.get(4)?,
    ))
}

pub(crate) fn ensure_available(connection: &Connection, run: i64) -> Result<()> {
    let retained: Option<i64> = connection
        .query_row("SELECT expired_ms FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })
        .optional()?
        .ok_or(Error::NotFound)?;
    if retained.is_some() {
        return Err(Error::Gone);
    }
    Ok(())
}

impl SqliteStore {
    pub fn run_retention_policy(
        &self,
        access: SkillAccess<'_>,
        workflow_id: &str,
    ) -> Result<RetentionPolicy> {
        access.operator()?;
        policy(&self.connection, workflow_id)
    }

    pub fn configure_run_retention(
        &mut self,
        access: SkillAccess<'_>,
        workflow_id: &str,
        expected_revision: i64,
        age_ms: Option<i64>,
    ) -> Result<RetentionPolicy> {
        access.operator()?;
        if age_ms.is_some_and(|age| age <= 0) {
            return Err(Error::Invalid("retention age must be positive".into()));
        }
        let tx = self.write()?;
        let mut current = policy(&tx, workflow_id)?;
        if current.revision != expected_revision || current.revision >= MAX_JSON_REVISION {
            return Err(Error::Conflict(
                "workflow retention policy revision changed".into(),
            ));
        }
        current.age_ms = age_ms;
        current.revision += 1;
        tx.execute(
            "INSERT INTO workflow_run_retention(workflow_id,policy_revision,age_ms) VALUES(?1,?2,?3)
             ON CONFLICT(workflow_id) DO UPDATE SET policy_revision=excluded.policy_revision,age_ms=excluded.age_ms",
            params![workflow_id, current.revision, current.age_ms],
        )?;
        tx.commit()?;
        Ok(current)
    }

    pub fn preview_run_retention(
        &self,
        access: SkillAccess<'_>,
        workflow_id: &str,
        after: Option<RetentionCursor>,
        now: i64,
    ) -> Result<RetentionPage> {
        access.operator()?;
        validate_ms(now)?;
        let tx = self.connection.unchecked_transaction()?;
        let policy = policy(&tx, workflow_id)?;
        let latest_cutoff = cutoff(&policy, now)?;
        let mut cursor = after.unwrap_or(RetentionCursor {
            workflow_id: workflow_id.to_owned(),
            policy_revision: policy.revision,
            cutoff_ms: latest_cutoff,
            finished_ms: -1,
            run_id: 0,
        });
        if cursor.workflow_id != workflow_id
            || cursor.policy_revision != policy.revision
            || cursor.cutoff_ms > latest_cutoff
        {
            return Err(Error::Conflict("workflow retention page changed".into()));
        }
        let (mut candidates, mut examined, mut protected) = (Vec::new(), 0, 0);
        {
            let query = format!(
                "{CANDIDATES} AND (r.finished_ms,r.id)>(?3,?4) ORDER BY r.finished_ms,r.id LIMIT ?5"
            );
            let mut select = tx.prepare(&query)?;
            let rows = select.query_map(
                params![
                    workflow_id,
                    cursor.cutoff_ms,
                    cursor.finished_ms,
                    cursor.run_id,
                    SCAN
                ],
                candidate,
            )?;
            for result in rows {
                let (run, keep) = result?;
                examined += 1;
                cursor.finished_ms = run.finished_ms;
                cursor.run_id = run.run_id;
                if keep {
                    protected += 1;
                } else {
                    candidates.push(run);
                    if candidates.len() == MAX_BATCH {
                        break;
                    }
                }
            }
        }
        tx.commit()?;
        let next = (examined == SCAN || candidates.len() == MAX_BATCH).then_some(cursor.clone());
        let plan = RetentionPlan {
            workflow_id: cursor.workflow_id,
            policy_revision: cursor.policy_revision,
            cutoff_ms: cursor.cutoff_ms,
            candidates,
        };
        Ok(RetentionPage {
            confirmation: plan.digest()?,
            plan,
            next,
            examined,
            protected,
        })
    }

    pub fn issue_run_retention_review(
        &mut self,
        scope: &Scope,
        workflow_id: &str,
        after: Option<RetentionCursor>,
        now: i64,
    ) -> Result<RetentionPage> {
        let page = self.preview_run_retention(
            SkillAccess::Operator(&scope.operator),
            workflow_id,
            after,
            now,
        )?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM workflow_run_retention_reviews WHERE expires_ms<=?1",
            [now],
        )?;
        if page.plan.candidates.is_empty() {
            tx.execute(
                "DELETE FROM workflow_run_retention_reviews WHERE actor=?1 AND workflow_id=?2",
                params![scope.operator, workflow_id],
            )?;
        } else {
            let previous: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_run_retention_reviews WHERE actor=?1 AND workflow_id=?2)",
                params![scope.operator, workflow_id],
                |row| row.get(0),
            )?;
            if !previous {
                let reviews: usize = tx.query_row(
                    "SELECT count(*) FROM workflow_run_retention_reviews",
                    [],
                    |r| r.get(0),
                )?;
                if reviews >= MAX_REVIEWS {
                    return Err(Error::Conflict(
                        "workflow retention review capacity reached".into(),
                    ));
                }
            }
            tx.execute(
                "INSERT INTO workflow_run_retention_reviews(actor,workflow_id,login_digest,sha256,expires_ms)
                 VALUES(?1,?2,?3,?4,?5) ON CONFLICT(actor,workflow_id) DO UPDATE SET
                   login_digest=excluded.login_digest,sha256=excluded.sha256,expires_ms=excluded.expires_ms",
                params![scope.operator, workflow_id, &login_digest(scope)[..], page.confirmation, now + REVIEW_TTL_MS],
            )?;
        }
        tx.commit()?;
        Ok(page)
    }

    pub fn apply_issued_run_retention(
        &mut self,
        scope: &Scope,
        plan: &RetentionPlan,
        confirmation: &str,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<RetentionReceipt> {
        let actor = SkillAccess::Operator(&scope.operator).operator()?;
        self.apply_retention(actor, plan, confirmation, clock, Some(login_digest(scope)))
    }

    pub fn apply_run_retention(
        &mut self,
        access: SkillAccess<'_>,
        plan: &RetentionPlan,
        confirmation: &str,
        now: i64,
    ) -> Result<RetentionReceipt> {
        self.apply_retention(access.operator()?, plan, confirmation, || Ok(now), None)
    }

    fn apply_retention(
        &mut self,
        actor: &str,
        plan: &RetentionPlan,
        confirmation: &str,
        clock: impl Fn() -> Result<i64>,
        issued_login: Option<[u8; 32]>,
    ) -> Result<RetentionReceipt> {
        let run_ids: Vec<_> = plan.candidates.iter().map(|item| item.run_id).collect();
        if !(1..=MAX_BATCH).contains(&run_ids.len())
            || run_ids.iter().collect::<BTreeSet<_>>().len() != run_ids.len()
            || plan.digest()? != confirmation
        {
            return Err(Error::Conflict(
                "confirm the exact workflow retention plan".into(),
            ));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let previous: Option<(String, i64, String)> = tx.query_row(
            "SELECT run_ids,applied_ms,actor FROM workflow_run_retention_receipts WHERE sha256=?1 AND workflow_id=?2",
            params![confirmation, plan.workflow_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?;
        if let Some((previous_ids, applied_ms, receipt_actor)) = previous {
            if issued_login.is_some() && receipt_actor != actor {
                return Err(Error::Conflict(
                    "workflow retention receipt belongs to another operator".into(),
                ));
            }
            let run_ids = decode(&previous_ids)?;
            clock()?;
            tx.commit()?;
            return Ok(RetentionReceipt {
                run_ids,
                applied_ms,
                reused: true,
            });
        }
        if let Some(login) = issued_login {
            let consumed = tx.execute(
                "DELETE FROM workflow_run_retention_reviews
                 WHERE actor=?1 AND workflow_id=?2 AND login_digest=?3 AND sha256=?4 AND expires_ms>?5",
                params![actor, plan.workflow_id, &login[..], confirmation, now],
            )?;
            if consumed != 1 {
                return Err(Error::Conflict(
                    "workflow retention review is missing, expired or replaced".into(),
                ));
            }
        }
        let policy = policy(&tx, &plan.workflow_id)?;
        if plan.policy_revision != policy.revision || plan.cutoff_ms > cutoff(&policy, now)? {
            return Err(Error::Conflict(
                "workflow retention policy or cutoff changed".into(),
            ));
        }
        {
            let query = format!("{CANDIDATES} AND r.id=?3");
            let mut select = tx.prepare(&query)?;
            for original in &plan.candidates {
                let current = select
                    .query_row(
                        params![plan.workflow_id, plan.cutoff_ms, original.run_id],
                        candidate,
                    )
                    .optional()?;
                if current
                    .as_ref()
                    .is_none_or(|(current, protected)| current != original || *protected)
                {
                    return Err(Error::Conflict(
                        "workflow run retention eligibility changed".into(),
                    ));
                }
            }
        }
        event(
            &tx,
            *run_ids.last().expect("validated retention batch"),
            None,
            "retention.applied",
            now,
        )?;
        let marker = tx.last_insert_rowid();
        for run in &run_ids {
            tx.execute("DELETE FROM workflow_batch_slices WHERE run_id=?1", [run])?;
            tx.execute("DELETE FROM workflow_batches WHERE run_id=?1", [run])?;
            tx.execute("DELETE FROM workflow_wait_timers WHERE run_id=?1", [run])?;
            tx.execute("DELETE FROM workflow_inputs WHERE run_id=?1", [run])?;
            tx.execute("DELETE FROM steps WHERE run_id=?1", [run])?;
            tx.execute(
                "DELETE FROM events WHERE run_id=?1 AND sequence<>?2",
                params![run, marker],
            )?;
            tx.execute(
                "UPDATE runs SET input='{}',expired_ms=?2 WHERE id=?1",
                params![run, now],
            )?;
        }
        tx.execute(
            "INSERT INTO workflow_run_retention_receipts(sha256,workflow_id,run_ids,applied_ms,actor) VALUES(?1,?2,?3,?4,?5)",
            params![confirmation, plan.workflow_id, encode(&run_ids)?, now, actor],
        )?;
        clock()?;
        tx.commit()?;
        Ok(RetentionReceipt {
            run_ids,
            applied_ms: now,
            reused: false,
        })
    }
}
