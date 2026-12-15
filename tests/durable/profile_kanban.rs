use super::{CURRENT_SCHEMA_VERSION, Database, remove_profile_kanban_schema};
use reddington::model::{Error, Result};
use reddington::profile_goals::{GoalDefinition, GoalScope};
use reddington::profile_kanban::{CardState, KanbanBoard, KanbanChange, KanbanCommand};
use reddington::profile_scope::ProfileScope;
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use serde_json::json;
use std::sync::Barrier;

fn scope(profile: &str) -> ProfileScope<'_> {
    ProfileScope::new(SkillAccess::Profile(profile), profile, "fixture-member").unwrap()
}

fn board(store: &mut SqliteStore, key: &str) -> KanbanBoard {
    store
        .create_kanban_board(scope("alpha"), key, "Review queue".into(), || Ok(100))
        .unwrap()
}

fn update(
    store: &mut SqliteStore,
    board: &str,
    card: &str,
    expected: i64,
    command: KanbanCommand,
) -> Result<KanbanBoard> {
    store.change_kanban_board(
        scope("alpha"),
        board,
        expected,
        KanbanChange {
            key: card.into(),
            command,
        },
        || Ok(102),
    )
}

fn create_card(store: &mut SqliteStore, board: &str, key: &str, expected: i64) -> i64 {
    update(
        store,
        board,
        key,
        expected,
        KanbanCommand::CreateCard {
            title: format!("Card {key}"),
        },
    )
    .unwrap()
    .revision
}

fn add(key: &str) -> KanbanCommand {
    KanbanCommand::AddDependency {
        requires: key.into(),
    }
}

fn remove(key: &str) -> KanbanCommand {
    KanbanCommand::RemoveDependency {
        requires: key.into(),
    }
}

#[test]
fn v16_migration_preserves_existing_goals_and_supports_board_events() {
    let database = Database::new();
    let goal_access =
        GoalScope::new(SkillAccess::Profile("alpha"), "alpha", "fixture-member").unwrap();
    let original = database
        .open()
        .create_goal(
            goal_access,
            "review",
            GoalDefinition {
                title: "Review".into(),
                criteria: "Check all totals.".into(),
            },
            10,
        )
        .unwrap();
    let file = database.0.join("ledger.sqlite");
    let previous = Connection::open(&file).unwrap();
    remove_profile_kanban_schema(&previous);
    previous.execute_batch("PRAGMA user_version=16;").unwrap();
    drop(previous);

    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        16
    );
    let mut store = database.open();
    let saved_goal = store.goal_history(goal_access, "review", None, 1).unwrap();
    assert_eq!(saved_goal.goal, original);
    assert_eq!(saved_goal.events.len(), 1);
    assert_eq!(board(&mut store, "weekly").revision, 1);
    let view = store
        .kanban_snapshot(scope("alpha"), "weekly", None, 10)
        .unwrap();
    assert_eq!(view.events[0].command, "create_board");
    assert!(view.cards.is_empty());
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn board_scope_survives_login_changes_and_foreign_keys_fence_neighbor_boards() {
    let database = Database::new();
    let mut store = database.open();
    for key in ["a", "z"] {
        board(&mut store, key);
    }
    store
        .create_kanban_board(scope("beta"), "a", "Beta".into(), || Ok(100))
        .unwrap();
    assert!(matches!(
        ProfileScope::new(SkillAccess::Operator("operator"), "alpha", "operator"),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        ProfileScope::new(SkillAccess::Profile("beta"), "alpha", "member"),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        ProfileScope::new(SkillAccess::Legacy, "alpha", "local"),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.kanban_snapshot(scope("beta"), "z", None, 10),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.change_kanban_board(
            scope("beta"),
            "z",
            1,
            KanbanChange {
                key: "duplicate".into(),
                command: KanbanCommand::Cancel { confirmed: true },
            },
            || Ok(105)
        ),
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.kanban_boards(scope("beta"), None, 50).unwrap().boards[0].title,
        "Beta"
    );

    create_card(&mut store, "a", "own", 1);
    let z = create_card(&mut store, "z", "other-first", 1);
    create_card(&mut store, "z", "foreign", z);
    assert!(matches!(
        update(&mut store, "a", "own", 2, add("foreign")),
        Err(Error::NotFound)
    ));
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.pragma_update(None, "foreign_keys", true).unwrap();
    let board_id: i64 = raw
        .query_row(
            "SELECT id FROM profile_kanban_boards WHERE profile='alpha' AND board_key='a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        raw.execute(
            "INSERT INTO profile_kanban_dependencies(board,card,requires) VALUES(?1,1,2)",
            [board_id],
        )
        .unwrap_err()
        .to_string()
        .contains("FOREIGN KEY")
    );

    let renewed = ProfileScope::new(SkillAccess::Profile("alpha"), "alpha", "renewed").unwrap();
    let first = store.kanban_boards(renewed, None, 1).unwrap();
    assert_eq!(first.next_after.as_deref(), Some("a"));
    let tail = store
        .kanban_boards(renewed, first.next_after.as_deref(), 1)
        .unwrap();
    assert_eq!(tail.boards[0].key, "z");
    assert_eq!(tail.next_after, None);
    assert!(store.kanban_boards(renewed, None, 51).is_err());
    assert!(store.kanban_snapshot(renewed, "a", Some(-1), 50).is_err());
    let first_events = store.kanban_snapshot(renewed, "a", None, 1).unwrap();
    let last = store
        .kanban_snapshot(renewed, "a", first_events.next_after, 1)
        .unwrap();
    assert_eq!(last.events[0].revision, 2);
    assert_eq!(last.next_after, None);
    assert_eq!(last.cards[0].id, 1);
    assert_eq!(
        serde_json::to_value(&last.events[0]).unwrap(),
        json!({"revision": 2, "command": "create_card", "card": 1,
                      "related": null, "state": "todo", "recorded_ms": 102})
    );
    assert_eq!(last.board.revision, 2);
}

