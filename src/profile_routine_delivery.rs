//! Durable delivery to the routine owner's local inbox.
use crate::model::{Error, MAX_JSON_REVISION, Result};
use crate::profile_routines::{
    MAX_BATCH, MAX_MS, RoutineDisposition, RoutinePage, find, validate_key, validate_ms,
    validate_planner_profile,
};
use crate::profile_scope::ProfileScope;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 19;
pub(crate) const SCHEMA: &str = "
CREATE UNIQUE INDEX profile_routine_delivery_scope ON profile_routines(profile,id);
CREATE TABLE profile_routine_delivery_grants (
    routine INTEGER NOT NULL REFERENCES profile_routines(id),
    generation INTEGER NOT NULL CHECK(generation BETWEEN 1 AND 9007199254740991),
    policy TEXT NOT NULL CHECK(policy IN ('on_time','all_occurrences')),
    authorized_by TEXT NOT NULL,
    authorized_ms INTEGER NOT NULL CHECK(authorized_ms BETWEEN 0 AND 253402300799999),
    revoked_by TEXT,
    revoked_ms INTEGER CHECK(revoked_ms BETWEEN authorized_ms AND 253402300799999),
    revocation_reason TEXT CHECK(revocation_reason IN ('member','backup')),
    CHECK((revoked_ms IS NULL) = (revocation_reason IS NULL)),
    CHECK((COALESCE(revocation_reason,'')='member') = (revoked_by IS NOT NULL)),
    PRIMARY KEY(routine,generation)
);
CREATE UNIQUE INDEX profile_routine_one_delivery_grant
    ON profile_routine_delivery_grants(routine) WHERE revoked_ms IS NULL;
CREATE TABLE profile_routine_delivery_tickets (
    profile TEXT NOT NULL,
    routine INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL,
    generation INTEGER,
    state TEXT NOT NULL CHECK(state IN ('pending','silent','delivered','revoked','schedule_changed')),
    decided_ms INTEGER CHECK(decided_ms BETWEEN scheduled_ms AND 253402300799999),
    CHECK((state='silent') = (generation IS NULL)),
    CHECK((state='pending') = (decided_ms IS NULL)),
    PRIMARY KEY(routine,scheduled_ms),
    FOREIGN KEY(profile,routine) REFERENCES profile_routines(profile,id),
    FOREIGN KEY(routine,scheduled_ms) REFERENCES profile_routine_occurrences(routine,scheduled_ms),
    FOREIGN KEY(routine,generation) REFERENCES profile_routine_delivery_grants(routine,generation)
);
CREATE INDEX profile_routine_pending_deliveries
    ON profile_routine_delivery_tickets(profile,scheduled_ms,routine) WHERE state='pending';
CREATE TABLE profile_routine_inbox (
    id INTEGER PRIMARY KEY CHECK(id BETWEEN 1 AND 9007199254740991),
    profile TEXT NOT NULL,
    routine INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL,
    published_ms INTEGER NOT NULL CHECK(published_ms BETWEEN scheduled_ms AND 253402300799999),
    UNIQUE(routine,scheduled_ms),
    FOREIGN KEY(profile,routine) REFERENCES profile_routines(profile,id),
    FOREIGN KEY(routine,scheduled_ms) REFERENCES profile_routine_delivery_tickets(routine,scheduled_ms)
);
CREATE INDEX profile_routine_inbox_page ON profile_routine_inbox(profile,id);
PRAGMA user_version=19;
";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineDeliveryPolicy {
    OnTime,
    AllOccurrences,
}

