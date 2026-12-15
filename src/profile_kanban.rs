//! Profile-local Kanban boards with manual transitions and revisioned dependency graphs.
use crate::model::{Error, MAX_JSON_REVISION, Result, valid_id, valid_text};
use crate::profile_scope::ProfileScope;
use crate::sqlite::SqliteStore;
use rusqlite::{Connection, OptionalExtension, Row, params, types::ValueRef};
use serde::{Deserialize, Serialize};

pub(crate) const SCHEMA_VERSION: i64 = 17;
pub(crate) const SCHEMA: &str = "
CREATE TABLE profile_kanban_boards (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    board_key TEXT NOT NULL,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    updated_ms INTEGER NOT NULL,
    UNIQUE(profile,board_key)
);
CREATE TABLE profile_kanban_cards (
    board INTEGER NOT NULL REFERENCES profile_kanban_boards(id),
    id INTEGER NOT NULL,
    card_key TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('todo','in_progress','done','cancelled')),
    PRIMARY KEY(board,id),
    UNIQUE(board,card_key)
);
CREATE TABLE profile_kanban_dependencies (
    board INTEGER NOT NULL,
    card INTEGER NOT NULL,
    requires INTEGER NOT NULL,
    CHECK(card<>requires),
    PRIMARY KEY(board,card,requires),
    FOREIGN KEY(board,card) REFERENCES profile_kanban_cards(board,id),
    FOREIGN KEY(board,requires) REFERENCES profile_kanban_cards(board,id)
);
CREATE TABLE profile_kanban_events (
    board INTEGER NOT NULL REFERENCES profile_kanban_boards(id),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    command TEXT NOT NULL CHECK(command IN ('create_board','create_card','rename_card',
        'add_dependency','remove_dependency','start','pause','complete','cancel')),
    card INTEGER,
    related INTEGER,
    state TEXT CHECK(state IN ('todo','in_progress','done','cancelled')),
    recorded_ms INTEGER NOT NULL,
    actor_ref TEXT NOT NULL,
    PRIMARY KEY(board,revision),
    FOREIGN KEY(board,card) REFERENCES profile_kanban_cards(board,id),
    FOREIGN KEY(board,related) REFERENCES profile_kanban_cards(board,id)
);
PRAGMA user_version=17;
";

const MAX_CARDS: u32 = 256;
const MAX_EDGES: u32 = 1024;
const MAX_PREREQUISITES: u32 = 16;
const MAX_PAGE: u32 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CardState {
    Todo,
    InProgress,
    Done,
    Cancelled,
}

