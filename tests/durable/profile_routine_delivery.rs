use super::{CURRENT_SCHEMA_VERSION, Database, remove_profile_routine_delivery_schema};
use reddington::model::Error;
use reddington::profile_routine_delivery::{RoutineDeliveryGrant, RoutineDeliveryPolicy};
use reddington::profile_routines::{
    MissedOccurrencePolicy, RoutineCommand, RoutineDefinition, RoutineDisposition,
    RoutineHistoryCursors, RoutineSchedule,
};
use reddington::profile_scope::ProfileScope;
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::{Connection, params};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::sync::Barrier;

fn scope(profile: &str) -> ProfileScope<'_> {
    ProfileScope::new(SkillAccess::Profile(profile), profile, "fixture-member").unwrap()
}

fn permitted() -> BTreeSet<String> {
    BTreeSet::from(["alpha".into()])
}

fn routine(store: &mut SqliteStore, profile: &str, key: &str, anchor: i64, catch_up: bool) {
    store
        .create_routine(
            scope(profile),
            key,
            RoutineDefinition {
                title: "Private title".into(),
                schedule: RoutineSchedule {
                    anchor_ms: anchor,
                    interval_ms: Some(60_000),
                    grace_ms: 1_000,
                    misfire: if catch_up {
                        MissedOccurrencePolicy::CoalesceLatest
                    } else {
                        MissedOccurrencePolicy::Skip
                    },
                },
            },
            || Ok(90_000),
        )
        .unwrap();
    store
        .change_routine(scope(profile), key, 1, RoutineCommand::Enable, || {
            Ok(100_000)
        })
        .unwrap();
}

fn grant(
    store: &mut SqliteStore,
    key: &str,
    expected: i64,
    policy: RoutineDeliveryPolicy,
    now: i64,
) -> RoutineDeliveryGrant {
    store
        .authorize_routine_delivery(scope("alpha"), key, expected, policy, || Ok(now))
        .unwrap()
}

fn on_time(store: &mut SqliteStore, key: &str) {
    grant(store, key, 0, RoutineDeliveryPolicy::OnTime, 110_000);
}

fn plan(store: &mut SqliteStore, now: i64) -> Vec<String> {
    store
        .plan_due_routines("alpha", &permitted(), 32, || Ok(now))
        .unwrap()
}

fn deliver(store: &mut SqliteStore, now: i64) -> usize {
    store
        .deliver_pending_routine_occurrences("alpha", &permitted(), 32, || Ok(now))
        .unwrap()
}

