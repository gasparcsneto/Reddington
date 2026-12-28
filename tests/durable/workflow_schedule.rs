use super::{
    CURRENT_SCHEMA_VERSION, Database, admission, publish, remove_workflow_schedule_schema,
};
use reddington::model::{Error, MAX_OPEN_RUNS};
use reddington::ports::{ExecutionEvents, ExecutionQueue};
use reddington::profile_routines::{MissedOccurrencePolicy, RoutineSchedule};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_schedule::{
    WorkflowScheduleCommand, WorkflowScheduleDefinition, WorkflowScheduleOutcome as Outcome,
};
use rusqlite::Connection;
use serde_json::json;
use std::cell::Cell;
use std::sync::Barrier;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("fixture-operator");

fn definition(publication: i64, policy: MissedOccurrencePolicy) -> WorkflowScheduleDefinition {
    WorkflowScheduleDefinition {
        workflow_id: "demo".into(),
        publication,
        schedule: RoutineSchedule {
            anchor_ms: 120_000,
            interval_ms: Some(60_000),
            grace_ms: 1_000,
            misfire: policy,
        },
    }
}

fn create(store: &mut SqliteStore, key: &str) {
    store
        .create_workflow_schedule(
            OPERATOR,
            key,
            definition(1, MissedOccurrencePolicy::Skip),
            || Ok(90_000),
        )
        .unwrap();
}

fn enable(store: &mut SqliteStore, key: &str) {
    store
        .change_workflow_schedule(OPERATOR, key, 1, WorkflowScheduleCommand::Enable, || {
            Ok(100_000)
        })
        .unwrap();
}

fn plan(store: &mut SqliteStore, now: i64) -> Vec<(String, Outcome)> {
    store
        .plan_workflow_schedules(true, 32, || Ok(now))
        .unwrap()
        .into_iter()
        .map(|item| (item.key, item.outcome))
        .collect()
}

#[test]
fn v19_migration_preserves_manual_queue_and_creates_empty_schedule_data() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    let manual = store.submit(admission(Some("existing")), 100).unwrap();
    let file = database.0.join("ledger.sqlite");
    drop(store);
    let previous = Connection::open(&file).unwrap();
    remove_workflow_schedule_schema(&previous);
    previous.execute_batch("PRAGMA user_version=19").unwrap();
    drop(previous);
    let mut migrated = database.open();
    let before = migrated.run(manual.run_id).unwrap();
    assert_eq!(before.revision, 1);
    assert_eq!(before.state, "queued");
    assert!(plan(&mut migrated, 120_000).is_empty());
    create(&mut migrated, "daily");
    enable(&mut migrated, "daily");
    assert_eq!(
        plan(&mut migrated, 120_000),
        [("daily".into(), Outcome::Scheduled)]
    );
    let record = migrated
        .workflow_schedule_history(OPERATOR, "daily", None, 10)
        .unwrap();
    assert_ne!(record.decisions[0].run_id, Some(manual.run_id));
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn credential_shaped_legacy_schedule_does_not_starve_other_due_registrations() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    let key = format!("sk-{}", "p6q7".repeat(6));
    assert!(matches!(
        store.create_workflow_schedule(
            OPERATOR,
            &key,
            definition(1, MissedOccurrencePolicy::Skip),
            || Ok(90_000)
        ),
        Err(Error::Invalid(_))
    ));
    create(&mut store, "old");
    enable(&mut store, "old");
    create(&mut store, "healthy");
    enable(&mut store, "healthy");
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.execute(
        "UPDATE workflow_schedules SET schedule_key=?1 WHERE schedule_key='old'",
        [&key],
    )
    .unwrap();
    assert_eq!(
        plan(&mut store, 120_000),
        [
            ("healthy".into(), Outcome::Scheduled),
            ("[redacted]".into(), Outcome::Skipped),
        ]
    );
    let legacy = store
        .workflow_schedule_history(OPERATOR, &key, None, 10)
        .unwrap();
    assert_eq!(legacy.decisions[0].outcome, Outcome::Skipped);
    assert_eq!(legacy.decisions[0].run_id, None);
    assert_eq!(legacy.decisions[0].skipped, 1);
    assert_eq!(legacy.schedule.next_ms, Some(180_000));
    assert!(
        store
            .workflow_schedule_history(OPERATOR, "healthy", None, 10)
            .unwrap()
            .decisions[0]
            .run_id
            .is_some()
    );
    assert!(
        !store
            .change_workflow_schedule(OPERATOR, &key, 2, WorkflowScheduleCommand::Pause, || {
                Ok(120_001)
            })
            .unwrap()
            .enabled
    );
}