#[test]
fn readiness_tracks_the_diamond_and_rejects_cycles() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let mut revision = board(&mut store, "diamond").revision;
    for key in ["a", "b", "c", "d"] {
        revision = create_card(&mut store, "diamond", key, revision);
    }
    for (card, prerequisite) in [("b", "a"), ("c", "a"), ("d", "b"), ("d", "c")] {
        revision = update(&mut store, "diamond", card, revision, add(prerequisite))
            .unwrap()
            .revision;
    }
    assert!(matches!(
        update(&mut store, "diamond", "a", revision, add("d")),
        Err(Error::Conflict(_))
    ));
    for key in ["a", "b", "c"] {
        assert!(matches!(
            update(
                &mut store,
                "diamond",
                "d",
                revision,
                KanbanCommand::Start {}
            ),
            Err(Error::Conflict(_))
        ));
        revision = update(
            &mut store,
            "diamond",
            key,
            revision,
            KanbanCommand::Start {},
        )
        .unwrap()
        .revision;
        revision = update(
            &mut store,
            "diamond",
            key,
            revision,
            KanbanCommand::Complete { confirmed: true },
        )
        .unwrap()
        .revision;
    }
    let ready = store
        .kanban_snapshot(scope("alpha"), "diamond", None, 50)
        .unwrap();
    assert_eq!(ready.board.revision, revision);
    assert_eq!(ready.dependencies.len(), 4);
    assert!(!ready.cards.last().unwrap().blocked);
    update(
        &mut store,
        "diamond",
        "d",
        revision,
        KanbanCommand::Start {},
    )
    .unwrap();
    assert_eq!(
        store
            .kanban_snapshot(scope("alpha"), "diamond", None, 50)
            .unwrap()
            .cards[3]
            .state,
        CardState::InProgress
    );
}

