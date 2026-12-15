use super::{CURRENT_SCHEMA_VERSION, Database, remove_profile_routines_schema};
use reddington::model::{Error, Result};
use reddington::profile_routines::{
    MissedOccurrencePolicy, ProfileRoutine, RoutineCommand, RoutineDefinition, RoutineDisposition,
    RoutineHistoryCursors, RoutineSchedule, RoutineSnapshot,
};
use reddington::profile_scope::ProfileScope;
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::Barrier;

const PERIOD: i64 = 60_000;
const MAX_MS: i64 = 253_402_300_799_999;
const RECOVERY_LIMIT: i64 = 86_400_000;

fn scope(profile: &str) -> ProfileScope<'_> {
    ProfileScope::new(SkillAccess::Profile(profile), profile, "fixture-member").unwrap()
}

fn recurrence() -> RoutineSchedule {
    RoutineSchedule {
        anchor_ms: 120_000,
        interval_ms: Some(PERIOD),
        grace_ms: 1_000,
        misfire: MissedOccurrencePolicy::Skip,
    }
}

fn definition(schedule: RoutineSchedule) -> RoutineDefinition {
    RoutineDefinition {
        title: "Internal review".into(),
        schedule,
    }
}

fn create(db: &mut SqliteStore, key: &str, schedule: RoutineSchedule) -> ProfileRoutine {
    db.create_routine(scope("alpha"), key, definition(schedule), || Ok(90_000))
        .unwrap()
}

fn change(
    db: &mut SqliteStore,
    key: &str,
    revision: i64,
    command: RoutineCommand,
    now: i64,
) -> Result<ProfileRoutine> {
    db.change_routine(scope("alpha"), key, revision, command, || Ok(now))
}

fn enable(db: &mut SqliteStore, key: &str) {
    change(db, key, 1, RoutineCommand::Enable, 100_000).unwrap();
}

fn plan(db: &mut SqliteStore, now: i64) -> Vec<String> {
    db.plan_due_routines("alpha", &BTreeSet::from(["alpha".to_owned()]), 32, || {
        Ok(now)
    })
    .unwrap()
}

fn snapshot(db: &SqliteStore, key: &str) -> RoutineSnapshot {
    db.routine_snapshot(scope("alpha"), key, RoutineHistoryCursors::default(), 100)
        .unwrap()
}