impl CardState {
    fn parse(row: &Row<'_>, index: usize) -> rusqlite::Result<Self> {
        match row.get_ref(index)?.as_str()? {
            "todo" => Ok(Self::Todo),
            "in_progress" => Ok(Self::InProgress),
            "done" => Ok(Self::Done),
            "cancelled" => Ok(Self::Cancelled),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::InProgress => "in_progress",
            Self::Done => "done",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KanbanChange {
    pub key: String,
    pub command: KanbanCommand,
}

#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum KanbanCommand {
    CreateCard { title: String },
    RenameCard { title: String },
    AddDependency { requires: String },
    RemoveDependency { requires: String },
    Start {},
    Pause {},
    Complete { confirmed: bool },
    Cancel { confirmed: bool },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanBoard {
    pub key: String,
    pub title: String,
    pub revision: i64,
    pub updated_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanCard {
    pub id: i64,
    pub key: String,
    pub title: String,
    pub state: CardState,
    pub blocked: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanDependency {
    pub card: i64,
    pub requires: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanEvent {
    pub revision: i64,
    pub command: String,
    pub card: Option<i64>,
    pub related: Option<i64>,
    pub state: Option<CardState>,
    pub recorded_ms: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanPage {
    pub boards: Vec<KanbanBoard>,
    pub next_after: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct KanbanSnapshot {
    pub board: KanbanBoard,
    pub cards: Vec<KanbanCard>,
    pub dependencies: Vec<KanbanDependency>,
    pub events: Vec<KanbanEvent>,
    pub next_after: Option<i64>,
}

struct Activity {
    command: &'static str,
    card: Option<i64>,
    related: Option<i64>,
    state: Option<CardState>,
}

fn validate_key(key: &str) -> Result<()> {
    if !valid_id(key) {
        return Err(Error::Invalid("invalid Kanban key".into()));
    }
    Ok(())
}

fn validate_title(title: &str) -> Result<()> {
    if !valid_text(title, 160, false) {
        return Err(Error::Invalid("invalid Kanban title".into()));
    }
    Ok(())
}

fn page_size(limit: u32) -> Result<i64> {
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(Error::Invalid("invalid Kanban page limit".into()));
    }
    Ok(i64::from(limit) + 1)
}

fn board_row(row: &Row<'_>) -> rusqlite::Result<KanbanBoard> {
    Ok(KanbanBoard {
        key: row.get(0)?,
        title: row.get(1)?,
        revision: row.get(2)?,
        updated_ms: row.get(3)?,
    })
}

fn board_by_key(db: &Connection, scope: ProfileScope<'_>, key: &str) -> Result<(i64, KanbanBoard)> {
    db.query_row(
        "SELECT board_key,title,revision,updated_ms,id FROM profile_kanban_boards WHERE profile=?1 AND board_key=?2",
        params![scope.profile, key],
        |row| Ok((row.get(4)?, board_row(row)?)),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn card_by_key(db: &Connection, board: i64, key: &str) -> Result<(i64, CardState)> {
    db.query_row(
        "SELECT id,state FROM profile_kanban_cards WHERE board=?1 AND card_key=?2",
        params![board, key],
        |row| Ok((row.get(0)?, CardState::parse(row, 1)?)),
    )
    .optional()?
    .ok_or(Error::NotFound)
}

fn event(
    db: &Connection,
    board: i64,
    revision: &KanbanBoard,
    action: Activity,
    scope: ProfileScope<'_>,
) -> Result<()> {
    db.execute(
        "INSERT INTO profile_kanban_events(board,revision,command,card,related,state,recorded_ms,actor_ref)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![board, revision.revision, action.command, action.card, action.related,
                action.state.map(CardState::name), revision.updated_ms, scope.actor],
    )?;
    Ok(())
}

fn create_card(db: &Connection, board: i64, key: &str, title: &str) -> Result<Activity> {
    validate_title(title)?;
    let count: u32 = db.query_row(
        "SELECT count(*) FROM profile_kanban_cards WHERE board=?1",
        [board],
        |row| row.get(0),
    )?;
    if count >= MAX_CARDS {
        return Err(Error::Capacity);
    }
    let inserted = db.execute(
        "INSERT INTO profile_kanban_cards(id,board,card_key,title,state)
         SELECT COALESCE(max(id),0)+1,?1,?2,?3,'todo' FROM profile_kanban_cards WHERE board=?1
         ON CONFLICT(board,card_key) DO NOTHING",
        params![board, key, title],
    )?;
    if inserted != 1 {
        return Err(Error::Conflict("Kanban card key already exists".into()));
    }
    let (id, state) = card_by_key(db, board, key)?;
    Ok(Activity {
        command: "create_card",
        card: Some(id),
        related: None,
        state: Some(state),
    })
}

fn add_dependency(db: &Connection, board: i64, card: i64, requires: i64) -> Result<()> {
    let reaches_card: bool = db.query_row(
        "WITH RECURSIVE ancestors(id) AS (
            SELECT ?1
            UNION
            SELECT d.requires FROM profile_kanban_dependencies d JOIN ancestors a ON d.card=a.id
            WHERE d.board=?2
         )
         SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?3)",
        params![requires, board, card],
        |row| row.get(0),
    )?;
    if reaches_card {
        return Err(Error::Conflict(
            "Kanban dependency would form a cycle".into(),
        ));
    }
    let (total, direct): (u32, u32) = db.query_row(
        "SELECT count(*),count(CASE WHEN card=?2 THEN 1 END)
         FROM profile_kanban_dependencies WHERE board=?1",
        params![board, card],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if total >= MAX_EDGES || direct >= MAX_PREREQUISITES {
        return Err(Error::Capacity);
    }
    if db.execute(
        "INSERT INTO profile_kanban_dependencies(board,card,requires) VALUES(?1,?2,?3)
         ON CONFLICT DO NOTHING",
        params![board, card, requires],
    )? != 1
    {
        return Err(Error::Conflict("Kanban dependency already exists".into()));
    }
    Ok(())
}

fn dependency_change(
    db: &Connection,
    board: i64,
    card: i64,
    state: CardState,
    key: &str,
    remove: bool,
) -> Result<Activity> {
    if state != CardState::Todo {
        return Err(Error::Conflict(
            "pause this card before changing dependencies".into(),
        ));
    }
    validate_key(key)?;
    let (requires, prerequisite_state) = card_by_key(db, board, key)?;
    let command = if remove {
        if db.execute(
            "DELETE FROM profile_kanban_dependencies WHERE board=?1 AND card=?2 AND requires=?3",
            params![board, card, requires],
        )? != 1
        {
            return Err(Error::NotFound);
        }
        "remove_dependency"
    } else {
        if prerequisite_state == CardState::Cancelled {
            return Err(Error::Conflict(
                "cancelled card cannot be a new prerequisite".into(),
            ));
        }
        add_dependency(db, board, card, requires)?;
        "add_dependency"
    };
    Ok(Activity {
        command,
        card: Some(card),
        related: Some(requires),
        state: Some(state),
    })
}

fn transition(
    db: &Connection,
    board: i64,
    card: i64,
    command: KanbanCommand,
    state: CardState,
) -> Result<Activity> {
    use CardState::{Cancelled, Done, InProgress, Todo};
    let (command, target) = match (command, state) {
        (KanbanCommand::Start {}, Todo) => {
            let blocked: bool = db.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM profile_kanban_dependencies d
                    JOIN profile_kanban_cards p ON p.board=d.board AND p.id=d.requires
                    WHERE d.board=?1 AND d.card=?2 AND p.state<>'done'
                 )",
                params![board, card],
                |row| row.get(0),
            )?;
            if blocked {
                return Err(Error::Conflict(
                    "Kanban card has unfinished prerequisites".into(),
                ));
            }
            ("start", InProgress)
        }
        (KanbanCommand::Pause {}, InProgress) => ("pause", Todo),
        (KanbanCommand::Complete { confirmed: true }, InProgress) => ("complete", Done),
        (KanbanCommand::Cancel { confirmed: true }, Todo | InProgress) => ("cancel", Cancelled),
        (KanbanCommand::Complete { confirmed: false }, InProgress)
        | (KanbanCommand::Cancel { confirmed: false }, Todo | InProgress) => {
            return Err(Error::Invalid(
                "Kanban terminal transition requires confirmation".into(),
            ));
        }
        _ => return Err(Error::Conflict("invalid Kanban card transition".into())),
    };
    db.execute(
        "UPDATE profile_kanban_cards SET state=?3 WHERE board=?1 AND id=?2",
        params![board, card, target.name()],
    )?;
    Ok(Activity {
        command,
        card: Some(card),
        related: None,
        state: Some(target),
    })
}

fn mutate(db: &Connection, board: i64, change: KanbanChange) -> Result<Activity> {
    if let KanbanCommand::CreateCard { title } = change.command {
        return create_card(db, board, &change.key, &title);
    }
    let (card, state) = card_by_key(db, board, &change.key)?;
    match change.command {
        KanbanCommand::RenameCard { title } => {
            if state != CardState::Todo {
                return Err(Error::Conflict(
                    "pause this card before changing its definition".into(),
                ));
            }
            validate_title(&title)?;
            db.execute(
                "UPDATE profile_kanban_cards SET title=?3 WHERE board=?1 AND id=?2",
                params![board, card, title],
            )?;
            Ok(Activity {
                command: "rename_card",
                card: Some(card),
                related: None,
                state: Some(state),
            })
        }
        KanbanCommand::AddDependency { requires } => {
            dependency_change(db, board, card, state, &requires, false)
        }
        KanbanCommand::RemoveDependency { requires } => {
            dependency_change(db, board, card, state, &requires, true)
        }
        command => transition(db, board, card, command, state),
    }
}

impl SqliteStore {
    pub fn create_kanban_board(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        title: String,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<KanbanBoard> {
        validate_key(key)?;
        validate_title(&title)?;
        let tx = self.write()?;
        let now = clock()?;
        let inserted = tx.execute(
            "INSERT INTO profile_kanban_boards(profile,board_key,title,revision,updated_ms) VALUES(?1,?2,?3,1,?4)
             ON CONFLICT(profile,board_key) DO NOTHING",
            params![scope.profile, key, title, now],
        )?;
        if inserted != 1 {
            return Err(Error::Conflict("Kanban board key already exists".into()));
        }
        let (id, board) = board_by_key(&tx, scope, key)?;
        event(
            &tx,
            id,
            &board,
            Activity {
                command: "create_board",
                card: None,
                related: None,
                state: None,
            },
            scope,
        )?;
        clock()?;
        tx.commit()?;
        Ok(board)
    }

    pub fn change_kanban_board(
        &mut self,
        scope: ProfileScope<'_>,
        key: &str,
        expected: i64,
        change: KanbanChange,
        clock: impl Fn() -> Result<i64>,
    ) -> Result<KanbanBoard> {
        validate_key(key)?;
        validate_key(&change.key)?;
        if !(1..=MAX_JSON_REVISION).contains(&expected) {
            return Err(Error::Invalid("invalid Kanban board revision".into()));
        }
        let tx = self.write()?;
        let now = clock()?;
        let (id, mut board) = board_by_key(&tx, scope, key)?;
        if board.revision != expected {
            return Err(Error::Conflict("Kanban board revision changed".into()));
        }
        if expected == MAX_JSON_REVISION {
            return Err(Error::Conflict("Kanban board revision exhausted".into()));
        }
        let action = mutate(&tx, id, change)?;
        board.revision += 1;
        board.updated_ms = board.updated_ms.max(now);
        if tx.execute(
            "UPDATE profile_kanban_boards SET revision=?3,updated_ms=?4 WHERE id=?1 AND revision=?2",
            params![id, expected, board.revision, board.updated_ms],
        )? != 1 {
            return Err(Error::Conflict("Kanban board revision changed".into()));
        }
        event(&tx, id, &board, action, scope)?;
        clock()?;
        tx.commit()?;
        Ok(board)
    }

    pub fn kanban_boards(
        &self,
        scope: ProfileScope<'_>,
        after: Option<&str>,
        limit: u32,
    ) -> Result<KanbanPage> {
        let size = page_size(limit)?;
        if let Some(cursor) = after {
            validate_key(cursor)?;
        }
        let mut statement = self.connection.prepare(
            "SELECT board_key,title,revision,updated_ms FROM profile_kanban_boards
             WHERE profile=?1 AND board_key>?2 ORDER BY board_key LIMIT ?3",
        )?;
        let mut boards = statement
            .query_map(
                params![scope.profile, after.unwrap_or_default(), size],
                board_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut next_after = None;
        if boards.len() > limit as usize {
            boards.pop();
            next_after = boards.last().map(|board| board.key.clone());
        }
        Ok(KanbanPage { boards, next_after })
    }

    pub fn kanban_snapshot(
        &self,
        scope: ProfileScope<'_>,
        key: &str,
        after: Option<i64>,
        limit: u32,
    ) -> Result<KanbanSnapshot> {
        validate_key(key)?;
        let size = page_size(limit)?;
        let after = after.unwrap_or_default();
        if !(0..=MAX_JSON_REVISION).contains(&after) {
            return Err(Error::Invalid("invalid Kanban history cursor".into()));
        }
        let snapshot = self.connection.unchecked_transaction()?;
        let (id, board) = board_by_key(&snapshot, scope, key)?;
        let cards = snapshot
            .prepare(
                "SELECT c.id,c.card_key,c.title,c.state,
                c.state='todo' AND EXISTS(
                    SELECT 1 FROM profile_kanban_dependencies d
                    JOIN profile_kanban_cards p ON p.board=d.board AND p.id=d.requires
                    WHERE d.board=c.board AND d.card=c.id AND p.state<>'done'
                )
             FROM profile_kanban_cards c WHERE c.board=?1 ORDER BY c.card_key",
            )?
            .query_map([id], |row| {
                Ok(KanbanCard {
                    id: row.get(0)?,
                    key: row.get(1)?,
                    title: row.get(2)?,
                    state: CardState::parse(row, 3)?,
                    blocked: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let dependencies = snapshot.prepare(
            "SELECT card,requires FROM profile_kanban_dependencies WHERE board=?1 ORDER BY card,requires",
        )?.query_map([id], |row| Ok(KanbanDependency { card: row.get(0)?, requires: row.get(1)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut events = snapshot
            .prepare(
                "SELECT revision,command,card,related,state,recorded_ms FROM profile_kanban_events
             WHERE board=?1 AND revision>?2 ORDER BY revision LIMIT ?3",
            )?
            .query_map(params![id, after, size], |row| {
                Ok(KanbanEvent {
                    revision: row.get(0)?,
                    command: row.get(1)?,
                    card: row.get(2)?,
                    related: row.get(3)?,
                    state: match row.get_ref(4)? {
                        ValueRef::Null => None,
                        _ => Some(CardState::parse(row, 4)?),
                    },
                    recorded_ms: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        snapshot.commit()?;
        let mut next_after = None;
        if events.len() > limit as usize {
            events.pop();
            next_after = events.last().map(|event| event.revision);
        }
        Ok(KanbanSnapshot {
            board,
            cards,
            dependencies,
            events,
            next_after,
        })
    }
}