#[test]
fn cancelled_prerequisite_requires_explicit_removal_and_terminal_states_are_stable() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let mut revision = board(&mut store, "work").revision;
    for key in ["first", "next"] {
        revision = create_card(&mut store, "work", key, revision);
    }
    revision = update(&mut store, "work", "next", revision, add("first"))
        .unwrap()
        .revision;
    assert!(matches!(
        update(
            &mut store,
            "work",
            "first",
            revision,
            KanbanCommand::Cancel { confirmed: false }
        ),
        Err(Error::Invalid(_))
    ));
    revision = update(
        &mut store,
        "work",
        "first",
        revision,
        KanbanCommand::Cancel { confirmed: true },
    )
    .unwrap()
    .revision;
    assert!(
        store
            .kanban_snapshot(scope("alpha"), "work", None, 10)
            .unwrap()
            .cards[1]
            .blocked
    );
    assert!(matches!(
        update(
            &mut store,
            "work",
            "next",
            revision,
            KanbanCommand::Start {}
        ),
        Err(Error::Conflict(_))
    ));
    revision = update(&mut store, "work", "next", revision, remove("first"))
        .unwrap()
        .revision;
    assert!(matches!(
        update(&mut store, "work", "next", revision, add("first")),
        Err(Error::Conflict(_))
    ));
    revision = update(
        &mut store,
        "work",
        "next",
        revision,
        KanbanCommand::Start {},
    )
    .unwrap()
    .revision;
    assert!(matches!(
        update(&mut store, "work", "next", revision, add("first")),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        update(
            &mut store,
            "work",
            "next",
            revision,
            KanbanCommand::RenameCard {
                title: "New".into()
            }
        ),
        Err(Error::Conflict(_))
    ));
    revision = update(
        &mut store,
        "work",
        "next",
        revision,
        KanbanCommand::Pause {},
    )
    .unwrap()
    .revision;
    revision = update(
        &mut store,
        "work",
        "next",
        revision,
        KanbanCommand::RenameCard {
            title: "New".into(),
        },
    )
    .unwrap()
    .revision;
    assert!(matches!(
        update(
            &mut store,
            "work",
            "first",
            revision,
            KanbanCommand::Start {}
        ),
        Err(Error::Conflict(_))
    ));
    let view = store
        .kanban_snapshot(scope("alpha"), "work", None, 50)
        .unwrap();
    assert_eq!(view.cards[1].title, "New");
    assert_eq!(view.board.revision, revision);
}

#[test]
fn concurrent_opposite_edges_have_one_winner_and_loser_retries_detect_cycle() {
    let database = Database::new();
    let mut store = database.open();
    let revision = board(&mut store, "work").revision;
    let revision = create_card(&mut store, "work", "a", revision);
    let revision = create_card(&mut store, "work", "b", revision);
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let apply = |key, requires| {
            let mut store = database.open();
            barrier.wait();
            update(&mut store, "work", key, revision, add(requires))
        };
        let first = threads.spawn(move || apply("a", "b"));
        let second = threads.spawn(move || apply("b", "a"));
        [first.join().unwrap(), second.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results.iter().any(
        |result| matches!(result, Err(Error::Conflict(message)) if message.contains("revision"))
    ));
    let (loser, requires) = if results[0].is_ok() {
        ("b", "a")
    } else {
        ("a", "b")
    };
    assert!(
        matches!(update(&mut store, "work", loser, revision + 1, add(requires)),
                     Err(Error::Conflict(message)) if message.contains("cycle"))
    );
    let after = store
        .kanban_snapshot(scope("alpha"), "work", None, 50)
        .unwrap();
    assert_eq!(after.board.revision, revision + 1);
    assert_eq!(after.events.len(), (revision + 1) as usize);
    assert_eq!(after.dependencies.len(), 1);
}