#[test]
fn v17_migration_preserves_kanban_and_allows_routine_writes() {
    let database = Database::new();
    let original = database
        .open()
        .create_kanban_board(scope("alpha"), "weekly", "Review queue".into(), || Ok(100))
        .unwrap();
    let path = database.0.join("ledger.sqlite");
    let previous = Connection::open(&path).unwrap();
    remove_profile_routines_schema(&previous);
    previous.execute_batch("PRAGMA user_version=17;").unwrap();
    drop(previous);
    assert_eq!(
        reddington::backup::verify(&path).unwrap().schema_version,
        17
    );

    let mut migrated = database.open();
    let board = migrated
        .kanban_snapshot(scope("alpha"), "weekly", None, 10)
        .unwrap();
    assert_eq!(board.board, original);
    assert_eq!(board.events[0].command, "create_board");
    create(&mut migrated, "review", recurrence());
    assert_eq!(snapshot(&migrated, "review").configurations.items.len(), 1);
    assert_eq!(
        reddington::backup::verify(&path).unwrap().schema_version,
        CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn profile_scope_and_planner_allowlist_fence_identical_keys() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let paused = create(&mut store, "review", recurrence());
    assert!(!paused.enabled);
    assert!(paused.next_ms.is_none());
    assert!(matches!(
        store.routine_snapshot(
            scope("beta"),
            "review",
            RoutineHistoryCursors::default(),
            10
        ),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        ProfileScope::new(SkillAccess::Profile("beta"), "alpha", "fixture-member"),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        ProfileScope::new(
            SkillAccess::Operator("fixture-operator"),
            "alpha",
            "fixture-member"
        ),
        Err(Error::Forbidden)
    ));
    store
        .create_routine(scope("beta"), "review", definition(recurrence()), || {
            Ok(90_000)
        })
        .unwrap();
    store
        .change_routine(scope("beta"), "review", 1, RoutineCommand::Enable, || {
            Ok(100_000)
        })
        .unwrap();
    assert!(matches!(
        store.plan_due_routines("beta", &BTreeSet::from(["alpha".to_owned()]), 1, || Ok(
            120_000
        )),
        Err(Error::Forbidden)
    ));
    assert!(plan(&mut store, 120_000).is_empty());
    enable(&mut store, "review");
    assert_eq!(plan(&mut store, 120_000), ["review"]);
    let new_actor =
        ProfileScope::new(SkillAccess::Profile("alpha"), "alpha", "another-member").unwrap();
    let view = store
        .routine_snapshot(new_actor, "review", RoutineHistoryCursors::default(), 10)
        .unwrap();
    assert_eq!(view.occurrences.items[0].revision, 2);
    let beta = store
        .routine_snapshot(
            scope("beta"),
            "review",
            RoutineHistoryCursors::default(),
            10,
        )
        .unwrap();
    assert_eq!(beta.routine.next_ms, Some(120_000));
    assert!(beta.occurrences.items.is_empty());
}

#[test]
fn revision_and_cursor_survive_pause_replacement_and_regressed_clock() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    create(&mut store, "review", recurrence());
    let enabled = change(&mut store, "review", 1, RoutineCommand::Enable, 130_500).unwrap();
    assert_eq!(enabled.next_ms, Some(180_000));
    assert!(matches!(
        change(&mut store, "review", 1, RoutineCommand::Pause, 135_000),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        change(
            &mut store,
            "review",
            2,
            RoutineCommand::Replace {
                definition: definition(recurrence())
            },
            135_000
        ),
        Err(Error::Conflict(_))
    ));
    assert!(plan(&mut store, 179_999).is_empty());
    assert_eq!(plan(&mut store, 180_999), ["review"]);
    assert_eq!(snapshot(&store, "review").routine.next_ms, Some(240_000));
    let paused = change(&mut store, "review", 2, RoutineCommand::Pause, 181_000).unwrap();
    assert!(paused.next_ms.is_none());
    assert!(plan(&mut store, 300_000).is_empty());
    let replacement = change(
        &mut store,
        "review",
        3,
        RoutineCommand::Replace {
            definition: definition(recurrence()),
        },
        119_999,
    )
    .unwrap();
    assert_eq!(replacement.configured_ms, 181_000);
    assert_eq!(replacement.processed_through_ms, Some(180_000));
    assert_eq!(
        change(&mut store, "review", 4, RoutineCommand::Enable, 120_000)
            .unwrap()
            .next_ms,
        Some(240_000)
    );
    assert!(plan(&mut store, 180_000).is_empty());
    assert_eq!(plan(&mut store, 240_000), ["review"]);
    change(&mut store, "review", 5, RoutineCommand::Pause, 240_001).unwrap();
    assert_eq!(
        change(&mut store, "review", 6, RoutineCommand::Enable, 418_000)
            .unwrap()
            .next_ms,
        Some(420_000)
    );
    let view = snapshot(&store, "review");
    assert_eq!(view.routine.revision, 7);
    assert_eq!(
        view.occurrences
            .items
            .iter()
            .map(|item| (item.revision, item.scheduled_ms))
            .collect::<Vec<_>>(),
        [(2, 180_000), (5, 240_000)]
    );
}

#[test]
fn missed_windows_are_compact_and_boundaries_are_inclusive() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    for (key, misfire) in [
        ("skip", MissedOccurrencePolicy::Skip),
        ("recover", MissedOccurrencePolicy::CoalesceLatest),
    ] {
        create(
            &mut store,
            key,
            RoutineSchedule {
                misfire,
                ..recurrence()
            },
        );
        enable(&mut store, key);
    }
    let last = 120_000 + 100_000 * PERIOD;
    assert_eq!(plan(&mut store, last + 1_001), ["recover", "skip"]);
    assert!(plan(&mut store, last + 1_001).is_empty());
    let skipped = snapshot(&store, "skip");
    assert_eq!(skipped.decisions.items[0].considered, 100_001);
    assert_eq!(skipped.decisions.items[0].skipped, 100_001);
    assert!(skipped.occurrences.items.is_empty());
    assert_eq!(skipped.routine.next_ms, Some(last + PERIOD));
    let recovered = snapshot(&store, "recover");
    assert_eq!(recovered.decisions.items[0].skipped, 100_000);
    assert_eq!(recovered.occurrences.items[0].scheduled_ms, last);
    assert_eq!(
        recovered.occurrences.items[0].kind,
        RoutineDisposition::CatchUp
    );
    for (key, lateness, expected) in [
        ("grace", 1_000, RoutineDisposition::Scheduled),
        ("bound", RECOVERY_LIMIT, RoutineDisposition::CatchUp),
        ("older", RECOVERY_LIMIT + 1, RoutineDisposition::Skipped),
    ] {
        create(
            &mut store,
            key,
            RoutineSchedule {
                interval_ms: None,
                misfire: MissedOccurrencePolicy::CoalesceLatest,
                ..recurrence()
            },
        );
        enable(&mut store, key);
        assert_eq!(plan(&mut store, 120_000 + lateness), [key]);
        let view = snapshot(&store, key);
        assert_eq!(view.decisions.items[0].disposition, expected);
        assert_eq!(
            view.occurrences.items.len(),
            usize::from(expected != RoutineDisposition::Skipped)
        );
        assert!(view.routine.enabled);
        assert!(view.routine.next_ms.is_none());
    }
}

