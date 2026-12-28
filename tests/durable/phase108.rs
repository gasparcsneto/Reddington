//! A keep time for run content that a workflow sets for its own runs:
//! minutes from the end of the run, apart for runs that succeeded and runs
//! that did not, judged by the revision the run ran with.
use super::Database;
use super::phase50::files_contain;
use reddington::history_retention::Policy;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::{Value, json};

const MINUTE: i64 = 60_000;
const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_000;
const BATCH: usize = 2_000;

pub(super) fn off() -> Policy {
    Policy::default()
}

pub(super) fn raw(path: &Database) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
}

/// Publishes a revision of `id`; `keep` is its `run_keep`, if it has one.
pub(super) fn publish(store: &mut SqliteStore, id: &str, keep: Option<Value>) -> i64 {
    let mut workflow = json!({"schema_version": 1, "id": id, "name": id,
        "nodes": [{"id": "start", "kind": "manual"},
            {"id": "set", "kind": "set", "fields": {"note": "WRITTEN-BY-THE-STEP"}}],
        "edges": [{"from": "start", "to": "set"}]});
    if let Some(keep) = keep {
        workflow["run_keep"] = keep;
    }
    let expected_revision = WorkflowStore::revision(store, id, None)
        .ok()
        .map(|current| current.revision);
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision,
            version_note: None,
        })
        .unwrap()
        .revision
}

fn start(store: &mut SqliteStore, workflow: &str, secret: &str, at: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: workflow.into(),
                revision: None,
                idempotency_key: None,
                input: json!({"secret": secret}).as_object().unwrap().clone(),
            },
            at,
        )
        .unwrap()
        .run_id
}

/// A run that started at `at` and succeeded a millisecond later.
pub(super) fn succeeded(store: &mut SqliteStore, workflow: &str, secret: &str, at: i64) -> i64 {
    let run = start(store, workflow, secret, at);
    while tick(store, &PureExecutor, "worker", || at + 1).unwrap() {}
    assert_eq!(ExecutionQueue::run(store, run).unwrap().state, "succeeded");
    run
}

/// A run that was asked for at `at` and cancelled a millisecond later.
pub(super) fn cancelled(store: &mut SqliteStore, workflow: &str, secret: &str, at: i64) -> i64 {
    let run = start(store, workflow, secret, at);
    assert_eq!(store.cancel(run, at + 1).unwrap().state, "cancelled");
    run
}

pub(super) fn expired(store: &SqliteStore, runs: &[i64]) -> Vec<bool> {
    runs.iter()
        .map(|run| {
            ExecutionQueue::run(store, *run)
                .unwrap()
                .expired_ms
                .is_some()
        })
        .collect()
}

pub(super) fn pass(store: &mut SqliteStore, now: i64) -> usize {
    store.purge_history(now, &off(), BATCH).unwrap().total()
}

pub(super) fn entries_of_the_passes(path: &Database) -> Vec<Value> {
    let connection = raw(path);
    let mut statement = connection
        .prepare(
            "SELECT metadata_json FROM audit_events WHERE entity_id='history-retention' ORDER BY rowid",
        )
        .unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|entry| serde_json::from_str(&entry.unwrap()).unwrap())
        .collect()
}

