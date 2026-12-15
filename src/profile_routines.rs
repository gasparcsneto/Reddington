//! Profile schedules and durable, inert occurrence planning.
use crate::model::{Error, MAX_JSON_REVISION, Result, valid_id, valid_text};
use crate::profile_scope::ProfileScope;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 18;
pub(crate) const SCHEMA: &str = "
CREATE TABLE profile_routines (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    routine_key TEXT NOT NULL,
    title TEXT NOT NULL,
    anchor_ms INTEGER NOT NULL CHECK(anchor_ms BETWEEN 0 AND 253402300799999),
    interval_ms INTEGER CHECK(interval_ms BETWEEN 60000 AND 31536000000),
    grace_ms INTEGER NOT NULL CHECK(grace_ms BETWEEN 0 AND 60000),
    misfire TEXT NOT NULL CHECK(misfire IN ('skip','coalesce_latest')),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    next_ms INTEGER CHECK(next_ms IS NULL OR (enabled=1 AND next_ms BETWEEN 0 AND 253402300799999)),
    processed_through_ms INTEGER CHECK(processed_through_ms BETWEEN 0 AND 253402300799999),
    configured_ms INTEGER NOT NULL CHECK(configured_ms BETWEEN 0 AND 253402300799999),
    CHECK(next_ms>processed_through_ms),
    UNIQUE(profile,routine_key)
);
CREATE INDEX profile_routines_due ON profile_routines(profile,next_ms,routine_key)
    WHERE enabled=1 AND next_ms IS NOT NULL;
CREATE TABLE profile_routine_config_events (
    routine INTEGER NOT NULL REFERENCES profile_routines(id),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    command TEXT NOT NULL CHECK(command IN ('create','replace','enable','pause')),
    actor_ref TEXT NOT NULL,
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN 0 AND 253402300799999),
    PRIMARY KEY(routine,revision)
);
CREATE TABLE profile_routine_decisions (
    routine INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    first_ms INTEGER NOT NULL CHECK(first_ms BETWEEN 0 AND 253402300799999),
    through_ms INTEGER NOT NULL CHECK(through_ms BETWEEN first_ms AND 253402300799999),
    considered INTEGER NOT NULL CHECK(considered>=1),
    skipped INTEGER NOT NULL,
    disposition TEXT NOT NULL CHECK(disposition IN ('scheduled','catch_up','skipped')),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN through_ms AND 253402300799999),
    CHECK(skipped=considered-(disposition<>'skipped')),
    FOREIGN KEY(routine,revision) REFERENCES profile_routine_config_events(routine,revision),
    PRIMARY KEY(routine,first_ms)
);
CREATE TABLE profile_routine_occurrences (
    routine INTEGER NOT NULL,
    scheduled_ms INTEGER NOT NULL CHECK(scheduled_ms BETWEEN 0 AND 253402300799999),
    revision INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('scheduled','catch_up')),
    recorded_ms INTEGER NOT NULL CHECK(recorded_ms BETWEEN scheduled_ms AND 253402300799999),
    FOREIGN KEY(routine,revision) REFERENCES profile_routine_config_events(routine,revision),
    PRIMARY KEY(routine,scheduled_ms)
);
PRAGMA user_version=18;
";

pub(crate) const MAX_MS: i64 = 253_402_300_799_999;
const MIN_INTERVAL_MS: i64 = 60_000;
const MAX_INTERVAL_MS: i64 = 365 * 24 * 60 * 60_000;
const MAX_GRACE_MS: i64 = 60_000;
const MAX_CATCH_UP_MS: i64 = 24 * 60 * 60_000;
pub(crate) const MAX_BATCH: u32 = 32;
const MAX_PAGE: u32 = 100;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MissedOccurrencePolicy {
    #[default]
    Skip,
    CoalesceLatest,
}

