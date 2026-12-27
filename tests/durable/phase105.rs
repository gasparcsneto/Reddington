//! The keep count of runs: the runs that ended last, that many, keep their
//! input and outputs; an older one is treated as a run past its keep time.
use super::Database;
use super::phase50::files_contain;
use reddington::history_retention::Policy;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::json;

const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_000;
const BATCH: usize = 2_000;

fn newest(runs: u64) -> Policy {
    Policy::default().with_run_count(Some(runs))
}

fn open(path: &Database) -> SqliteStore {
    let mut store = path.open();
    store
        .publish(Publication {
            workflow: serde_json::from_value(
                json!({"schema_version": 1, "id": "counted", "name": "Counted",
                "nodes": [{"id": "start", "kind": "manual"},
                    {"id": "set", "kind": "set", "fields": {"note": "WRITTEN-BY-THE-STEP"}}],
                "edges": [{"from": "start", "to": "set"}]}),
            )
            .unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    store
}

fn start(store: &mut SqliteStore, secret: &str, at: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "counted".into(),
                revision: None,
                idempotency_key: None,
                input: json!({"secret": secret}).as_object().unwrap().clone(),
            },
            at,
        )
        .unwrap()
        .run_id
}

/// A run that started at `at` and ended a millisecond later.
fn ended(store: &mut SqliteStore, secret: &str, at: i64) -> i64 {
    let run = start(store, secret, at);
    while tick(store, &PureExecutor, "worker", || at + 1).unwrap() {}
    assert_eq!(ExecutionQueue::run(store, run).unwrap().state, "succeeded");
    run
}

fn expired(store: &SqliteStore, runs: &[i64]) -> Vec<bool> {
    runs.iter()
        .map(|run| {
            ExecutionQueue::run(store, *run)
                .unwrap()
                .expired_ms
                .is_some()
        })
        .collect()
}

fn policy_of_the_pass(path: &Database) -> serde_json::Value {
    let connection = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let entry: String = connection
        .query_row(
            "SELECT metadata_json FROM audit_events WHERE entity_id='history-retention'
             ORDER BY rowid DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&entry).unwrap()
}

/// The newest runs keep everything; the ones before them keep their row and
/// lose what they carried, exactly as a run past a keep time in days does.
#[test]
fn the_runs_that_ended_last_keep_their_content_and_older_ones_lose_it() {
    let path = Database::new();
    let mut store = open(&path);
    // Five runs, an hour apart, all of them recent: no keep time in days would touch them.
    let runs: Vec<i64> = (0..5)
        .map(|n| {
            ended(
                &mut store,
                &format!("CARRIED-{n}"),
                NOW - (5 - n) * 3_600_000,
            )
        })
        .collect();

    // No more runs than the count: nothing to do, and no audit entry.
    assert_eq!(
        store.purge_history(NOW, &newest(5), BATCH).unwrap().total(),
        0
    );
    assert_eq!(
        store.purge_history(NOW, &newest(9), BATCH).unwrap().total(),
        0
    );
    assert_eq!(expired(&store, &runs), [false; 5]);

    let purged = store.purge_history(NOW, &newest(3), BATCH).unwrap();
    assert_eq!(purged.total(), 2);
    assert_eq!(expired(&store, &runs), [true, true, false, false, false]);
    let old = ExecutionQueue::run(&store, runs[0]).unwrap();
    assert_eq!(
        (old.state.as_str(), old.expired_ms),
        ("succeeded", Some(NOW))
    );
    assert!(old.input.is_empty() && old.output.is_empty(), "{old:?}");
    assert_eq!(old.steps.len(), 2);
    assert!(!files_contain(&path, "CARRIED-0") && !files_contain(&path, "CARRIED-1"));
    let kept = ExecutionQueue::run(&store, runs[2]).unwrap();
    assert_eq!(kept.input["secret"], json!("CARRIED-2"));
    assert_eq!(kept.output["set"]["note"], json!("WRITTEN-BY-THE-STEP"));
    let entry = policy_of_the_pass(&path);
    assert_eq!(entry["removed"], json!({"runs": 2}));
    assert_eq!(entry["policy"]["run_count"], json!(3));
    assert_eq!(entry["policy"]["run_days"], json!(null));
    // What needs the removed content is refused, as for a run past its days.
    assert!(store.replay(runs[0], NOW + 1).is_err());
    assert!(store.replay(runs[4], NOW + 1).is_ok());

    // Nothing more to do until another run ends. The replay above is a
    // sixth run that has not ended: it does not count.
    assert_eq!(
        store
            .purge_history(NOW + 2, &newest(3), BATCH)
            .unwrap()
            .total(),
        0
    );
    // Two more runs end (the replay and a new one): the two oldest kept ones go.
    let later = ended(&mut store, "CARRIED-LATER", NOW + 10);
    assert_eq!(
        store
            .purge_history(NOW + 20, &newest(3), BATCH)
            .unwrap()
            .total(),
        2
    );
    assert_eq!(expired(&store, &runs), [true, true, true, true, false]);
    assert_eq!(expired(&store, &[later]), [false]);
}

