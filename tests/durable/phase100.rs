//! The keep time of runs: a run past it keeps its row, its steps and its
//! events and loses its input, its outputs and the copies kept for it.
use super::Database;
use super::phase50::files_contain;
use reddington::history_retention::Policy;
use reddington::model::{Error, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::json;
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_000;
const BATCH: usize = 2_000;

/// A second connection, for seeding rows the test does not build through
/// the product: it does not check that what they refer to exists.
fn raw(path: &Database) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
}

fn keep(days: u64) -> Policy {
    Policy::default().with_run_days(Some(days))
}

fn open(path: &Database) -> SqliteStore {
    let mut store = path.open();
    store
        .publish(Publication {
            workflow: serde_json::from_value(
                json!({"schema_version": 1, "id": "kept", "name": "Kept",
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

fn start(store: &mut SqliteStore, secret: &str, key: Option<&str>, at: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "kept".into(),
                revision: None,
                idempotency_key: key.map(str::to_owned),
                input: json!({"secret": secret}).as_object().unwrap().clone(),
            },
            at,
        )
        .unwrap()
        .run_id
}

/// A run that started and ended around `at`.
fn ended(store: &mut SqliteStore, secret: &str, key: Option<&str>, at: i64) -> i64 {
    let run = start(store, secret, key, at);
    while tick(store, &PureExecutor, "worker", || at + 1).unwrap() {}
    assert_eq!(ExecutionQueue::run(store, run).unwrap().state, "succeeded");
    run
}

/// Copies of a run's content that other tables keep for it.
fn copies(path: &Database, run: i64, tag: &str) {
    raw(path)
        .execute_batch(&format!(
            "INSERT INTO run_agent_steps(id,workspace_id,run_id,node_id,node_kind,step_index,step_type,actor_name,
                 input_summary_json,output_summary_json,duration_ms,status,created_at)
               VALUES('as-{tag}','default',{run},'set','agent',0,'thought','a','{{\"t\":\"TRACE-{tag}\"}}','{{}}',0,'ok',1);
             INSERT INTO run_token_chunks(run_id,node_id,epoch,kind,text,created_ms)
               VALUES({run},'set',1,'delta','CHUNK-{tag}',1);
             INSERT INTO workflow_batch_slices(run_id,node_id,first,next,items)
               VALUES({run},'set',0,1,'[\"SLICE-{tag}\"]');
             INSERT INTO workflow_compare_results(run_id,node_id,candidate_id,latency_ms,status,output_summary,winner)
               VALUES({run},'set','c1',1,'ok','COMPARE-{tag}',0);
             INSERT INTO workflow_node_telemetry(run_id,node_id,kind,status,attempts,retry_count,duration_ms,
                 error_summary,output_summary,prompt_tokens,completion_tokens,estimated_cost_usd)
               VALUES({run},'extra','set','ok',1,0,7,'ERROR-{tag}','TELEMETRY-{tag}',11,13,0.5);
             INSERT INTO workflow_subworkflow_traces(run_id,node_id,workflow_id,revision,depth,permission_mode,status,
                 steps,output,created_ms)
               VALUES({run},'set','kept',1,1,'full_access','succeeded','[\"CHILD-{tag}\"]','{{\"o\":\"CHILDOUT-{tag}\"}}',1);
             INSERT INTO agent_delegation_traces(run_id,node_id,permission_mode,status,depth,summary,output,created_ms)
               VALUES({run},'set','full_access','succeeded',1,'DELEGATE-{tag}','DELEGATEOUT-{tag}',1);
             INSERT INTO human_tasks(id,workspace_id,workflow_id,run_id,node_id,status,title,instructions,fields_json,
                 require_decision,on_reject,input_json,values_json,comment,created_at)
               VALUES('ht-{tag}','default','kept',{run},'set','responded','t','i','[]',0,'continue',
                 '{{\"i\":\"FORMIN-{tag}\"}}','{{\"v\":\"FORMVALUE-{tag}\"}}','COMMENT-{tag}',1);
             INSERT INTO workspace_routine_runs(routine_id,run_id,trigger_source,status,permission_mode,dry_run,
                 summary,created_ms)
               VALUES('routine',{run},'manual','succeeded','full_access',0,'ROUTINE-{tag}',1);
             UPDATE runs SET prompt_tokens=11, completion_tokens=13, estimated_cost_usd=0.5 WHERE id={run};"
        ))
        .unwrap();
}

const MARKS: [&str; 12] = [
    "TRACE",
    "CHUNK",
    "SLICE",
    "COMPARE",
    "ERROR",
    "TELEMETRY",
    "CHILD",
    "CHILDOUT",
    "DELEGATE",
    "DELEGATEOUT",
    "FORMVALUE",
    "ROUTINE",
];

fn retention_entries(path: &Database) -> Vec<String> {
    let connection = raw(path);
    let mut statement = connection
        .prepare("SELECT metadata_json FROM audit_events WHERE entity_id='history-retention'")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// The default: with no keep time a run keeps everything, however old it is.
#[test]
fn with_no_keep_time_a_run_keeps_what_it_carried() {
    let path = Database::new();
    let mut store = open(&path);
    let run = ended(&mut store, "ANCIENT-INPUT", None, 1_000);
    let purged = store.purge_history(NOW, &Policy::default(), BATCH).unwrap();
    assert_eq!(purged.total(), 0);
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.expired_ms, None);
    assert_eq!(view.input["secret"], json!("ANCIENT-INPUT"));
    assert!(!serde_json::to_string(&view).unwrap().contains("expired"));
}

#[test]
fn a_run_past_its_keep_time_keeps_its_row_and_loses_its_content() {
    let path = Database::new();
    let mut store = open(&path);
    let old = ended(&mut store, "OLD-INPUT", Some("old-key"), NOW - 40 * DAY);
    let recent = ended(&mut store, "RECENT-INPUT", None, NOW - DAY);
    let waiting = start(&mut store, "WAITING-INPUT", None, NOW - 40 * DAY);
    copies(&path, old, "OLD");
    copies(&path, recent, "RECENT");
    let before = ExecutionQueue::run(&store, old).unwrap();
    let events_before = store.events(old, 0, 100).unwrap().len();

    let purged = store.purge_history(NOW, &keep(30), BATCH).unwrap();
    assert_eq!(purged.rows, BTreeMap::from([("runs", 1)]));

    // The run is still there, with what says how it went.
    let view = ExecutionQueue::run(&store, old).unwrap();
    assert_eq!(view.expired_ms, Some(NOW));
    assert_eq!(
        (
            view.state.as_str(),
            view.created_ms,
            view.finished_ms,
            view.revision
        ),
        (
            "succeeded",
            before.created_ms,
            before.finished_ms,
            before.revision
        )
    );
    assert_eq!(view.steps.len(), before.steps.len());
    assert!(view.steps.iter().all(|step| step.state == "succeeded"));
    // What it carried is gone.
    assert!(view.input.is_empty(), "{:?}", view.input);
    assert!(view.output.is_empty(), "{:?}", view.output);
    assert!(view.steps.iter().all(|step| step.output.is_none()));
    // Its history is whole, and says when the content went.
    let events = store.events(old, 0, 100).unwrap();
    assert_eq!(events.len(), events_before + 1);
    assert_eq!(events.last().unwrap().kind, "run.expired");
    // Counts and cost stay: budgets and analytics read them.
    let connection = raw(&path);
    let spend: (i64, i64, f64) = connection
        .query_row(
            "SELECT prompt_tokens, completion_tokens, estimated_cost_usd FROM runs WHERE id=?1",
            [old],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(spend, (11, 13, 0.5));
    let telemetry: (i64, i64, Option<String>, Option<String>) = connection
        .query_row(
            "SELECT duration_ms, prompt_tokens, error_summary, output_summary FROM workflow_node_telemetry
             WHERE run_id=?1 AND node_id='extra'",
            [old],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(telemetry, (7, 11, None, None));
    // An answered form keeps its decision and loses what was typed into it.
    let task: (String, String, Option<String>, Option<String>) = connection
        .query_row(
            "SELECT status, input_json, values_json, comment FROM human_tasks WHERE run_id=?1",
            [old],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(task, ("responded".into(), "{}".into(), None, None));
    drop(connection);

    // None of it is left in the files of the live database.
    for mark in MARKS {
        assert!(!files_contain(&path, &format!("{mark}-OLD")), "{mark}");
        assert!(files_contain(&path, &format!("{mark}-RECENT")), "{mark}");
    }
    assert!(!files_contain(&path, "OLD-INPUT"));
    assert!(!files_contain(&path, "FORMIN-OLD") && !files_contain(&path, "COMMENT-OLD"));

    // A run inside its keep time and a run that has not ended are untouched.
    let kept = ExecutionQueue::run(&store, recent).unwrap();
    assert_eq!(kept.expired_ms, None);
    assert_eq!(kept.input["secret"], json!("RECENT-INPUT"));
    assert_eq!(kept.output["set"]["note"], json!("WRITTEN-BY-THE-STEP"));
    let open_run = ExecutionQueue::run(&store, waiting).unwrap();
    assert_eq!((open_run.finished_ms, open_run.expired_ms), (None, None));
    assert_eq!(open_run.input["secret"], json!("WAITING-INPUT"));

    // One audit entry, with numbers only.
    let entries = retention_entries(&path);
    assert_eq!(entries.len(), 1, "{entries:?}");
    let entry: serde_json::Value = serde_json::from_str(&entries[0]).unwrap();
    assert_eq!(entry["removed"], json!({"runs": 1}));
    assert_eq!(entry["policy"]["run_days"], json!(30));

    // What needs the removed content says why it cannot have it.
    for refused in [
        store.replay(old, NOW + 1).map(|_| ()),
        store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "kept".into(),
                    revision: None,
                    idempotency_key: Some("old-key".into()),
                    input: json!({"secret": "OLD-INPUT"}).as_object().unwrap().clone(),
                },
                NOW + 1,
            )
            .map(|_| ()),
    ] {
        match refused {
            Err(Error::Conflict(message)) => {
                assert!(message.contains("past its keep time"), "{message}")
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(store.replay(recent, NOW + 1).is_ok());

    // A second pass finds nothing to do and writes nothing.
    assert_eq!(
        store
            .purge_history(NOW + 1, &keep(30), BATCH)
            .unwrap()
            .total(),
        0
    );
    assert_eq!(retention_entries(&path).len(), 1);
}

/// A dead-letter run waits for its entry in the queue, which copies the
/// input; a child waits for its parent to end.
#[test]
fn runs_something_still_reads_are_left_alone() {
    let path = Database::new();
    let mut store = open(&path);
    let dead = ended(&mut store, "DEAD-INPUT", None, NOW - 40 * DAY);
    let child = ended(&mut store, "CHILD-INPUT", None, NOW - 40 * DAY);
    let parent = start(&mut store, "PARENT-INPUT", None, NOW - 40 * DAY);
    let connection = raw(&path);
    connection
        .execute_batch(&format!(
            "UPDATE runs SET state='dead_letter' WHERE id={dead};
             INSERT INTO workflow_subworkflow_children(parent_run_id,node_id,epoch,child_run_id,depth,state,created_ms)
               VALUES({parent},'set',1,{child},1,'resumed',1);"
        ))
        .unwrap();
    assert_eq!(
        store.purge_history(NOW, &keep(30), BATCH).unwrap().total(),
        0
    );

    // Once the queue holds the failure and the parent ended, both go.
    connection
        .execute_batch(&format!(
            "INSERT INTO dlq_entries(id,workspace_id,workflow_id,workflow_name,run_id,source,error_message,
                 input_payload_json,node_outputs_json,status,created_at,updated_at)
               VALUES('dl','default','kept','Kept',{dead},'manual','e','{{\"secret\":\"DEAD-INPUT\"}}','{{}}','open',1,1);
             UPDATE runs SET state='cancelled', finished_ms={at} WHERE id={parent};",
            at = NOW - DAY
        ))
        .unwrap();
    // An ordinary pass looks only at runs that ended after the ones it has
    // been through; these two are found by the next look at every run.
    assert_eq!(
        store.purge_history(NOW, &keep(30), BATCH).unwrap().total(),
        0
    );
    let mut passes = 2;
    let purged = loop {
        passes += 1;
        let purged = store.purge_history(NOW, &keep(30), BATCH).unwrap();
        if purged.total() > 0 || passes > 200 {
            break purged;
        }
    };
    assert_eq!(purged.rows, BTreeMap::from([("runs", 2)]));
    assert_eq!(passes, 121, "the look at every run comes every 120 passes");
    // A process that starts afresh looks at every run at once.
    let late = ended(&mut store, "LATE-INPUT", None, NOW - 35 * DAY);
    assert_eq!(
        path.open()
            .purge_history(NOW, &keep(30), BATCH)
            .unwrap()
            .total(),
        1
    );
    assert!(
        ExecutionQueue::run(&store, late)
            .unwrap()
            .expired_ms
            .is_some()
    );
    for run in [dead, child] {
        assert_eq!(
            ExecutionQueue::run(&store, run).unwrap().expired_ms,
            Some(NOW)
        );
    }
    // The entry keeps its own copy: it can still be replayed from it.
    let copy: String = connection
        .query_row(
            "SELECT input_payload_json FROM dlq_entries WHERE id='dl'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(copy.contains("DEAD-INPUT"));
    // The parent ended a day ago: it is inside its keep time.
    assert_eq!(
        ExecutionQueue::run(&store, parent).unwrap().expired_ms,
        None
    );
}

#[test]
fn a_pass_takes_the_oldest_runs_first_and_no_more_than_its_batch() {
    let path = Database::new();
    let mut store = open(&path);
    let runs: Vec<i64> = [50, 45, 40]
        .into_iter()
        .map(|days| ended(&mut store, "I", None, NOW - days * DAY))
        .collect();
    let expired = |store: &SqliteStore| -> Vec<bool> {
        runs.iter()
            .map(|run| {
                ExecutionQueue::run(store, *run)
                    .unwrap()
                    .expired_ms
                    .is_some()
            })
            .collect()
    };
    assert_eq!(store.purge_history(NOW, &keep(30), 2).unwrap().total(), 2);
    assert_eq!(expired(&store), [true, true, false]);
    assert_eq!(store.purge_history(NOW, &keep(30), 2).unwrap().total(), 1);
    assert_eq!(expired(&store), [true, true, true]);
}

/// The audit entry and the removal are one transaction.
#[test]
fn a_pass_that_cannot_be_recorded_changes_no_run() {
    let path = Database::new();
    let mut store = open(&path);
    let run = ended(&mut store, "STAYS-INPUT", None, NOW - 40 * DAY);
    raw(&path)
        .execute_batch(
            "CREATE TRIGGER refuse_retention_audit BEFORE INSERT ON audit_events
             WHEN NEW.entity_id='history-retention'
             BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END;",
        )
        .unwrap();
    assert!(store.purge_history(NOW, &keep(30), BATCH).is_err());
    let view = ExecutionQueue::run(&store, run).unwrap();
    assert_eq!(view.expired_ms, None);
    assert_eq!(view.input["secret"], json!("STAYS-INPUT"));
    assert_eq!(view.output["set"]["note"], json!("WRITTEN-BY-THE-STEP"));
}