fn state(db: &Connection, key: &str, scheduled_ms: i64) -> String {
    db.query_row(
        "SELECT d.state FROM profile_routine_delivery_tickets d
         JOIN profile_routines r ON r.id=d.routine
         WHERE d.profile='alpha' AND r.routine_key=?1 AND d.scheduled_ms=?2",
        params![key, scheduled_ms],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn migration_from_v18_preserves_occurrences_without_backfill() {
    let database = Database::new();
    let file = database.0.join("ledger.sqlite");
    let mut store = database.open();
    routine(&mut store, "alpha", "review", 120_000, false);
    assert_eq!(plan(&mut store, 120_000), ["review"]);
    let before = store
        .routine_snapshot(
            scope("alpha"),
            "review",
            RoutineHistoryCursors::default(),
            10,
        )
        .unwrap();
    drop(store);
    let previous = Connection::open(&file).unwrap();
    remove_profile_routine_delivery_schema(&previous);
    previous.execute_batch("PRAGMA user_version=18").unwrap();
    drop(previous);
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        18
    );

    let mut migrated = database.open();
    assert_eq!(
        migrated
            .routine_snapshot(
                scope("alpha"),
                "review",
                RoutineHistoryCursors::default(),
                10
            )
            .unwrap(),
        before
    );
    assert!(
        migrated
            .routine_delivery_grant(scope("alpha"), "review")
            .unwrap()
            .is_none()
    );
    grant(
        &mut migrated,
        "review",
        0,
        RoutineDeliveryPolicy::AllOccurrences,
        120_001,
    );
    assert_eq!(deliver(&mut migrated, 120_100), 0);
    let raw = Connection::open(&file).unwrap();
    assert_eq!(
        raw.query_row(
            "SELECT COUNT(*) FROM profile_routine_delivery_tickets",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(plan(&mut migrated, 180_000), ["review"]);
    assert_eq!(deliver(&mut migrated, 180_001), 1);
    let items = migrated
        .routine_inbox(scope("alpha"), None, 10)
        .unwrap()
        .items;
    assert_eq!(items[0].scheduled_ms, 180_000);
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn scope_and_policy_audit_only_eligible_occurrences_in_their_own_profile() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    for key in ["silence", "restricted", "catchup", "past"] {
        routine(&mut store, "alpha", key, 120_000, true);
    }
    routine(&mut store, "beta", "catchup", 120_000, true);
    assert!(matches!(
        store.routine_delivery_grant(scope("beta"), "restricted"),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        ProfileScope::new(SkillAccess::Operator("operator"), "alpha", "operator"),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.deliver_pending_routine_occurrences("beta", &permitted(), 1, || Ok(120_000)),
        Err(Error::Forbidden)
    ));
    on_time(&mut store, "restricted");
    grant(
        &mut store,
        "catchup",
        0,
        RoutineDeliveryPolicy::AllOccurrences,
        110_000,
    );
    grant(
        &mut store,
        "past",
        0,
        RoutineDeliveryPolicy::AllOccurrences,
        121_001,
    );
    assert_eq!(
        plan(&mut store, 121_001),
        ["catchup", "past", "restricted", "silence"]
    );
    assert_eq!(deliver(&mut store, 121_010), 1);
    let own = store.routine_inbox(scope("alpha"), None, 10).unwrap().items;
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].routine_key, "catchup");
    assert_eq!(own[0].kind, RoutineDisposition::CatchUp);
    assert!(
        store
            .routine_inbox(scope("beta"), None, 10)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(plan(&mut store, 180_000).len(), 4);
    assert_eq!(deliver(&mut store, 180_001), 3);
}

#[test]
fn revoked_generation_and_revised_schedule_are_terminal_for_old_tickets() {
    let database = Database::new();
    let file = database.0.join("ledger.sqlite");
    let mut store = database.open();
    for key in ["regrant", "revised"] {
        routine(&mut store, "alpha", key, 120_000, false);
        on_time(&mut store, key);
    }
    plan(&mut store, 120_000);
    assert!(matches!(
        store.revoke_routine_delivery(scope("alpha"), "regrant", 2, || Ok(120_010)),
        Err(Error::Conflict(_))
    ));
    let revoked = store
        .revoke_routine_delivery(scope("alpha"), "regrant", 1, || Ok(120_010))
        .unwrap();
    assert_eq!(revoked.revocation_reason.as_deref(), Some("member"));
    assert!(matches!(
        store.authorize_routine_delivery(
            scope("alpha"),
            "regrant",
            0,
            RoutineDeliveryPolicy::OnTime,
            || Ok(120_000)
        ),
        Err(Error::Conflict(_))
    ));
    let newer = grant(
        &mut store,
        "regrant",
        1,
        RoutineDeliveryPolicy::OnTime,
        120_000,
    );
    assert_eq!((newer.generation, newer.authorized_ms), (2, 120_010));
    store
        .change_routine(scope("alpha"), "revised", 2, RoutineCommand::Pause, || {
            Ok(120_020)
        })
        .unwrap();
    store
        .change_routine(scope("alpha"), "revised", 3, RoutineCommand::Enable, || {
            Ok(120_021)
        })
        .unwrap();
    assert_eq!(deliver(&mut store, 120_030), 2);
    let observer = Connection::open(&file).unwrap();
    assert_eq!(state(&observer, "regrant", 120_000), "revoked");
    assert_eq!(state(&observer, "revised", 120_000), "schedule_changed");
    assert!(
        store
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .is_empty()
    );
    plan(&mut store, 180_000);
    assert_eq!(deliver(&mut store, 180_001), 2);
    store
        .revoke_routine_delivery(scope("alpha"), "regrant", 2, || Ok(180_002))
        .unwrap();
    assert_eq!(
        store
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .len(),
        2
    );
}

#[test]
fn two_consumers_race_and_reopen_without_a_duplicate() {
    let database = Database::new();
    let mut store = database.open();
    routine(&mut store, "alpha", "review", 120_000, false);
    on_time(&mut store, "review");
    plan(&mut store, 120_000);
    drop(store);
    let gate = Barrier::new(2);
    let mut outcomes = std::thread::scope(|threads| {
        let attempt = || {
            let mut connection = database.open();
            gate.wait();
            deliver(&mut connection, 120_100)
        };
        let first = threads.spawn(attempt);
        let second = threads.spawn(attempt);
        [first.join().unwrap(), second.join().unwrap()]
    });
    outcomes.sort();
    assert_eq!(outcomes, [0, 1]);
    let mut reopened = database.open();
    assert_eq!(deliver(&mut reopened, 120_200), 0);
    assert_eq!(
        reopened
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn a_revocation_race_respects_commit_order() {
    let database = Database::new();
    let mut store = database.open();
    routine(&mut store, "alpha", "race", 120_000, false);
    on_time(&mut store, "race");
    plan(&mut store, 120_000);
    drop(store);
    let gate = Barrier::new(2);
    std::thread::scope(|threads| {
        let revoke = threads.spawn(|| {
            let mut connection = database.open();
            gate.wait();
            connection
                .revoke_routine_delivery(scope("alpha"), "race", 1, || Ok(120_010))
                .unwrap();
        });
        let publish = threads.spawn(|| {
            let mut connection = database.open();
            gate.wait();
            deliver(&mut connection, 120_010)
        });
        revoke.join().unwrap();
        assert_eq!(publish.join().unwrap(), 1);
    });
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let terminal = state(&raw, "race", 120_000);
    assert!(matches!(terminal.as_str(), "delivered" | "revoked"));
    let mut reopened = database.open();
    assert_eq!(
        reopened
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .len(),
        usize::from(terminal == "delivered")
    );
    assert_eq!(deliver(&mut reopened, 120_020), 0);
}

#[test]
fn capture_and_delivery_roll_back_on_failure_then_recover() {
    let database = Database::new();
    let mut store = database.open();
    for key in ["first", "second"] {
        routine(&mut store, "alpha", key, 120_000, false);
        on_time(&mut store, key);
    }
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail_capture BEFORE INSERT ON profile_routine_delivery_tickets
         WHEN (SELECT routine_key FROM profile_routines WHERE id=NEW.routine)='second'
         BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(matches!(
        store.plan_due_routines("alpha", &permitted(), 32, || Ok(120_000)),
        Err(Error::Storage(_))
    ));
    for key in ["first", "second"] {
        let snapshot = store
            .routine_snapshot(scope("alpha"), key, RoutineHistoryCursors::default(), 10)
            .unwrap();
        assert!(snapshot.occurrences.items.is_empty() && snapshot.decisions.items.is_empty());
        assert_eq!(snapshot.routine.next_ms, Some(120_000));
    }
    raw.execute_batch("DROP TRIGGER fail_capture").unwrap();
    assert_eq!(plan(&mut store, 120_000).len(), 2);
    raw.execute_batch(
        "CREATE TRIGGER fail_publish BEFORE UPDATE ON profile_routine_delivery_tickets
         WHEN NEW.state='delivered' AND (SELECT routine_key FROM profile_routines WHERE id=NEW.routine)='second'
         BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    ).unwrap();
    assert!(matches!(
        store.deliver_pending_routine_occurrences("alpha", &permitted(), 32, || Ok(120_200)),
        Err(Error::Storage(_))
    ));
    assert_eq!(state(&raw, "first", 120_000), "pending");
    assert_eq!(state(&raw, "second", 120_000), "pending");
    assert!(
        store
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .is_empty()
    );
    drop(store);
    raw.execute_batch("DROP TRIGGER fail_publish").unwrap();
    let mut reopened = database.open();
    assert_eq!(deliver(&mut reopened, 120_200), 2);
    assert_eq!(deliver(&mut reopened, 120_300), 0);
}

#[test]
fn bounded_pages_and_batches_project_only_fixed_fields() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    for index in 0..33 {
        let key = format!("r{index:02}");
        routine(&mut store, "alpha", &key, 120_000 + index, false);
        on_time(&mut store, &key);
    }
    plan(&mut store, 120_100);
    plan(&mut store, 120_100);
    assert!(matches!(
        store.deliver_pending_routine_occurrences("alpha", &permitted(), 33, || Ok(120_200)),
        Err(Error::Invalid(_))
    ));
    assert_eq!(deliver(&mut store, 120_200), 32);
    assert_eq!(deliver(&mut store, 120_200), 1);
    let page = store.routine_inbox(scope("alpha"), None, 32).unwrap();
    let tail = store
        .routine_inbox(scope("alpha"), page.next_after, 32)
        .unwrap();
    assert_eq!(tail.next_after, None);
    let keys = page
        .items
        .iter()
        .chain(tail.items.iter())
        .map(|item| item.routine_key.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        keys,
        (0..33).map(|i| format!("r{i:02}")).collect::<Vec<_>>()
    );
    let visible = serde_json::to_value(&tail.items[0]).unwrap();
    let fields = visible
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        fields,
        BTreeSet::from(["id", "routine_key", "scheduled_ms", "kind", "published_ms"])
    );
}

#[test]
fn managed_backup_preserves_history_and_requires_fresh_authority() {
    let database = Database::new();
    let mut store = database.open();
    let file = database.0.join("ledger.sqlite");
    let backup = database.0.join("copy.sqlite");
    routine(&mut store, "alpha", "review", 120_000, false);
    let calls = Cell::new(0);
    let denied = store.authorize_routine_delivery(
        scope("alpha"),
        "review",
        0,
        RoutineDeliveryPolicy::OnTime,
        || {
            let checks = calls.get();
            calls.set(checks + 1);
            if checks == 0 {
                Ok(110_000)
            } else {
                Err(Error::Forbidden)
            }
        },
    );
    assert!(matches!(denied, Err(Error::Forbidden)));
    assert_eq!(calls.get(), 2);
    assert!(
        store
            .routine_delivery_grant(scope("alpha"), "review")
            .unwrap()
            .is_none()
    );
    on_time(&mut store, "review");
    plan(&mut store, 120_000);
    deliver(&mut store, 120_010);
    plan(&mut store, 180_000);
    let before = store.routine_inbox(scope("alpha"), None, 10).unwrap();
    assert_eq!(
        reddington::backup::create(&file, &backup)
            .unwrap()
            .schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let mut restored = SqliteStore::open(&backup).unwrap();
    assert_eq!(
        restored.routine_inbox(scope("alpha"), None, 10).unwrap(),
        before
    );
    let restored_grant = restored
        .routine_delivery_grant(scope("alpha"), "review")
        .unwrap()
        .unwrap();
    assert_eq!(restored_grant.revocation_reason.as_deref(), Some("backup"));
    assert_eq!(deliver(&mut restored, 180_010), 1);
    let raw = Connection::open(&backup).unwrap();
    assert_eq!(state(&raw, "review", 180_000), "revoked");
    assert_eq!(
        restored.routine_inbox(scope("alpha"), None, 10).unwrap(),
        before
    );
    assert!(
        store
            .routine_delivery_grant(scope("alpha"), "review")
            .unwrap()
            .unwrap()
            .revoked_ms
            .is_none()
    );
    assert_eq!(deliver(&mut store, 180_010), 1);
    assert_eq!(
        store
            .routine_inbox(scope("alpha"), None, 10)
            .unwrap()
            .items
            .len(),
        2
    );
}