impl RoutineDeliveryPolicy {
    fn name(self) -> &'static str {
        match self {
            Self::OnTime => "on_time",
            Self::AllOccurrences => "all_occurrences",
        }
    }

    fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get::<_, String>(index)?.as_str() {
            "on_time" => Ok(Self::OnTime),
            "all_occurrences" => Ok(Self::AllOccurrences),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineDeliveryGrant {
    pub generation: i64,
    pub policy: RoutineDeliveryPolicy,
    pub authorized_ms: i64,
    pub revoked_ms: Option<i64>,
    pub revocation_reason: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineInboxItem {
    pub id: i64,
    pub routine_key: String,
    pub scheduled_ms: i64,
    pub kind: RoutineDisposition,
    pub published_ms: i64,
}

fn latest_grant(db: &Connection, routine: i64) -> Result<Option<RoutineDeliveryGrant>> {
    Ok(db
        .query_row(
            "SELECT generation,policy,authorized_ms,revoked_ms,revocation_reason
               FROM profile_routine_delivery_grants WHERE routine=?1 ORDER BY generation DESC LIMIT 1",
            [routine],
            |row| {
                Ok(RoutineDeliveryGrant {
                    generation: row.get(0)?,
                    policy: RoutineDeliveryPolicy::read(row, 1)?,
                    authorized_ms: row.get(2)?,
                    revoked_ms: row.get(3)?,
                    revocation_reason: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Capture authorization inside the same transaction that records the occurrence and cursor.
pub(crate) fn capture(
    db: &Connection,
    routine: i64,
    scheduled_ms: i64,
    kind: RoutineDisposition,
    now: i64,
) -> Result<()> {
    let captured = db.execute(
        "INSERT INTO profile_routine_delivery_tickets(profile,routine,scheduled_ms,generation,state,decided_ms)
         SELECT r.profile,r.id,?2,g.generation,
                CASE WHEN g.generation IS NULL THEN 'silent' ELSE 'pending' END,
                CASE WHEN g.generation IS NULL THEN ?4 ELSE NULL END
         FROM profile_routines r
         LEFT JOIN profile_routine_delivery_grants g
           ON g.routine=r.id AND g.revoked_ms IS NULL AND ?2>=g.authorized_ms
           AND (g.policy='all_occurrences' OR ?3='scheduled')
         WHERE r.id=?1",
        params![routine, scheduled_ms, kind.name(), now],
    )?;
    if captured != 1 {
        return Err(Error::Storage(
            "routine delivery capture changed an unexpected row count".into(),
        ));
    }
    Ok(())
}

/// A managed restore preserves inbox history and requires a fresh delivery grant.
pub(crate) fn sanitize_backup(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "UPDATE profile_routine_delivery_grants
            SET revoked_ms=MAX(authorized_ms,?1),revocation_reason='backup'
          WHERE revoked_ms IS NULL",
        [now.clamp(0, MAX_MS)],
    )?;
    Ok(())
}

struct PendingDelivery {
    routine: i64,
    scheduled_ms: i64,
    revoked_ms: Option<i64>,
    enabled: bool,
    current_revision: i64,
    occurrence_revision: i64,
    recorded_ms: i64,
}

fn publish(db: &Connection, profile: &str, pending: PendingDelivery, now: i64) -> Result<()> {
    let mut decided_ms = now.max(pending.recorded_ms);
    let state = if let Some(revoked_ms) = pending.revoked_ms {
        decided_ms = decided_ms.max(revoked_ms);
        "revoked"
    } else if !pending.enabled || pending.current_revision != pending.occurrence_revision {
        "schedule_changed"
    } else {
        let inserted = db.execute(
            "INSERT INTO profile_routine_inbox(profile,routine,scheduled_ms,published_ms)
             VALUES (?1,?2,?3,?4)",
            params![profile, pending.routine, pending.scheduled_ms, decided_ms],
        )?;
        if inserted != 1 {
            return Err(Error::Storage(
                "routine inbox publication changed an unexpected row count".into(),
            ));
        }
        "delivered"
    };
    let decided = db.execute(
        "UPDATE profile_routine_delivery_tickets SET state=?3,decided_ms=?4
         WHERE routine=?1 AND scheduled_ms=?2 AND state='pending'",
        params![pending.routine, pending.scheduled_ms, state, decided_ms],
    )?;
    if decided != 1 {
        return Err(Error::Storage(
            "routine delivery decision changed an unexpected row count".into(),
        ));
    }
    Ok(())
}

impl SqliteStore {
    /// The only destination is the same-profile inbox.
    pub fn authorize_routine_delivery(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        expected_generation: i64,
        policy: RoutineDeliveryPolicy,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<RoutineDeliveryGrant> {
        validate_key(key)?;
        if !(0..=MAX_JSON_REVISION).contains(&expected_generation) {
            return Err(Error::Invalid("invalid routine delivery generation".into()));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let (routine, _) = find(&tx, scope, key)?;
        let latest = latest_grant(&tx, routine)?;
        let actual = latest.as_ref().map_or(0, |grant| grant.generation);
        if actual != expected_generation {
            return Err(Error::Conflict(
                "routine delivery generation changed".into(),
            ));
        }
        if actual == MAX_JSON_REVISION
            || latest
                .as_ref()
                .is_some_and(|grant| grant.revoked_ms.is_none())
        {
            return Err(Error::Conflict("routine delivery grant unavailable".into()));
        }
        let authorized_ms = now.max(
            latest
                .and_then(|grant| grant.revoked_ms)
                .unwrap_or_default(),
        );
        let generation = actual + 1;
        tx.execute(
            "INSERT INTO profile_routine_delivery_grants(routine,generation,policy,authorized_by,authorized_ms)
             VALUES (?1,?2,?3,?4,?5)",
            params![routine,generation,policy.name(),scope.actor,authorized_ms],
        )?;
        clock()?;
        tx.commit()?;
        Ok(RoutineDeliveryGrant {
            generation,
            policy,
            authorized_ms,
            revoked_ms: None,
            revocation_reason: None,
        })
    }

    pub fn revoke_routine_delivery(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        expected_generation: i64,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<RoutineDeliveryGrant> {
        validate_key(key)?;
        if !(1..=MAX_JSON_REVISION).contains(&expected_generation) {
            return Err(Error::Invalid("invalid routine delivery generation".into()));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let (routine, _) = find(&tx, scope, key)?;
        let changed = tx.execute(
            "UPDATE profile_routine_delivery_grants
                SET revoked_by=?3,revoked_ms=MAX(authorized_ms,?4),revocation_reason='member'
              WHERE routine=?1 AND generation=?2 AND revoked_ms IS NULL",
            params![routine, expected_generation, scope.actor, now],
        )?;
        if changed != 1 {
            return Err(Error::Conflict(
                "routine delivery generation changed".into(),
            ));
        }
        let grant = latest_grant(&tx, routine)?.ok_or(Error::NotFound)?;
        clock()?;
        tx.commit()?;
        Ok(grant)
    }

    pub fn routine_delivery_grant(
        &self,
        scope: ProfileScope<'_>,
        key: &str,
    ) -> Result<Option<RoutineDeliveryGrant>> {
        validate_key(key)?;
        let snapshot = self.connection.unchecked_transaction()?;
        let (routine, _) = find(&snapshot, scope, key)?;
        let grant = latest_grant(&snapshot, routine)?;
        snapshot.commit()?;
        Ok(grant)
    }

    /// Read-only probe so an idle consumer does not take SQLite's write lock.
    pub fn has_pending_routine_deliveries(
        &self,
        profile: &str,
        allowed_profiles: &BTreeSet<String>,
    ) -> Result<bool> {
        validate_planner_profile(profile, allowed_profiles)?;
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM profile_routine_delivery_tickets
               WHERE profile=?1 AND state='pending')",
            [profile],
            |row| row.get(0),
        )?)
    }

    /// The caller supplies the server-authorized profile set.
    pub fn deliver_pending_routine_occurrences(
        &mut self,
        profile: &str,
        allowed_profiles: &BTreeSet<String>,
        limit: u32,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<usize> {
        validate_planner_profile(profile, allowed_profiles)?;
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(Error::Invalid(
                "invalid routine delivery batch limit".into(),
            ));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let pending = tx
            .prepare(
                "SELECT d.routine,d.scheduled_ms,g.revoked_ms,r.enabled,r.revision,o.revision,o.recorded_ms
                 FROM profile_routine_delivery_tickets d
                 JOIN profile_routines r ON r.id=d.routine
                 JOIN profile_routine_occurrences o ON o.routine=d.routine AND o.scheduled_ms=d.scheduled_ms
                 JOIN profile_routine_delivery_grants g ON g.routine=d.routine AND g.generation=d.generation
                 WHERE d.profile=?1 AND d.state='pending'
                 ORDER BY d.scheduled_ms,d.routine LIMIT ?2",
            )?
            .query_map(params![profile,limit], |row| {
                Ok(PendingDelivery {
                    routine: row.get(0)?,
                    scheduled_ms: row.get(1)?,
                    revoked_ms: row.get(2)?,
                    enabled: row.get(3)?,
                    current_revision: row.get(4)?,
                    occurrence_revision: row.get(5)?,
                    recorded_ms: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let processed = pending.len();
        for item in pending {
            publish(&tx, profile, item, now)?;
        }
        tx.commit()?;
        Ok(processed)
    }

    pub fn routine_inbox(
        &self,
        scope: ProfileScope<'_>,
        after: Option<i64>,
        limit: u32,
    ) -> Result<RoutinePage<RoutineInboxItem, i64>> {
        let after = after.unwrap_or_default();
        if !(0..=MAX_JSON_REVISION).contains(&after) || !(1..=MAX_BATCH).contains(&limit) {
            return Err(Error::Invalid("invalid routine inbox page".into()));
        }
        let items = self.connection.prepare(
            "SELECT i.id,r.routine_key,i.scheduled_ms,o.kind,i.published_ms
             FROM profile_routine_inbox i
             JOIN profile_routines r ON r.id=i.routine
             JOIN profile_routine_occurrences o ON o.routine=i.routine AND o.scheduled_ms=i.scheduled_ms
             WHERE i.profile=?1 AND i.id>?2 ORDER BY i.id LIMIT ?3",
        )?
        .query_map(params![scope.profile,after,i64::from(limit)+1], |row| {
            Ok(RoutineInboxItem {
                id: row.get(0)?,
                routine_key: row.get(1)?,
                scheduled_ms: row.get(2)?,
                kind: RoutineDisposition::read(row, 3)?,
                published_ms: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(RoutinePage::new(items, limit, |item| item.id))
    }
}