impl MissedOccurrencePolicy {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::CoalesceLatest => "coalesce_latest",
        }
    }

    pub(crate) fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get::<_, String>(index)?.as_str() {
            "skip" => Ok(Self::Skip),
            "coalesce_latest" => Ok(Self::CoalesceLatest),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineSchedule {
    pub anchor_ms: i64,
    pub interval_ms: Option<i64>,
    #[serde(default = "default_grace_ms")]
    pub grace_ms: i64,
    #[serde(default)]
    pub misfire: MissedOccurrencePolicy,
}

fn default_grace_ms() -> i64 {
    MAX_GRACE_MS
}

impl RoutineSchedule {
    pub(crate) fn validate(self) -> Result<()> {
        validate_ms(self.anchor_ms)?;
        if !(0..=MAX_GRACE_MS).contains(&self.grace_ms)
            || self
                .interval_ms
                .is_some_and(|interval| !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&interval))
        {
            return Err(Error::Invalid("invalid routine schedule".into()));
        }
        Ok(())
    }

    pub(crate) fn first_at_or_after(self, lower: i64) -> Option<i64> {
        if self.anchor_ms >= lower {
            return Some(self.anchor_ms);
        }
        let interval = self.interval_ms?;
        let steps = (lower - self.anchor_ms + interval - 1) / interval;
        let candidate = self.anchor_ms + steps * interval;
        (candidate <= MAX_MS).then_some(candidate)
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RoutineDefinition {
    pub title: String,
    pub schedule: RoutineSchedule,
}

impl RoutineDefinition {
    fn validate(&self) -> Result<()> {
        if !valid_text(&self.title, 160, false) {
            return Err(Error::Invalid("invalid routine title".into()));
        }
        self.schedule.validate()
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoutineCommand {
    Replace { definition: RoutineDefinition },
    Enable,
    Pause,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ProfileRoutine {
    pub key: String,
    pub definition: RoutineDefinition,
    pub revision: i64,
    pub enabled: bool,
    pub next_ms: Option<i64>,
    pub processed_through_ms: Option<i64>,
    pub configured_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutineDisposition {
    Scheduled,
    CatchUp,
    Skipped,
}

impl RoutineDisposition {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::CatchUp => "catch_up",
            Self::Skipped => "skipped",
        }
    }

    pub(crate) fn read(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get::<_, String>(index)?.as_str() {
            "scheduled" => Ok(Self::Scheduled),
            "catch_up" => Ok(Self::CatchUp),
            "skipped" => Ok(Self::Skipped),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineConfigEvent {
    pub revision: i64,
    pub command: String,
    pub recorded_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineDecision {
    pub revision: i64,
    pub first_ms: i64,
    pub through_ms: i64,
    pub considered: i64,
    pub skipped: i64,
    pub disposition: RoutineDisposition,
    pub recorded_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineOccurrence {
    pub revision: i64,
    pub scheduled_ms: i64,
    pub kind: RoutineDisposition,
    pub recorded_ms: i64,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RoutineHistoryCursors {
    pub after_revision: Option<i64>,
    pub after_decision_ms: Option<i64>,
    pub after_occurrence_ms: Option<i64>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutinePage<T, Cursor> {
    pub items: Vec<T>,
    pub next_after: Option<Cursor>,
}

impl<T, Cursor> RoutinePage<T, Cursor> {
    pub(crate) fn new(mut items: Vec<T>, limit: u32, cursor: impl FnOnce(&T) -> Cursor) -> Self {
        let mut next_after = None;
        if items.len() > limit as usize {
            items.pop();
            next_after = items.last().map(cursor);
        }
        Self { items, next_after }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RoutineSnapshot {
    pub routine: ProfileRoutine,
    pub configurations: RoutinePage<RoutineConfigEvent, i64>,
    pub decisions: RoutinePage<RoutineDecision, i64>,
    pub occurrences: RoutinePage<RoutineOccurrence, i64>,
}

pub(crate) fn validate_ms(ms: i64) -> Result<i64> {
    if !(0..=MAX_MS).contains(&ms) {
        return Err(Error::Invalid("invalid routine UTC timestamp".into()));
    }
    Ok(ms)
}

pub(crate) fn validate_planner_profile(
    profile: &str,
    allowed_profiles: &BTreeSet<String>,
) -> Result<()> {
    if !valid_id(profile) || !allowed_profiles.contains(profile) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

pub(crate) fn validate_key(key: &str) -> Result<()> {
    if !valid_id(key) {
        return Err(Error::Invalid("invalid routine key".into()));
    }
    Ok(())
}

fn page_size(limit: u32) -> Result<i64> {
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(Error::Invalid("invalid routine page limit".into()));
    }
    Ok(i64::from(limit) + 1)
}

const ROUTINE_COLUMNS: &str =
    "routine_key,title,anchor_ms,interval_ms,grace_ms,misfire,revision,enabled,
     next_ms,processed_through_ms,configured_ms";

fn read_routine(row: &Row<'_>) -> rusqlite::Result<ProfileRoutine> {
    Ok(ProfileRoutine {
        key: row.get(0)?,
        definition: RoutineDefinition {
            title: row.get(1)?,
            schedule: RoutineSchedule {
                anchor_ms: row.get(2)?,
                interval_ms: row.get(3)?,
                grace_ms: row.get(4)?,
                misfire: MissedOccurrencePolicy::read(row, 5)?,
            },
        },
        revision: row.get(6)?,
        enabled: row.get(7)?,
        next_ms: row.get(8)?,
        processed_through_ms: row.get(9)?,
        configured_ms: row.get(10)?,
    })
}

pub(crate) fn find(
    db: &Connection,
    scope: ProfileScope<'_>,
    key: &str,
) -> Result<(i64, ProfileRoutine)> {
    db.query_row(
        &format!(
            "SELECT {ROUTINE_COLUMNS},id FROM profile_routines WHERE profile=?1 AND routine_key=?2"
        ),
        params![scope.profile, key],
        |row| Ok((row.get(11)?, read_routine(row)?)),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn config_event(
    db: &Connection,
    id: i64,
    revision: i64,
    scope: ProfileScope<'_>,
    command: &str,
    now: i64,
) -> Result<()> {
    db.execute(
        "INSERT INTO profile_routine_config_events(routine,revision,command,actor_ref,recorded_ms)
         VALUES (?1,?2,?3,?4,?5)",
        params![id, revision, command, scope.actor, now],
    )?;
    Ok(())
}

struct DueRoutine {
    id: i64,
    key: String,
    revision: i64,
    first: i64,
    interval: Option<i64>,
    grace: i64,
    policy: MissedOccurrencePolicy,
}

pub(crate) struct DueWindow {
    pub(crate) considered: i64,
    pub(crate) last: i64,
    pub(crate) following: Option<i64>,
    pub(crate) disposition: RoutineDisposition,
}

pub(crate) fn due_window(
    first: i64,
    interval: Option<i64>,
    grace: i64,
    policy: MissedOccurrencePolicy,
    now: i64,
) -> DueWindow {
    let (considered, last, following) = match interval {
        Some(interval) => {
            let elapsed = (now - first) / interval;
            let last = first + elapsed * interval;
            let following = last + interval;
            (
                elapsed + 1,
                last,
                (following <= MAX_MS).then_some(following),
            )
        }
        None => (1, first, None),
    };
    let lateness = now - last;
    let disposition = if lateness <= grace {
        RoutineDisposition::Scheduled
    } else if policy == MissedOccurrencePolicy::CoalesceLatest && lateness <= MAX_CATCH_UP_MS {
        RoutineDisposition::CatchUp
    } else {
        RoutineDisposition::Skipped
    };
    DueWindow {
        considered,
        last,
        following,
        disposition,
    }
}

fn consider(db: &Connection, due: &DueRoutine, now: i64) -> Result<()> {
    let DueWindow {
        considered,
        last,
        following,
        disposition,
    } = due_window(due.first, due.interval, due.grace, due.policy, now);
    let records_occurrence = disposition != RoutineDisposition::Skipped;
    if records_occurrence {
        db.execute(
            "INSERT INTO profile_routine_occurrences(routine,scheduled_ms,revision,kind,recorded_ms)
             VALUES (?1,?2,?3,?4,?5)",
            params![due.id, last, due.revision, disposition.name(), now],
        )?;
        crate::profile_routine_delivery::capture(db, due.id, last, disposition, now)?;
    }
    db.execute(
        "UPDATE profile_routines SET next_ms=?2,processed_through_ms=?3 WHERE id=?1",
        params![due.id, following, last],
    )?;
    db.execute(
        "INSERT INTO profile_routine_decisions
           (routine,revision,first_ms,through_ms,considered,skipped,disposition,recorded_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            due.id,
            due.revision,
            due.first,
            last,
            considered,
            considered - i64::from(records_occurrence),
            disposition.name(),
            now
        ],
    )?;
    Ok(())
}

impl SqliteStore {
    /// The clock closure can also revalidate the live session at the commit boundary.
    pub fn create_routine(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        definition: RoutineDefinition,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<ProfileRoutine> {
        validate_key(key)?;
        definition.validate()?;
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let schedule = definition.schedule;
        let id = tx
            .query_row(
                "INSERT INTO profile_routines
                   (profile,routine_key,title,anchor_ms,interval_ms,grace_ms,misfire,revision,enabled,configured_ms)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,1,0,?8) ON CONFLICT(profile,routine_key) DO NOTHING
                 RETURNING id",
                params![scope.profile, key, definition.title, schedule.anchor_ms, schedule.interval_ms,
                        schedule.grace_ms, schedule.misfire.name(), now],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Conflict("routine key already exists".into()))?;
        config_event(&tx, id, 1, scope, "create", now)?;
        clock()?;
        tx.commit()?;
        Ok(ProfileRoutine {
            key: key.to_owned(),
            definition,
            revision: 1,
            enabled: false,
            next_ms: None,
            processed_through_ms: None,
            configured_ms: now,
        })
    }

    pub fn change_routine(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        expected: i64,
        command: RoutineCommand,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<ProfileRoutine> {
        validate_key(key)?;
        if !(1..=MAX_JSON_REVISION).contains(&expected) {
            return Err(Error::Invalid("invalid routine revision".into()));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let (id, mut routine) = find(&tx, scope, key)?;
        if routine.revision != expected {
            return Err(Error::Conflict("routine revision changed".into()));
        }
        if expected == MAX_JSON_REVISION {
            return Err(Error::Conflict("routine revision exhausted".into()));
        }
        if routine.enabled != matches!(command, RoutineCommand::Pause) {
            return Err(Error::Conflict("invalid routine transition".into()));
        }
        routine.revision += 1;
        routine.configured_ms = routine.configured_ms.max(now);
        routine.enabled = matches!(command, RoutineCommand::Enable);
        let action = match command {
            RoutineCommand::Replace { definition } => {
                definition.validate()?;
                routine.definition = definition;
                "replace"
            }
            RoutineCommand::Enable => "enable",
            RoutineCommand::Pause => "pause",
        };
        let schedule = routine.definition.schedule;
        let lower = routine
            .processed_through_ms
            .map_or(routine.configured_ms, |last| {
                routine.configured_ms.max(last + 1)
            });
        routine.next_ms = if routine.enabled {
            schedule.first_at_or_after(lower)
        } else {
            None
        };
        let changed = tx.execute(
            "UPDATE profile_routines
                SET title=?1,anchor_ms=?2,interval_ms=?3,grace_ms=?4,misfire=?5,
                    revision=?6,enabled=?7,next_ms=?8,configured_ms=?9
              WHERE id=?10 AND revision=?11",
            params![
                routine.definition.title,
                schedule.anchor_ms,
                schedule.interval_ms,
                schedule.grace_ms,
                schedule.misfire.name(),
                routine.revision,
                routine.enabled,
                routine.next_ms,
                routine.configured_ms,
                id,
                expected
            ],
        )?;
        if changed != 1 {
            return Err(Error::Conflict("routine revision changed".into()));
        }
        config_event(
            &tx,
            id,
            routine.revision,
            scope,
            action,
            routine.configured_ms,
        )?;
        clock()?;
        tx.commit()?;
        Ok(routine)
    }

    /// Read-only probe so an idle supervisor does not take SQLite's write lock.
    pub fn has_due_routines(
        &self,
        profile: &str,
        allowed_profiles: &BTreeSet<String>,
        now: i64,
    ) -> Result<bool> {
        validate_planner_profile(profile, allowed_profiles)?;
        let now = validate_ms(now)?;
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM profile_routines
               WHERE profile=?1 AND enabled=1 AND next_ms IS NOT NULL AND next_ms<=?2)",
            params![profile, now],
            |row| row.get(0),
        )?)
    }

    /// Used by the trusted scheduler. The allowlist comes from server configuration.
    pub fn plan_due_routines(
        &mut self,
        profile: &str,
        allowed_profiles: &BTreeSet<String>,
        limit: u32,
        clock: impl FnOnce() -> Result<i64>,
    ) -> Result<Vec<String>> {
        validate_planner_profile(profile, allowed_profiles)?;
        if !(1..=MAX_BATCH).contains(&limit) {
            return Err(Error::Invalid("invalid routine batch limit".into()));
        }
        let tx = self.write()?;
        let now = validate_ms(clock()?)?;
        let due = tx
            .prepare(
                "SELECT id,routine_key,revision,next_ms,interval_ms,grace_ms,misfire FROM profile_routines
                 WHERE profile=?1 AND enabled=1 AND next_ms IS NOT NULL AND next_ms<=?2
                 ORDER BY next_ms,routine_key LIMIT ?3"
            )?
            .query_map(params![profile, now, limit], |row| {
                Ok(DueRoutine {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    revision: row.get(2)?,
                    first: row.get(3)?,
                    interval: row.get(4)?,
                    grace: row.get(5)?,
                    policy: MissedOccurrencePolicy::read(row, 6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for routine in &due {
            consider(&tx, routine, now)?;
        }
        tx.commit()?;
        Ok(due.into_iter().map(|routine| routine.key).collect())
    }

    pub fn routines(
        &self,
        scope: ProfileScope<'_>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<RoutinePage<ProfileRoutine, String>> {
        if let Some(cursor) = after {
            validate_key(cursor)?;
        }
        let outcomes = self
            .connection
            .prepare(&format!(
                "SELECT {ROUTINE_COLUMNS} FROM profile_routines
                 WHERE profile=?1 AND routine_key>?2 ORDER BY routine_key LIMIT ?3"
            ))?
            .query_map(
                params![scope.profile, after.unwrap_or_default(), page_size(limit)?],
                read_routine,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(RoutinePage::new(outcomes, limit, |routine| {
            routine.key.clone()
        }))
    }

    pub fn routine_snapshot(
        &self,
        scope: ProfileScope<'_>,
        key: &str,
        cursors: RoutineHistoryCursors,
        limit: u32,
    ) -> Result<RoutineSnapshot> {
        validate_key(key)?;
        let size = page_size(limit)?;
        let revision = cursors.after_revision.unwrap_or(0);
        if !(0..=MAX_JSON_REVISION).contains(&revision) {
            return Err(Error::Invalid("invalid routine history revision".into()));
        }
        let decision_ms = cursors
            .after_decision_ms
            .map(validate_ms)
            .transpose()?
            .unwrap_or(-1);
        let occurrence_ms = cursors
            .after_occurrence_ms
            .map(validate_ms)
            .transpose()?
            .unwrap_or(-1);
        let snapshot = self.connection.unchecked_transaction()?;
        let (id, routine) = find(&snapshot, scope, key)?;
        let configurations = snapshot
            .prepare(
                "SELECT revision,command,recorded_ms FROM profile_routine_config_events
                 WHERE routine=?1 AND revision>?2 ORDER BY revision LIMIT ?3",
            )?
            .query_map(params![id, revision, size], |row| {
                Ok(RoutineConfigEvent {
                    revision: row.get(0)?,
                    command: row.get(1)?,
                    recorded_ms: row.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let decisions = snapshot
            .prepare(
                "SELECT revision,first_ms,through_ms,considered,skipped,disposition,recorded_ms
                   FROM profile_routine_decisions WHERE routine=?1 AND first_ms>?2 ORDER BY first_ms LIMIT ?3",
            )?
            .query_map(params![id, decision_ms, size], |row| {
                Ok(RoutineDecision {
                    revision: row.get(0)?,
                    first_ms: row.get(1)?,
                    through_ms: row.get(2)?,
                    considered: row.get(3)?,
                    skipped: row.get(4)?,
                    disposition: RoutineDisposition::read(row, 5)?,
                    recorded_ms: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let occurrences = snapshot
            .prepare(
                "SELECT scheduled_ms,revision,kind,recorded_ms FROM profile_routine_occurrences
                 WHERE routine=?1 AND scheduled_ms>?2 ORDER BY scheduled_ms LIMIT ?3",
            )?
            .query_map(params![id, occurrence_ms, size], |row| {
                Ok(RoutineOccurrence {
                    scheduled_ms: row.get(0)?,
                    revision: row.get(1)?,
                    kind: RoutineDisposition::read(row, 2)?,
                    recorded_ms: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        snapshot.commit()?;
        Ok(RoutineSnapshot {
            routine,
            configurations: RoutinePage::new(configurations, limit, |event| event.revision),
            decisions: RoutinePage::new(decisions, limit, |event| event.first_ms),
            occurrences: RoutinePage::new(occurrences, limit, |event| event.scheduled_ms),
        })
    }
}