#[test]
fn operator_only_pure_pin_validated_and_configuration_rechecks_authority() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    publish(&mut store, 11, None);
    for denied in [SkillAccess::Profile("fixture"), SkillAccess::Legacy] {
        assert!(matches!(
            store.create_workflow_schedule(
                denied,
                "daily",
                definition(1, MissedOccurrencePolicy::Skip),
                || Ok(90_000)
            ),
            Err(Error::Forbidden)
        ));
    }
    assert!(matches!(
        store.create_workflow_schedule(
            OPERATOR,
            "daily",
            definition(2, MissedOccurrencePolicy::Skip),
            || Ok(90_000)
        ),
        Err(Error::NotFound)
    ));
    let checks = Cell::new(0);
    let denied = store.create_workflow_schedule(
        OPERATOR,
        "daily",
        definition(1, MissedOccurrencePolicy::Skip),
        || {
            let before = checks.get();
            checks.set(before + 1);
            if before == 0 {
                Ok(90_000)
            } else {
                Err(Error::Forbidden)
            }
        },
    );
    assert!(matches!(denied, Err(Error::Forbidden)));
    assert_eq!(checks.get(), 2);
    assert!(matches!(
        store.workflow_schedule_history(OPERATOR, "daily", None, 1),
        Err(Error::NotFound)
    ));
    create(&mut store, "daily");
    assert!(matches!(
        store.plan_workflow_schedules(false, 32, || Ok(120_000)),
        Err(Error::Forbidden)
    ));

    let file = Database::new();
    let mut store = file.open();
    publish(&mut store, 11, None);
    let raw = Connection::open(file.0.join("ledger.sqlite")).unwrap();
    raw.execute(
        "UPDATE revisions SET document=json_set(document,'$.schema_version',2),ir_version=2
         WHERE workflow_id='demo' AND revision=1",
        [],
    )
    .unwrap();
    assert!(matches!(
        store.create_workflow_schedule(
            OPERATOR,
            "rejected",
            definition(1, MissedOccurrencePolicy::Skip),
            || Ok(90_000)
        ),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn schedule_uses_pinned_revision_and_normal_worker_steps() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    publish(&mut store, 11, None);
    create(&mut store, "daily");
    publish(&mut store, 22, Some(1));
    enable(&mut store, "daily");
    let existing = store
        .submit(admission(Some("schedule_daily_120000")), 119_999)
        .unwrap();
    store.cancel(existing.run_id, 119_999).unwrap();
    assert_eq!(
        plan(&mut store, 120_000),
        [("daily".into(), Outcome::Scheduled)]
    );
    let history = store
        .workflow_schedule_history(OPERATOR, "daily", None, 10)
        .unwrap();
    let run = history.decisions[0].run_id.unwrap();
    assert_ne!(run, existing.run_id);
    let before = store.run(run).unwrap();
    assert_eq!(before.revision, 1);
    assert_eq!(before.state, "queued");
    assert!(
        store
            .events(run, 0, 10)
            .unwrap()
            .iter()
            .any(|event| event.kind == "run.queued")
    );
    assert!(tick(&mut store, &PureExecutor, "worker", || 120_010).unwrap());
    assert!(tick(&mut store, &PureExecutor, "worker", || 120_011).unwrap());
    let finished = store.run(run).unwrap();
    assert_eq!(finished.state, "succeeded");
    assert_eq!(finished.output["set"]["value"], json!(11));
    assert!(matches!(
        store.change_workflow_schedule(
            OPERATOR,
            "daily",
            2,
            WorkflowScheduleCommand::Replace(definition(2, MissedOccurrencePolicy::Skip)),
            || Ok(130_000)
        ),
        Err(Error::Conflict(_))
    ));
    store
        .change_workflow_schedule(OPERATOR, "daily", 2, WorkflowScheduleCommand::Pause, || {
            Ok(130_001)
        })
        .unwrap();
    store
        .change_workflow_schedule(
            OPERATOR,
            "daily",
            3,
            WorkflowScheduleCommand::Replace(definition(2, MissedOccurrencePolicy::Skip)),
            || Ok(130_002),
        )
        .unwrap();
    store
        .change_workflow_schedule(
            OPERATOR,
            "daily",
            4,
            WorkflowScheduleCommand::Enable,
            || Ok(130_003),
        )
        .unwrap();
    plan(&mut store, 180_000);
    let page = store
        .workflow_schedule_history(OPERATOR, "daily", None, 1)
        .unwrap();
    let tail = store
        .workflow_schedule_history(OPERATOR, "daily", page.next_after, 1)
        .unwrap();
    assert_eq!(tail.decisions[0].revision, 5);
    assert_eq!(
        store
            .run(tail.decisions[0].run_id.unwrap())
            .unwrap()
            .revision,
        2
    );
}

#[test]
fn revocation_and_clock_regression_preserve_existing_queue_and_cursor() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    publish(&mut store, 11, None);
    create(&mut store, "daily");
    enable(&mut store, "daily");
    plan(&mut store, 120_000);
    let old = store
        .workflow_schedule_history(OPERATOR, "daily", None, 10)
        .unwrap()
        .decisions[0]
        .run_id
        .unwrap();
    store
        .change_workflow_schedule(OPERATOR, "daily", 2, WorkflowScheduleCommand::Pause, || {
            Ok(120_001)
        })
        .unwrap();
    assert!(plan(&mut store, 300_000).is_empty());
    let enabled = store
        .change_workflow_schedule(
            OPERATOR,
            "daily",
            3,
            WorkflowScheduleCommand::Enable,
            || Ok(100_000),
        )
        .unwrap();
    assert_eq!(enabled.next_ms, Some(180_000));
    assert!(plan(&mut store, 120_000).is_empty());
    store
        .revoke_workflow_schedule_publication(OPERATOR, "demo", 1, || Ok(120_002))
        .unwrap();
    assert_eq!(
        plan(&mut store, 180_000),
        [("daily".into(), Outcome::Revoked)]
    );
    let history = store
        .workflow_schedule_history(OPERATOR, "daily", None, 10)
        .unwrap();
    assert!(history.schedule.publication_revoked && history.schedule.next_ms.is_none());
    assert!(history.decisions[1].run_id.is_none());
    assert_eq!(store.run(old).unwrap().state, "queued");
    assert!(
        store
            .submit(admission(Some("operator-manual")), 180_010)
            .is_ok()
    );
}

