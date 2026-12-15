//! Durable profile goals. The caller derives the scope from a live identity.
use crate::model::{Error, Result, valid_id};
use crate::skills::SkillAccess;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: i64 = 16;
pub(crate) const SCHEMA: &str = "
CREATE TABLE profile_goals (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    goal_key TEXT NOT NULL,
    title TEXT NOT NULL,
    criteria TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('draft','active','paused','completed','cancelled')),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
    UNIQUE(profile,goal_key)
);
CREATE TABLE profile_goal_events (
    goal INTEGER NOT NULL REFERENCES profile_goals(id),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    command TEXT NOT NULL CHECK(command IN ('create','revise','activate','pause','complete','cancel')),
    state TEXT NOT NULL CHECK(state IN ('draft','active','paused','completed','cancelled')),
    recorded_ms INTEGER NOT NULL,
    actor_ref TEXT NOT NULL,
    PRIMARY KEY(goal,revision)
);
PRAGMA user_version=16;
";

const MAX_REVISION: i64 = (1 << 53) - 1;
const MAX_PAGE: u32 = 50;

#[derive(Clone, Copy)]
pub struct GoalScope<'a> {
    profile: &'a str,
    actor: &'a str,
}

impl<'a> GoalScope<'a> {
    /// The application must obtain both actor and access from the same live login.
    pub fn new(access: SkillAccess<'a>, profile: &'a str, actor: &'a str) -> Result<Self> {
        if !matches!(access, SkillAccess::Profile(current) if current == profile)
            || !valid_id(profile)
            || !valid_id(actor)
        {
            return Err(Error::Forbidden);
        }
        Ok(Self { profile, actor })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoalDefinition {
    pub title: String,
    pub criteria: String,
}

impl GoalDefinition {
    fn validate(&self) -> Result<()> {
        fn valid(text: &str, limit: usize, multiline: bool) -> bool {
            !text.trim_matches([' ', '\t', '\r', '\n']).is_empty()
                && text.len() <= limit
                && text
                    .chars()
                    .all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\t')))
        }

        if !valid(&self.title, 160, false) || !valid(&self.criteria, 2048, true) {
            return Err(Error::Invalid("invalid goal title or criteria".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalState {
    Draft,
    Active,
    Paused,
    Completed,
    Cancelled,
}

impl GoalState {
    fn name(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

fn read_state(row: &Row<'_>, index: usize) -> rusqlite::Result<GoalState> {
    match row.get_ref(index)?.as_str()? {
        "draft" => Ok(GoalState::Draft),
        "active" => Ok(GoalState::Active),
        "paused" => Ok(GoalState::Paused),
        "completed" => Ok(GoalState::Completed),
        "cancelled" => Ok(GoalState::Cancelled),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoalCommand {
    Revise { title: String, criteria: String },
    Activate {},
    Pause {},
    Complete { confirmed: bool },
    Cancel {},
}

impl GoalCommand {
    fn transition(self, goal: &mut ProfileGoal) -> Result<&'static str> {
        use GoalState::{Active, Cancelled, Completed, Draft, Paused};

        let (event, state) = match (self, goal.summary.state) {
            (Self::Revise { title, criteria }, state @ (Draft | Paused)) => {
                let definition = GoalDefinition { title, criteria };
                definition.validate()?;
                goal.summary.title = definition.title;
                goal.criteria = definition.criteria;
                ("revise", state)
            }
            (Self::Activate {}, Draft | Paused) => ("activate", Active),
            (Self::Pause {}, Active) => ("pause", Paused),
            (Self::Complete { confirmed: true }, Active) => ("complete", Completed),
            (Self::Complete { confirmed: false }, Active) => {
                return Err(Error::Invalid(
                    "goal completion requires confirmation".into(),
                ));
            }
            (Self::Cancel {}, Draft | Active | Paused) => ("cancel", Cancelled),
            _ => return Err(Error::Conflict("invalid goal state transition".into())),
        };
        goal.summary.state = state;
        Ok(event)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GoalSummary {
    pub key: String,
    pub title: String,
    pub state: GoalState,
    pub revision: i64,
    pub created_ms: i64,
    pub updated_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ProfileGoal {
    #[serde(flatten)]
    pub summary: GoalSummary,
    pub criteria: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GoalEvent {
    pub revision: i64,
    pub command: String,
    pub state: GoalState,
    pub recorded_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GoalPage {
    pub goals: Vec<GoalSummary>,
    pub next_after: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct GoalHistory {
    pub goal: ProfileGoal,
    pub events: Vec<GoalEvent>,
    pub next_after: Option<i64>,
}

fn key_is_valid(key: &str) -> Result<()> {
    if !valid_id(key) {
        return Err(Error::Invalid("invalid goal key".into()));
    }
    Ok(())
}

fn page_size(limit: u32) -> Result<i64> {
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(Error::Invalid("invalid goal page limit".into()));
    }
    Ok(i64::from(limit) + 1)
}

fn summary(row: &Row<'_>) -> rusqlite::Result<GoalSummary> {
    Ok(GoalSummary {
        key: row.get(0)?,
        title: row.get(1)?,
        state: read_state(row, 2)?,
        revision: row.get(3)?,
        created_ms: row.get(4)?,
        updated_ms: row.get(5)?,
    })
}

fn find_goal(db: &Connection, scope: GoalScope<'_>, key: &str) -> Result<(i64, ProfileGoal)> {
    db.query_row(
        "SELECT goal_key,title,state,revision,created_ms,updated_ms,criteria,id
         FROM profile_goals WHERE profile=?1 AND goal_key=?2",
        params![scope.profile, key],
        |row| {
            Ok((
                row.get(7)?,
                ProfileGoal {
                    summary: summary(row)?,
                    criteria: row.get(6)?,
                },
            ))
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn record_event(
    db: &Connection,
    id: i64,
    goal: &GoalSummary,
    command: &str,
    scope: GoalScope<'_>,
) -> Result<()> {
    db.execute(
        "INSERT INTO profile_goal_events(goal,revision,command,state,recorded_ms,actor_ref)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![
            id,
            goal.revision,
            command,
            goal.state.name(),
            goal.updated_ms,
            scope.actor
        ],
    )?;
    Ok(())
}

impl SqliteStore {
    pub fn create_goal(
        &mut self,
        scope: GoalScope<'_>,
        key: &str,
        definition: GoalDefinition,
        now: i64,
    ) -> Result<ProfileGoal> {
        self.create_goal_with_clock(scope, key, definition, || Ok(now))
    }

    pub fn create_goal_with_clock(
        &mut self,
        scope: GoalScope<'_>,
        key: &str,
        definition: GoalDefinition,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<ProfileGoal> {
        key_is_valid(key)?;
        definition.validate()?;
        let tx = self.write()?;
        let now = clock()?;
        let inserted = tx.execute(
            "INSERT INTO profile_goals(profile,goal_key,title,criteria,state,revision,created_ms,updated_ms)
             VALUES(?1,?2,?3,?4,'draft',1,?5,?5) ON CONFLICT(profile,goal_key) DO NOTHING",
            params![scope.profile, key, definition.title, definition.criteria, now],
        )?;
        if inserted != 1 {
            return Err(Error::Conflict("goal key already exists".into()));
        }
        let (id, goal) = find_goal(&tx, scope, key)?;
        record_event(&tx, id, &goal.summary, "create", scope)?;
        clock()?;
        tx.commit()?;
        Ok(goal)
    }

    pub fn change_goal(
        &mut self,
        scope: GoalScope<'_>,
        key: &str,
        expected_revision: i64,
        command: GoalCommand,
        now: i64,
    ) -> Result<ProfileGoal> {
        self.change_goal_with_clock(scope, key, expected_revision, command, || Ok(now))
    }

    pub fn change_goal_with_clock(
        &mut self,
        scope: GoalScope<'_>,
        key: &str,
        expected_revision: i64,
        command: GoalCommand,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<ProfileGoal> {
        key_is_valid(key)?;
        if !(1..=MAX_REVISION).contains(&expected_revision) {
            return Err(Error::Invalid("invalid goal revision".into()));
        }
        let tx = self.write()?;
        let now = clock()?;
        let (id, mut goal) = find_goal(&tx, scope, key)?;
        if goal.summary.revision != expected_revision {
            return Err(Error::Conflict("goal revision changed".into()));
        }
        if expected_revision == MAX_REVISION {
            return Err(Error::Conflict("goal revision exhausted".into()));
        }
        let event = command.transition(&mut goal)?;
        let meta = &mut goal.summary;
        meta.revision += 1;
        meta.updated_ms = now.max(meta.updated_ms);
        let updated = tx.execute(
            "UPDATE profile_goals SET title=?1,criteria=?2,state=?3,revision=?4,updated_ms=?5
             WHERE id=?6 AND revision=?7",
            params![
                meta.title,
                goal.criteria,
                meta.state.name(),
                meta.revision,
                meta.updated_ms,
                id,
                expected_revision
            ],
        )?;
        if updated != 1 {
            return Err(Error::Conflict("goal revision changed".into()));
        }
        record_event(&tx, id, meta, event, scope)?;
        clock()?;
        tx.commit()?;
        Ok(goal)
    }

    pub fn goal(&self, scope: GoalScope<'_>, key: &str) -> Result<ProfileGoal> {
        key_is_valid(key)?;
        find_goal(&self.connection, scope, key).map(|(_, goal)| goal)
    }

    pub fn goals(&self, scope: GoalScope<'_>, after: Option<&str>, limit: u32) -> Result<GoalPage> {
        if let Some(cursor) = after {
            key_is_valid(cursor)?;
        }
        let mut statement = self.connection.prepare(
            "SELECT goal_key,title,state,revision,created_ms,updated_ms FROM profile_goals
             WHERE profile=?1 AND goal_key>?2 ORDER BY goal_key LIMIT ?3",
        )?;
        let mut goals = statement
            .query_map(
                params![scope.profile, after.unwrap_or_default(), page_size(limit)?],
                summary,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut next_after = None;
        if goals.len() > limit as usize {
            goals.pop();
            next_after = goals.last().map(|goal| goal.key.clone());
        }
        Ok(GoalPage { goals, next_after })
    }

    pub fn goal_history(
        &self,
        scope: GoalScope<'_>,
        key: &str,
        after: Option<i64>,
        limit: u32,
    ) -> Result<GoalHistory> {
        key_is_valid(key)?;
        let cursor = after.unwrap_or(0);
        if !(0..=MAX_REVISION).contains(&cursor) {
            return Err(Error::Invalid("invalid goal history cursor".into()));
        }
        let snapshot = self.connection.unchecked_transaction()?;
        let (id, goal) = find_goal(&snapshot, scope, key)?;
        let mut events = {
            let mut statement = snapshot.prepare(
                "SELECT revision,command,state,recorded_ms FROM profile_goal_events
                 WHERE goal=?1 AND revision>?2 ORDER BY revision LIMIT ?3",
            )?;
            statement
                .query_map(params![id, cursor, page_size(limit)?], |row| {
                    Ok(GoalEvent {
                        revision: row.get(0)?,
                        command: row.get(1)?,
                        state: read_state(row, 2)?,
                        recorded_ms: row.get(3)?,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        snapshot.commit()?;
        let mut next_after = None;
        if events.len() > limit as usize {
            events.pop();
            next_after = events.last().map(|event| event.revision);
        }
        Ok(GoalHistory {
            goal,
            events,
            next_after,
        })
    }
}