#[test]
fn schedule_clock_and_batch_limits_hold_at_extremes() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let regular = recurrence();
    for invalid in [
        RoutineSchedule {
            interval_ms: Some(PERIOD - 1),
            ..regular
        },
        RoutineSchedule {
            interval_ms: Some(31_536_000_001),
            ..regular
        },
        RoutineSchedule {
            anchor_ms: -1,
            ..regular
        },
        RoutineSchedule {
            grace_ms: PERIOD + 1,
            ..regular
        },
        RoutineSchedule {
            anchor_ms: MAX_MS + 1,
            ..regular
        },
    ] {
        assert!(matches!(
            store.create_routine(scope("alpha"), "invalid", definition(invalid), || Ok(0)),
            Err(Error::Invalid(_))
        ));
    }
    let allowed = BTreeSet::from(["alpha".to_owned()]);
    assert!(matches!(
        store.plan_due_routines("alpha", &allowed, 32, || Ok(MAX_MS + 1)),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.plan_due_routines("alpha", &allowed, 33, || Ok(0)),
        Err(Error::Invalid(_))
    ));
    for index in 0..33 {
        let key = format!("r{index:02}");
        create(&mut store, &key, regular);
        enable(&mut store, &key);
    }
    assert_eq!(
        plan(&mut store, 120_000),
        (0..32).map(|i| format!("r{i:02}")).collect::<Vec<_>>()
    );
    assert_eq!(plan(&mut store, 120_000), ["r32"]);

    let mut upper = SqliteStore::open(":memory:").unwrap();
    create(
        &mut upper,
        "upper",
        RoutineSchedule {
            anchor_ms: MAX_MS,
            ..regular
        },
    );
    assert_eq!(
        change(&mut upper, "upper", 1, RoutineCommand::Enable, MAX_MS)
            .unwrap()
            .next_ms,
        Some(MAX_MS)
    );
    assert_eq!(plan(&mut upper, MAX_MS), ["upper"]);
    let view = snapshot(&upper, "upper");
    assert_eq!(view.occurrences.items[0].scheduled_ms, MAX_MS);
    assert!(view.routine.next_ms.is_none());
    create(
        &mut upper,
        "past",
        RoutineSchedule {
            interval_ms: None,
            ..regular
        },
    );
    assert!(
        change(&mut upper, "past", 1, RoutineCommand::Enable, 120_001)
            .unwrap()
            .next_ms
            .is_none()
    );
    assert!(plan(&mut upper, MAX_MS).is_empty());
}

#[test]
fn concurrent_connections_and_restart_cannot_duplicate_occurrences() {
    let database = Database::new();
    let mut store = database.open();
    create(&mut store, "review", recurrence());
    enable(&mut store, "review");
    drop(store);
    let start = Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let execute = || {
            let mut store = database.open();
            start.wait();
            plan(&mut store, 120_000)
        };
        let a = threads.spawn(execute);
        let b = threads.spawn(execute);
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(
        results
            .iter()
            .filter(|result| result.as_slice() == ["review"])
            .count(),
        1
    );
    assert_eq!(results.iter().filter(|result| result.is_empty()).count(), 1);

    let mut restarted = database.open();
    assert!(plan(&mut restarted, 120_000).is_empty());
    assert_eq!(plan(&mut restarted, 180_000), ["review"]);
    let view = snapshot(&restarted, "review");
    assert_eq!(view.decisions.items.len(), 2);
    assert_eq!(
        view.occurrences
            .items
            .iter()
            .map(|item| item.scheduled_ms)
            .collect::<Vec<_>>(),
        [120_000, 180_000]
    );
    assert_eq!(view.routine.next_ms, Some(240_000));
}