#[test]
fn shared_capacity_keeps_cursor_and_rechecks_lateness_without_double_admission() {
    let mut store = SqliteStore::open(":memory:").unwrap();
    publish(&mut store, 11, None);
    create(&mut store, "daily");
    enable(&mut store, "daily");
    let mut first = None;
    for index in 0..MAX_OPEN_RUNS {
        let run = store
            .submit(admission(Some(&format!("manual-{index}"))), 100)
            .unwrap();
        first.get_or_insert(run.run_id);
    }
    assert_eq!(
        plan(&mut store, 120_000),
        [("daily".into(), Outcome::Capacity)]
    );
    let pending = store
        .workflow_schedule_history(OPERATOR, "daily", None, 10)
        .unwrap();
    assert_eq!(pending.schedule.next_ms, Some(120_000));
    assert!(pending.decisions.is_empty());
    store.cancel(first.unwrap(), 120_010).unwrap();
    assert_eq!(
        plan(&mut store, 120_011),
        [("daily".into(), Outcome::Scheduled)]
    );
    assert!(matches!(
        store.submit(admission(None), 120_030),
        Err(Error::Capacity)
    ));
    assert!(plan(&mut store, 120_030).is_empty());
    assert_eq!(
        plan(&mut store, 180_000),
        [("daily".into(), Outcome::Capacity)]
    );
    assert_eq!(
        plan(&mut store, 181_001),
        [("daily".into(), Outcome::Skipped)]
    );
}

