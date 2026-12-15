use super::{Database, remove_profile_goal_schema};
use reddington::model::Error;
use reddington::profile_goals::{GoalCommand, GoalDefinition, GoalScope, GoalState};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use serde_json::json;
use std::sync::Barrier;

fn scope<'a>(profile: &'a str, actor: &'a str) -> GoalScope<'a> {
    GoalScope::new(SkillAccess::Profile(profile), profile, actor).unwrap()
}

fn definition() -> GoalDefinition {
    GoalDefinition {
        title: "Revisar orçamento".into(),
        criteria: "Conferir os totais.\nRegistrar a decisão.".into(),
    }
}

#[test]
fn v15_migration_keeps_existing_profile_notes_and_allows_goal_creation() {
    let database = Database::new();
    database
        .open()
        .remember("alpha", "note", "previous data".into(), 5)
        .unwrap();
    let previous = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_profile_goal_schema(&previous);
    previous.execute_batch("PRAGMA user_version=15;").unwrap();
    drop(previous);

    let mut store = database.open();
    assert_eq!(
        store.recall("alpha", "note").unwrap().value,
        "previous data"
    );
    let alpha = scope("alpha", "member");
    let goal = store
        .create_goal(alpha, "budget", definition(), 10)
        .unwrap();
    assert_eq!(
        (goal.summary.revision, goal.summary.state),
        (1, GoalState::Draft)
    );
    assert_eq!(
        store
            .goal_history(alpha, "budget", None, 5)
            .unwrap()
            .events
            .len(),
        1
    );

    let current = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let version: i64 = current
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
}

#[test]
fn owns_goals_by_profile_and_paginates_without_exposing_private_events() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let alpha = scope("alpha", "first");
    let other_member = scope("alpha", "second");
    let beta = scope("beta", "beta");
    assert!(GoalScope::new(SkillAccess::Profile("beta"), "alpha", "beta").is_err());
    assert!(GoalScope::new(SkillAccess::Operator("operator"), "alpha", "operator").is_err());
    assert!(GoalScope::new(SkillAccess::Legacy, "alpha", "local").is_err());
    store.create_goal(alpha, "a", definition(), 10).unwrap();
    store.create_goal(alpha, "z", definition(), 10).unwrap();
    assert!(matches!(store.goal(beta, "a"), Err(Error::NotFound)));
    assert!(matches!(
        store.goal_history(beta, "a", None, 10),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.change_goal(beta, "a", 1, GoalCommand::Cancel {}, 12),
        Err(Error::NotFound)
    ));
    store.create_goal(beta, "a", definition(), 10).unwrap();
    store
        .change_goal(other_member, "a", 1, GoalCommand::Activate {}, 9)
        .unwrap();
    assert_eq!(
        store.goal(beta, "a").unwrap().summary.state,
        GoalState::Draft
    );
    let first = store.goals(alpha, None, 1).unwrap();
    assert_eq!(first.goals[0].key, "a");
    assert_eq!(first.next_after.as_deref(), Some("a"));
    assert_eq!(
        store
            .goals(alpha, first.next_after.as_deref(), 1)
            .unwrap()
            .goals[0]
            .key,
        "z"
    );
    assert!(store.goals(alpha, Some("z"), 10).unwrap().goals.is_empty());
    assert!(store.goals(alpha, None, 51).is_err());

    let history = store.goal_history(alpha, "a", None, 1).unwrap();
    assert_eq!(history.goal.summary.revision, 2);
    assert_eq!(history.next_after, Some(1));
    let tail = store
        .goal_history(alpha, "a", history.next_after, 1)
        .unwrap();
    assert_eq!(tail.next_after, None);
    assert_eq!(
        serde_json::to_value(&tail.events[0]).unwrap(),
        json!({"revision":2,"command":"activate","state":"active","recorded_ms":10})
    );
    assert!(store.goal_history(alpha, "a", Some(-1), 1).is_err());
}