#[test]
fn audit_and_authority_failures_rollback_graph_and_managed_restore_preserves_history() {
    let database = Database::new();
    let file = database.0.join("ledger.sqlite");
    let backup = database.0.join("backup.sqlite");
    let mut store = database.open();
    let revision = board(&mut store, "work").revision;
    let revision = create_card(&mut store, "work", "a", revision);
    let revision = create_card(&mut store, "work", "b", revision);
    let before = store
        .kanban_snapshot(scope("alpha"), "work", None, 50)
        .unwrap();
    let raw = Connection::open(&file).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail_audit BEFORE INSERT ON profile_kanban_events
                       WHEN NEW.command='add_dependency' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(matches!(
        update(&mut store, "work", "b", revision, add("a")),
        Err(Error::Storage(_))
    ));
    raw.execute_batch("DROP TRIGGER fail_audit;").unwrap();
    let checks = std::cell::Cell::new(0);
    let denied = store.change_kanban_board(
        scope("alpha"),
        "work",
        revision,
        KanbanChange {
            key: "b".into(),
            command: add("a"),
        },
        || {
            let count = checks.get();
            checks.set(count + 1);
            if count == 0 {
                Ok(103)
            } else {
                Err(Error::Forbidden)
            }
        },
    );
    assert!(matches!(denied, Err(Error::Forbidden)));
    assert_eq!(checks.get(), 2);
    drop(store);
    let mut reopened = database.open();
    assert_eq!(
        reopened
            .kanban_snapshot(scope("alpha"), "work", None, 50)
            .unwrap(),
        before
    );
    update(&mut reopened, "work", "b", revision, add("a")).unwrap();
    let expected = reopened
        .kanban_snapshot(scope("alpha"), "work", None, 50)
        .unwrap();
    assert_eq!(
        reddington::backup::create(&file, &backup)
            .unwrap()
            .schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let restored = SqliteStore::open(backup).unwrap();
    assert_eq!(
        restored
            .kanban_snapshot(scope("alpha"), "work", None, 50)
            .unwrap(),
        expected
    );
}

#[test]
fn capacity_and_payload_limits_keep_rejected_revisions_out_of_history() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let mut revision = board(&mut store, "full").revision;
    for index in 0..256 {
        revision = create_card(&mut store, "full", &format!("c{index}"), revision);
    }
    assert!(matches!(
        update(
            &mut store,
            "full",
            "extra",
            revision,
            KanbanCommand::CreateCard {
                title: "Extra".into(),
            }
        ),
        Err(Error::Capacity)
    ));
    assert!(matches!(
        update(
            &mut store,
            "full",
            "invalid/",
            revision,
            KanbanCommand::Start {}
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        update(
            &mut store,
            "full",
            "c0",
            revision,
            KanbanCommand::RenameCard {
                title: "é".repeat(81),
            }
        ),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        update(&mut store, "full", "c0", revision, add("c0")),
        Err(Error::Conflict(_))
    ));
    assert!(
        serde_json::from_value::<KanbanChange>(
            json!({"key":"c0","command":{"command":"start","tool":"extra"}})
        )
        .is_err()
    );
    for card in 0..64 {
        for prerequisite in 240..256 {
            revision = update(
                &mut store,
                "full",
                &format!("c{card}"),
                revision,
                add(&format!("c{prerequisite}")),
            )
            .unwrap()
            .revision;
        }
        assert!(matches!(
            update(
                &mut store,
                "full",
                &format!("c{card}"),
                revision,
                add("c239")
            ),
            Err(Error::Capacity)
        ));
    }
    assert!(matches!(
        update(&mut store, "full", "c100", revision, add("c255")),
        Err(Error::Capacity)
    ));
    let view = store
        .kanban_snapshot(scope("alpha"), "full", Some(revision - 1), 1)
        .unwrap();
    assert_eq!(view.cards.len(), 256);
    assert_eq!(view.dependencies.len(), 1024);
    assert_eq!(view.board.revision, revision);
    assert_eq!(view.events[0].revision, revision);
    assert_eq!(view.next_after, None);
}