/// With no keep time on the instance, a workflow's own setting still
/// holds: its successful runs lose their content after its minutes, its
/// other runs and every other workflow's runs are left as they are.
#[test]
fn a_workflow_asks_for_less_for_its_own_successful_runs() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "brief", Some(json!({"success_minutes": 5})));
    publish(&mut store, "plain", None);
    let old = succeeded(&mut store, "brief", "OLD-SUCCESS", NOW - 6 * MINUTE);
    let fresh = succeeded(&mut store, "brief", "FRESH-SUCCESS", NOW - 4 * MINUTE);
    let failed = cancelled(&mut store, "brief", "OLD-FAILURE", NOW - 40 * DAY);
    let other = succeeded(&mut store, "plain", "OTHER-WORKFLOW", NOW - 40 * DAY);
    let runs = [old, fresh, failed, other];
    for carried in [
        "OLD-SUCCESS",
        "FRESH-SUCCESS",
        "OLD-FAILURE",
        "OTHER-WORKFLOW",
    ] {
        assert!(files_contain(&path, carried), "{carried} was never stored");
    }

    assert_eq!(pass(&mut store, NOW), 1);
    assert_eq!(expired(&store, &runs), [true, false, false, false]);
    // The run is still there, with its state and its steps, and without what it carried.
    let view = ExecutionQueue::run(&store, old).unwrap();
    assert_eq!(view.state, "succeeded");
    assert_eq!(view.steps.len(), 2);
    assert!(view.input.is_empty());
    assert!(view.steps.iter().all(|step| step.output.is_none()));
    assert!(!files_contain(&path, "OLD-SUCCESS"));
    for kept in ["FRESH-SUCCESS", "OLD-FAILURE", "OTHER-WORKFLOW"] {
        assert!(files_contain(&path, kept), "{kept} was removed");
    }
    // It cannot be replayed, and says why.
    let refused = store.replay(old, NOW).unwrap_err().to_string();
    assert!(refused.contains("past its keep time"), "{refused}");

    // The pass is in the audit log, and says the runs went by a workflow's setting.
    let entries = entries_of_the_passes(&path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["removed"], json!({"runs": 1}));
    assert_eq!(entries[0]["runs_by_workflow_setting"], json!(1));

    // Nothing is taken twice, and the second run goes when its five minutes are over.
    assert_eq!(pass(&mut store, NOW), 0);
    assert_eq!(pass(&mut store, NOW + MINUTE - 2), 0);
    assert_eq!(pass(&mut store, NOW + MINUTE + 1), 1);
    assert_eq!(expired(&store, &runs), [true, true, false, false]);
    assert_eq!(entries_of_the_passes(&path).len(), 2);
}

/// Success and failure are set apart, and either can be left to the instance.
#[test]
fn runs_that_did_not_succeed_have_their_own_minutes() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        "split",
        Some(json!({"success_minutes": 60, "failure_minutes": 2})),
    );
    publish(&mut store, "errors", Some(json!({"failure_minutes": 3})));
    let ok = succeeded(&mut store, "split", "SPLIT-OK", NOW - 30 * MINUTE);
    let bad = cancelled(&mut store, "split", "SPLIT-BAD", NOW - 30 * MINUTE);
    let kept = succeeded(&mut store, "errors", "ERRORS-OK", NOW - 40 * DAY);
    let gone = cancelled(&mut store, "errors", "ERRORS-BAD", NOW - 4 * MINUTE);
    let runs = [ok, bad, kept, gone];
    assert_eq!(pass(&mut store, NOW), 2);
    assert_eq!(expired(&store, &runs), [false, true, false, true]);
    // The successful run of the first workflow goes at its hour.
    assert_eq!(pass(&mut store, NOW + 29 * MINUTE), 0);
    assert_eq!(pass(&mut store, NOW + 31 * MINUTE), 1);
    assert_eq!(expired(&store, &runs), [true, true, false, true]);
}