#[test]
fn rollback_reverts_queue_steps_events_and_schedule_decisions_before_restart() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    for key in ["a", "b"] {
        create(&mut store, key);
        enable(&mut store, key);
    }
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail_schedule_event BEFORE INSERT ON events WHEN NEW.kind='run.queued'
         AND (SELECT json_extract(input,'$.trigger.schedule_key') FROM runs WHERE id=NEW.run_id)='b'
         BEGIN SELECT RAISE(ABORT,'fixture'); END;",
    )
    .unwrap();
    assert!(matches!(
        store.plan_workflow_schedules(true, 32, || Ok(120_000)),
        Err(Error::Storage(_))
    ));
    for table in [
        "runs",
        "steps",
        "events",
        "workflow_schedule_admissions",
        "workflow_schedule_decisions",
    ] {
        assert_eq!(
            raw.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    for key in ["a", "b"] {
        assert_eq!(
            store
                .workflow_schedule_history(OPERATOR, key, None, 10)
                .unwrap()
                .schedule
                .next_ms,
            Some(120_000)
        );
    }
    drop(store);
    raw.execute_batch("DROP TRIGGER fail_schedule_event")
        .unwrap();
    let mut reopened = database.open();
    assert_eq!(plan(&mut reopened, 120_000).len(), 2);
    assert!(plan(&mut reopened, 120_001).is_empty());
}

#[test]
fn concurrent_schedulers_deduplicate_after_reopen() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    create(&mut store, "daily");
    enable(&mut store, "daily");
    drop(store);
    let gate = Barrier::new(2);
    let mut counts = std::thread::scope(|threads| {
        let execute = || {
            let mut connection = database.open();
            gate.wait();
            plan(&mut connection, 120_000).len()
        };
        let first = threads.spawn(execute);
        let second = threads.spawn(execute);
        [first.join().unwrap(), second.join().unwrap()]
    });
    counts.sort();
    assert_eq!(counts, [0, 1]);
    let mut reopened = database.open();
    assert!(plan(&mut reopened, 120_000).is_empty());
    assert_eq!(
        reopened
            .workflow_schedule_history(OPERATOR, "daily", None, 10)
            .unwrap()
            .decisions
            .len(),
        1
    );
}

#[test]
fn missed_windows_and_backup_pause_preserve_admitted_work() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    create(&mut store, "skip");
    store
        .create_workflow_schedule(
            OPERATOR,
            "catch-up",
            definition(1, MissedOccurrencePolicy::CoalesceLatest),
            || Ok(90_000),
        )
        .unwrap();
    enable(&mut store, "skip");
    enable(&mut store, "catch-up");
    let latest = 120_000 + 100_000 * 60_000;
    assert_eq!(
        plan(&mut store, latest + 1_001),
        [
            ("catch-up".into(), Outcome::CatchUp),
            ("skip".into(), Outcome::Skipped)
        ]
    );
    let captured = store
        .workflow_schedule_history(OPERATOR, "catch-up", None, 10)
        .unwrap();
    assert_eq!(captured.decisions[0].considered, 100_001);
    assert_eq!(captured.decisions[0].skipped, 100_000);
    let run = captured.decisions[0].run_id.unwrap();
    let backup = database.0.join("copy.sqlite");
    assert_eq!(
        reddington::backup::create(&database.0.join("ledger.sqlite"), &backup)
            .unwrap()
            .schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let mut reopened = SqliteStore::open(backup).unwrap();
    let saved = reopened
        .workflow_schedule_history(OPERATOR, "catch-up", None, 10)
        .unwrap();
    assert!(!saved.schedule.enabled);
    assert_eq!(saved.schedule.processed_through_ms, Some(latest));
    assert_eq!(saved.decisions, captured.decisions);
    assert_eq!(reopened.run(run).unwrap().state, "queued");
    assert!(plan(&mut reopened, latest + 60_000).is_empty());
    assert!(
        store
            .workflow_schedule_history(OPERATOR, "catch-up", None, 10)
            .unwrap()
            .schedule
            .enabled
    );
}