/// Already expired runs are still runs that ended: the count is of runs,
/// not of runs that have something left to lose.
#[test]
fn the_count_is_of_ended_runs_whether_or_not_they_still_have_content() {
    let path = Database::new();
    let mut store = open(&path);
    let runs: Vec<i64> = (0..4)
        .map(|n| ended(&mut store, "C", NOW - (4 - n) * 3_600_000))
        .collect();
    assert_eq!(
        store.purge_history(NOW, &newest(2), BATCH).unwrap().total(),
        2
    );
    // A second pass with the same count finds the same two kept, not "two of the remaining".
    assert_eq!(
        store
            .purge_history(NOW + 1, &newest(2), BATCH)
            .unwrap()
            .total(),
        0
    );
    assert_eq!(expired(&store, &runs), [true, true, false, false]);
    // A run that has not ended is not one of the kept runs and is never taken.
    let waiting = start(&mut store, "WAITING", NOW - 9 * DAY);
    assert_eq!(
        store
            .purge_history(NOW + 2, &newest(2), BATCH)
            .unwrap()
            .total(),
        0
    );
    assert_eq!(expired(&store, &[waiting, runs[2], runs[3]]), [false; 3]);
    // A count of one keeps the last run that ended.
    assert_eq!(
        store
            .purge_history(NOW + 3, &newest(1), BATCH)
            .unwrap()
            .total(),
        1
    );
    assert_eq!(expired(&store, &runs), [true, true, true, false]);
}

/// Runs that ended in the same millisecond as the oldest kept one stay with
/// it: a pass may keep more than the count, never fewer.
#[test]
fn runs_that_ended_together_are_kept_together() {
    let path = Database::new();
    let mut store = open(&path);
    let first = ended(&mut store, "C", NOW - 5_000);
    let twins = [
        ended(&mut store, "C", NOW - 4_000),
        ended(&mut store, "C", NOW - 4_000),
    ];
    let last = ended(&mut store, "C", NOW - 3_000);
    assert_eq!(
        store.purge_history(NOW, &newest(2), BATCH).unwrap().total(),
        1
    );
    assert_eq!(
        expired(&store, &[first, twins[0], twins[1], last]),
        [true, false, false, false]
    );
}

/// With a keep time in days as well, a run goes when it is past either.
#[test]
fn with_days_and_a_count_a_run_goes_at_whichever_comes_first() {
    let both = |days: u64, runs: u64| {
        Policy::default()
            .with_run_days(Some(days))
            .with_run_count(Some(runs))
    };
    let path = Database::new();
    let mut store = open(&path);
    let runs = [
        ended(&mut store, "C", NOW - 50 * DAY),
        ended(&mut store, "C", NOW - 20 * DAY),
        ended(&mut store, "C", NOW - 2 * DAY),
        ended(&mut store, "C", NOW - DAY),
    ];
    // The count allows all four; the days take the first.
    assert_eq!(
        store
            .purge_history(NOW, &both(30, 10), BATCH)
            .unwrap()
            .total(),
        1
    );
    assert_eq!(expired(&store, &runs), [true, false, false, false]);
    // The days allow the other three; the count takes the second.
    assert_eq!(
        store
            .purge_history(NOW + 1, &both(30, 2), BATCH)
            .unwrap()
            .total(),
        1
    );
    assert_eq!(expired(&store, &runs), [true, true, false, false]);
    let entry = policy_of_the_pass(&path);
    assert_eq!(
        (&entry["policy"]["run_days"], &entry["policy"]["run_count"]),
        (&json!(30), &json!(2))
    );
}

/// A pass takes the oldest first and no more than its batch, and the passes
/// after it finish the work.
#[test]
fn a_pass_over_the_count_takes_no_more_than_its_batch() {
    let path = Database::new();
    let mut store = open(&path);
    let runs: Vec<i64> = (0..6)
        .map(|n| ended(&mut store, "C", NOW - (6 - n) * 60_000))
        .collect();
    assert_eq!(store.purge_history(NOW, &newest(1), 2).unwrap().total(), 2);
    assert_eq!(
        expired(&store, &runs),
        [true, true, false, false, false, false]
    );
    assert_eq!(store.purge_history(NOW, &newest(1), 2).unwrap().total(), 2);
    assert_eq!(store.purge_history(NOW, &newest(1), 2).unwrap().total(), 1);
    assert_eq!(store.purge_history(NOW, &newest(1), 2).unwrap().total(), 0);
    assert_eq!(
        expired(&store, &runs),
        [true, true, true, true, true, false]
    );
}