/// A run is judged by the revision it ran with: saving a setting does not
/// reach back, and taking it away does not spare the runs that had it.
#[test]
fn a_run_is_judged_by_the_revision_it_ran_with() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "flow", None);
    let before = succeeded(&mut store, "flow", "BEFORE-THE-SETTING", NOW - 3 * DAY);
    assert_eq!(pass(&mut store, NOW - 2 * DAY), 0);

    publish(&mut store, "flow", Some(json!({"success_minutes": 10})));
    let with_ten = succeeded(&mut store, "flow", "WITH-TEN", NOW - DAY);
    publish(&mut store, "flow", Some(json!({"success_minutes": 1})));
    let with_one = succeeded(&mut store, "flow", "WITH-ONE", NOW - 5 * MINUTE);
    publish(&mut store, "flow", None);
    let after = succeeded(&mut store, "flow", "AFTER-THE-SETTING", NOW - 5 * MINUTE);
    let runs = [before, with_ten, with_one, after];

    // A process that already made passes sees the new revisions at its next one.
    assert_eq!(pass(&mut store, NOW), 2);
    assert_eq!(expired(&store, &runs), [false, true, true, false]);
    assert!(files_contain(&path, "BEFORE-THE-SETTING"));
    assert!(files_contain(&path, "AFTER-THE-SETTING"));

    // A run of a longer revision does not hide a later run of a shorter one,
    // and is itself found when its time comes.
    publish(&mut store, "flow", Some(json!({"success_minutes": 30})));
    let slow = succeeded(&mut store, "flow", "SLOW", NOW);
    publish(&mut store, "flow", Some(json!({"success_minutes": 2})));
    let quick = succeeded(&mut store, "flow", "QUICK", NOW + MINUTE);
    assert_eq!(pass(&mut store, NOW + 2 * MINUTE), 0);
    assert_eq!(pass(&mut store, NOW + 4 * MINUTE), 1);
    assert_eq!(expired(&store, &[slow, quick]), [false, true]);
    assert_eq!(pass(&mut store, NOW + 29 * MINUTE), 0);
    assert_eq!(pass(&mut store, NOW + 31 * MINUTE), 1);
    assert_eq!(expired(&store, &[slow, quick]), [true, true]);
    // The runs of the revisions without a setting never go by it.
    assert_eq!(pass(&mut store, NOW + 400 * DAY), 0);
    assert_eq!(expired(&store, &[before, after]), [false, false]);
}

/// The instance's keep time and the workflow's hold together: a run goes
/// at whichever comes first, once, and the pass counts it once.
#[test]
fn with_the_keep_time_of_the_instance_a_run_goes_at_whichever_comes_first() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "brief", Some(json!({"success_minutes": 5})));
    publish(
        &mut store,
        "long",
        Some(json!({"success_minutes": 5_256_000})),
    );
    let both = succeeded(&mut store, "brief", "PAST-BOTH", NOW - 40 * DAY);
    let by_workflow = succeeded(&mut store, "brief", "PAST-ITS-OWN", NOW - DAY);
    let by_instance = succeeded(&mut store, "long", "PAST-THE-INSTANCE", NOW - 40 * DAY);
    let neither = succeeded(&mut store, "long", "PAST-NEITHER", NOW - DAY);
    let runs = [both, by_workflow, by_instance, neither];
    let thirty_days = Policy::default().with_run_days(Some(30));
    let purged = store.purge_history(NOW, &thirty_days, BATCH).unwrap();
    assert_eq!(purged.rows.get("runs"), Some(&3));
    assert_eq!(expired(&store, &runs), [true, true, true, false]);
    let entries = entries_of_the_passes(&path);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["removed"], json!({"runs": 3}));
    // The run past both went with the instance's pass; one went by its workflow's setting.
    assert_eq!(entries[0]["runs_by_workflow_setting"], json!(1));
    assert_eq!(entries[0]["policy"]["run_days"], json!(30));
    assert_eq!(
        store
            .purge_history(NOW, &thirty_days, BATCH)
            .unwrap()
            .total(),
        0
    );
}