#[test]
fn enforces_revisioned_transitions_and_strict_input() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let alpha = scope("alpha", "member");
    store.create_goal(alpha, "a", definition(), 1).unwrap();
    assert!(matches!(
        store.create_goal(alpha, "a", definition(), 2),
        Err(Error::Conflict(_))
    ));
    assert!(
        store
            .create_goal(alpha, "bad/key", definition(), 1)
            .is_err()
    );
    for title in ["\u{7f}".into(), "one\ntwo".into(), "é".repeat(81)] {
        assert!(
            store
                .create_goal(
                    alpha,
                    "bad",
                    GoalDefinition {
                        title,
                        ..definition()
                    },
                    1
                )
                .is_err()
        );
    }
    for command in [
        json!({"command":"activate","tool":"unexpected"}),
        json!({"command":"complete","confirmed":1}),
        json!({"command":"cancel","confirmed":true}),
    ] {
        assert!(serde_json::from_value::<GoalCommand>(command).is_err());
    }
    store
        .change_goal(alpha, "a", 1, GoalCommand::Activate {}, 2)
        .unwrap();
    let revise = || GoalCommand::Revise {
        title: "Revised".into(),
        criteria: "Explicit".into(),
    };
    assert!(matches!(
        store.change_goal(alpha, "a", 1, GoalCommand::Pause {}, 3),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.change_goal(alpha, "a", 2, revise(), 3),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.change_goal(alpha, "a", 2, GoalCommand::Complete { confirmed: false }, 3),
        Err(Error::Invalid(_))
    ));
    store
        .change_goal(alpha, "a", 2, GoalCommand::Pause {}, 4)
        .unwrap();
    store.change_goal(alpha, "a", 3, revise(), 5).unwrap();
    store
        .change_goal(alpha, "a", 4, GoalCommand::Activate {}, 6)
        .unwrap();
    let completed = store
        .change_goal(alpha, "a", 5, GoalCommand::Complete { confirmed: true }, 7)
        .unwrap();
    assert_eq!(
        (completed.summary.revision, completed.summary.state),
        (6, GoalState::Completed)
    );
    assert!(matches!(
        store.change_goal(alpha, "a", 6, GoalCommand::Cancel {}, 8),
        Err(Error::Conflict(_))
    ));
    store
        .create_goal(alpha, "cancelled", definition(), 9)
        .unwrap();
    store
        .change_goal(alpha, "cancelled", 1, GoalCommand::Cancel {}, 10)
        .unwrap();
    assert!(matches!(
        store.change_goal(alpha, "cancelled", 2, GoalCommand::Activate {}, 11),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn two_store_connections_share_one_revision_winner() {
    let database = Database::new();
    let alpha = scope("alpha", "member");
    database
        .open()
        .create_goal(alpha, "a", definition(), 1)
        .unwrap();
    let gate = Barrier::new(2);
    let outcomes = std::thread::scope(|threads| {
        let run = |command| {
            let mut store = database.open();
            gate.wait();
            store.change_goal(alpha, "a", 1, command, 2)
        };
        let activate = threads.spawn(move || run(GoalCommand::Activate {}));
        let cancel = threads.spawn(move || run(GoalCommand::Cancel {}));
        [activate.join().unwrap(), cancel.join().unwrap()]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(Error::Conflict(_))))
            .count(),
        1
    );
    let history = database.open().goal_history(alpha, "a", None, 10).unwrap();
    assert_eq!(history.goal.summary.revision, 2);
    assert_eq!(history.events.len(), 2);
}

#[test]
fn event_failure_rolls_back_state_and_managed_backup_preserves_committed_history() {
    let database = Database::new();
    let original = database.0.join("ledger.sqlite");
    let backup = database.0.join("backup.sqlite");
    let alpha = scope("alpha", "first");
    let mut store = database.open();
    store.create_goal(alpha, "a", definition(), 1).unwrap();
    store
        .change_goal(alpha, "a", 1, GoalCommand::Activate {}, 2)
        .unwrap();
    let fault = Connection::open(&original).unwrap();
    fault
        .execute_batch(
            "CREATE TRIGGER fail_audit BEFORE INSERT ON profile_goal_events
                         WHEN NEW.command='pause' BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(matches!(
        store.change_goal(alpha, "a", 2, GoalCommand::Pause {}, 3),
        Err(Error::Storage(_))
    ));
    fault.execute_batch("DROP TRIGGER fail_audit;").unwrap();
    drop(fault);
    drop(store);
    let access = scope("alpha", "new-login");
    let history = database.open().goal_history(access, "a", None, 10).unwrap();
    assert_eq!(
        (history.goal.summary.revision, history.goal.summary.state),
        (2, GoalState::Active)
    );
    assert_eq!(history.events.len(), 2);
    assert_eq!(
        reddington::backup::create(&original, &backup)
            .unwrap()
            .schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    let restored = SqliteStore::open(backup).unwrap();
    assert_eq!(
        restored.goal_history(access, "a", None, 10).unwrap(),
        history
    );
}

#[test]
fn auth_expiry_at_commit_discards_state_and_event() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let alpha = scope("alpha", "member");
    store.create_goal(alpha, "a", definition(), 1).unwrap();
    let probes = std::cell::Cell::new(0);
    let result = store.change_goal_with_clock(alpha, "a", 1, GoalCommand::Activate {}, || {
        let attempt = probes.get();
        probes.set(attempt + 1);
        if attempt == 0 {
            Ok(2)
        } else {
            Err(Error::Forbidden)
        }
    });
    assert!(matches!(result, Err(Error::Forbidden)));
    assert_eq!(probes.get(), 2);
    let history = store.goal_history(alpha, "a", None, 10).unwrap();
    assert_eq!(history.goal.summary.revision, 1);
    assert_eq!(history.goal.summary.state, GoalState::Draft);
    assert_eq!(history.events.len(), 1);
}