#[test]
fn audit_failure_and_revoked_authority_rollback_before_managed_backup() {
    let database = Database::new();
    let mut store = database.open();
    for key in ["a", "b"] {
        create(&mut store, key, recurrence());
        enable(&mut store, key);
    }
    let file = database.0.join("ledger.sqlite");
    let raw = Connection::open(&file).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail_routine_audit BEFORE INSERT ON profile_routine_decisions
         WHEN (SELECT routine_key FROM profile_routines WHERE id=NEW.routine)='b'
         BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    let allowed = BTreeSet::from(["alpha".to_owned()]);
    assert!(matches!(
        store.plan_due_routines("alpha", &allowed, 32, || Ok(120_000)),
        Err(Error::Storage(_))
    ));
    let calls = Cell::new(0);
    assert!(matches!(
        store.change_routine(scope("alpha"), "a", 2, RoutineCommand::Pause, || {
            let count = calls.get();
            calls.set(count + 1);
            if count == 0 {
                Ok(120_000)
            } else {
                Err(Error::Forbidden)
            }
        }),
        Err(Error::Forbidden)
    ));
    assert_eq!(calls.get(), 2);
    drop(store);
    let mut store = database.open();
    for key in ["a", "b"] {
        let view = snapshot(&store, key);
        assert_eq!(view.routine.revision, 2);
        assert_eq!(view.routine.next_ms, Some(120_000));
        assert_eq!(view.configurations.items.len(), 2);
        assert!(view.routine.processed_through_ms.is_none());
        assert!(view.occurrences.items.is_empty());
        assert!(view.decisions.items.is_empty());
    }
    raw.execute_batch("DROP TRIGGER fail_routine_audit;")
        .unwrap();
    assert_eq!(plan(&mut store, 120_000), ["a", "b"]);
    let backup = database.0.join("snapshot.sqlite");
    assert_eq!(
        reddington::backup::create(&file, &backup)
            .unwrap()
            .schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(backup).unwrap();
    assert_eq!(snapshot(&store, "a"), snapshot(&restored, "a"));
    assert_eq!(snapshot(&store, "b"), snapshot(&restored, "b"));
    assert!(plan(&mut restored, 120_000).is_empty());
    assert_eq!(plan(&mut restored, 180_000), ["a", "b"]);
}

#[test]
fn bounded_history_pages_have_independent_cursors_and_fixed_fields() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    let schedule = RoutineSchedule {
        anchor_ms: 0,
        ..recurrence()
    };
    store
        .create_routine(scope("alpha"), "a", definition(schedule), || Ok(0))
        .unwrap();
    change(&mut store, "a", 1, RoutineCommand::Enable, 0).unwrap();
    create(&mut store, "b", recurrence());
    assert_eq!(plan(&mut store, 0), ["a"]);
    assert_eq!(plan(&mut store, PERIOD), ["a"]);

    let list = store.routines(scope("alpha"), None, 1).unwrap();
    assert_eq!(list.next_after.as_deref(), Some("a"));
    assert_eq!(
        store
            .routines(scope("alpha"), list.next_after.as_deref(), 1)
            .unwrap()
            .items[0]
            .key,
        "b"
    );
    let first = store
        .routine_snapshot(scope("alpha"), "a", RoutineHistoryCursors::default(), 1)
        .unwrap();
    assert_eq!(first.configurations.next_after, Some(1));
    assert_eq!(first.decisions.next_after, Some(0));
    assert_eq!(first.occurrences.next_after, Some(0));
    let second = store
        .routine_snapshot(
            scope("alpha"),
            "a",
            RoutineHistoryCursors {
                after_revision: first.configurations.next_after,
                after_decision_ms: first.decisions.next_after,
                after_occurrence_ms: first.occurrences.next_after,
            },
            1,
        )
        .unwrap();
    assert_eq!(second.configurations.items[0].revision, 2);
    assert_eq!(second.decisions.items[0].first_ms, PERIOD);
    assert_eq!(second.occurrences.items[0].scheduled_ms, PERIOD);
    assert_eq!(second.configurations.next_after, None);
    assert_eq!(second.decisions.next_after, None);
    assert_eq!(second.occurrences.next_after, None);
    let sanitized = serde_json::to_string(&second.configurations).unwrap()
        + &serde_json::to_string(&second.decisions).unwrap()
        + &serde_json::to_string(&second.occurrences).unwrap();
    assert!(!sanitized.contains("actor_ref"));
    assert!(!sanitized.contains("fixture-member"));
    assert!(!sanitized.contains("Internal review"));
    assert!(matches!(
        store.routine_snapshot(scope("alpha"), "a", RoutineHistoryCursors::default(), 101),
        Err(Error::Invalid(_))
    ));
}