/// What the instance's keep time leaves alone, a workflow's setting leaves
/// alone too: a run that has not ended, a child whose parent has not ended,
/// and a dead-letter run that is not in the queue yet.
#[test]
fn runs_something_still_reads_are_left_alone() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        "brief",
        Some(json!({"success_minutes": 1, "failure_minutes": 1})),
    );
    let dead = succeeded(&mut store, "brief", "DEAD-INPUT", NOW - 40 * DAY);
    let child = succeeded(&mut store, "brief", "CHILD-INPUT", NOW - 40 * DAY);
    // Started after the two above ended, so nothing has worked on them.
    let open = start(&mut store, "brief", "STILL-OPEN", NOW - 40 * DAY);
    let parent = start(&mut store, "brief", "PARENT-INPUT", NOW - 40 * DAY);
    let connection = raw(&path);
    connection
        .execute_batch(&format!(
            "UPDATE runs SET state='dead_letter' WHERE id={dead};
             INSERT INTO workflow_subworkflow_children(parent_run_id,node_id,epoch,child_run_id,depth,state,created_ms)
               VALUES({parent},'set',1,{child},1,'resumed',1);"
        ))
        .unwrap();
    let taken = pass(&mut store, NOW);
    assert_eq!(expired(&store, &[open, dead, child, parent]), [false; 4]);
    assert_eq!(taken, 0);

    connection
        .execute_batch(&format!(
            "INSERT INTO dlq_entries(id,workspace_id,workflow_id,workflow_name,run_id,source,error_message,
                 input_payload_json,node_outputs_json,status,created_at,updated_at)
               VALUES('dl','default','brief','brief',{dead},'manual','e','{{\"secret\":\"DEAD-INPUT\"}}','{{}}','open',1,1);
             UPDATE runs SET state='cancelled', finished_ms={at} WHERE id={parent};",
            at = NOW - DAY
        ))
        .unwrap();
    // These were passed over; the next look at every run of the workflow finds them.
    let mut found = 0;
    for n in 1..=120 {
        found += pass(&mut store, NOW + n);
    }
    assert_eq!(found, 3);
    assert_eq!(
        expired(&store, &[open, dead, child, parent]),
        [false, true, true, true]
    );
    // The queue keeps its own copy of the input, to replay from.
    assert!(files_contain(&path, "DEAD-INPUT"));
    assert!(!files_contain(&path, "CHILD-INPUT"));
}

/// A pass takes the oldest runs first and no more than its batch; the rest
/// go in the passes after it.
#[test]
fn a_pass_takes_no_more_than_its_batch() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "brief", Some(json!({"success_minutes": 1})));
    let runs: Vec<i64> = (0..7)
        .map(|n| succeeded(&mut store, "brief", &format!("RUN-{n}"), NOW - DAY + n * 10))
        .collect();
    let small = |store: &mut SqliteStore| store.purge_history(NOW, &off(), 3).unwrap().total();
    assert_eq!(small(&mut store), 3);
    assert_eq!(
        expired(&store, &runs),
        [true, true, true, false, false, false, false]
    );
    assert_eq!(small(&mut store), 3);
    assert_eq!(small(&mut store), 1);
    assert_eq!(small(&mut store), 0);
    assert_eq!(expired(&store, &runs), [true; 7]);
}

/// A setting is checked when the workflow is saved, and words that only
/// look like one, inside a node, are not a setting.
#[test]
fn only_a_valid_setting_of_the_workflow_itself_counts() {
    let path = Database::new();
    let mut store = path.open();
    for bad in [
        json!({"success_minutes": 0}),
        json!({"failure_minutes": 5_256_001}),
        json!({"success_minutes": 5, "days": 1}),
        json!({"success_minutes": "5"}),
    ] {
        let workflow = json!({"schema_version": 1, "id": "bad", "name": "bad", "run_keep": bad,
            "nodes": [{"id": "start", "kind": "manual"}], "edges": []});
        let refused = serde_json::from_value::<reddington::model::Workflow>(workflow)
            .map_err(|error| error.to_string())
            .and_then(|workflow| {
                store
                    .publish(Publication {
                        workflow,
                        expected_revision: None,
                        version_note: None,
                    })
                    .map_err(|error| error.to_string())
            });
        assert!(refused.is_err(), "{bad} was saved");
    }
    // An empty setting is saved and means nothing.
    publish(&mut store, "empty", Some(json!({})));
    // A node that carries the words as data.
    let workflow = json!({"schema_version": 1, "id": "words", "name": "words",
        "nodes": [{"id": "start", "kind": "manual"},
            {"id": "set", "kind": "set", "fields": {"run_keep": {"success_minutes": 1}}}],
        "edges": [{"from": "start", "to": "set"}]});
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let empty = succeeded(&mut store, "empty", "EMPTY-SETTING", NOW - 40 * DAY);
    let words = succeeded(&mut store, "words", "ONLY-WORDS", NOW - 40 * DAY);
    assert_eq!(pass(&mut store, NOW), 0);
    assert_eq!(expired(&store, &[empty, words]), [false, false]);
    // And with no setting anywhere a pass writes nothing: no audit entry.
    assert!(entries_of_the_passes(&path).is_empty());
}

/// A pass that finds nothing due writes nothing and takes no lock: it goes
/// through while another connection is in the middle of a write.
#[test]
fn a_pass_with_nothing_due_does_not_wait_for_the_write_lock() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "brief", Some(json!({"success_minutes": 5})));
    let run = succeeded(&mut store, "brief", "CARRIED", NOW - MINUTE);
    let writer = raw(&path);
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = std::time::Instant::now();
    assert_eq!(pass(&mut store, NOW), 0);
    assert_eq!(pass(&mut store, NOW + MINUTE), 0);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "the pass waited for the lock"
    );
    // With a run due, the pass needs the lock, and gives up without changing anything.
    assert!(
        store
            .purge_history(NOW + 5 * MINUTE, &off(), BATCH)
            .is_err()
    );
    assert_eq!(expired(&store, &[run]), [false]);
    writer.execute_batch("ROLLBACK").unwrap();
    // The look that could not be acted on is not remembered: the run is found again.
    assert_eq!(pass(&mut store, NOW + 5 * MINUTE), 1);
    assert_eq!(expired(&store, &[run]), [true]);
}

/// A pass that cannot be recorded changes no run, and the next one does
/// the work.
#[test]
fn a_pass_that_cannot_be_recorded_changes_no_run() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, "brief", Some(json!({"success_minutes": 1})));
    let run = succeeded(&mut store, "brief", "CARRIED", NOW - DAY);
    let connection = raw(&path);
    connection
        .execute_batch(
            "CREATE TRIGGER no_audit BEFORE INSERT ON audit_events
             BEGIN SELECT RAISE(ABORT, 'no audit'); END;",
        )
        .unwrap();
    assert!(store.purge_history(NOW, &off(), BATCH).is_err());
    assert_eq!(expired(&store, &[run]), [false]);
    assert!(files_contain(&path, "CARRIED"));
    connection.execute_batch("DROP TRIGGER no_audit;").unwrap();
    assert_eq!(pass(&mut store, NOW), 1);
    assert_eq!(expired(&store, &[run]), [true]);
}

/// The workflow document carries the setting through a save and a load,
/// and a document without one reads as before.
#[test]
fn the_setting_travels_with_the_workflow_document() {
    let path = Database::new();
    let mut store = path.open();
    publish(
        &mut store,
        "flow",
        Some(json!({"success_minutes": 5, "failure_minutes": 1440})),
    );
    let stored = serde_json::to_value(
        WorkflowStore::revision(&store, "flow", None)
            .unwrap()
            .workflow,
    )
    .unwrap();
    assert_eq!(
        stored["run_keep"],
        json!({"success_minutes": 5, "failure_minutes": 1440})
    );
    publish(&mut store, "bare", None);
    let bare = serde_json::to_value(
        WorkflowStore::revision(&store, "bare", None)
            .unwrap()
            .workflow,
    )
    .unwrap();
    assert!(bare.get("run_keep").is_none());
}
