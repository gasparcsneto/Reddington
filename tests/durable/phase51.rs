//! Opt-in keep times for chat threads, traces and the audit log: what a
//! policy removes, what it never touches, and that a pass is all or nothing.
use super::Database;
use super::phase50::files_contain;
use reddington::history_retention::{Policy, covered_tables};
use std::collections::BTreeMap;

const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_000;
const BATCH: usize = 2_000;

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

/// One row in every covered table, all stamped `stamp`, plus one chat message.
fn seed(path: &Database, tag: &str, stamp: i64, workspace: &str, pinned: i64, dlq: &str) {
    // A dead-letter entry is unique per run: give every seed its own run number.
    static RUNS: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    raw(path)
        .execute_batch(&format!(
            "INSERT INTO chat_sessions(id,workspace_id,title,mode,pinned,created_at,updated_at)
               VALUES('cs-{tag}','{workspace}','t','direct_model',{pinned},{stamp},{stamp});
             INSERT INTO chat_messages(id,session_id,role,content,created_at)
               VALUES('cm-{tag}','cs-{tag}','user','PRIVATE-{tag}',{stamp});
             INSERT INTO run_agent_steps(id,workspace_id,run_id,node_id,node_kind,step_index,step_type,actor_name,
                 input_summary_json,output_summary_json,duration_ms,status,created_at)
               VALUES('as-{tag}','{workspace}',1,'{tag}','agent',0,'thought','a','{{}}','{{}}',0,'ok',{stamp});
             INSERT INTO trigger_events(id,registration_id,workspace_id,trigger_type,status,payload_preview,created_at)
               VALUES('te-{tag}','r','{workspace}','webhook','succeeded','PRIVATE-{tag}',{stamp});
             INSERT INTO notifications(id,workspace_id,run_id,node_id,channel,title,message,severity,delivery_mode,
                 status,payload_json,created_at)
               VALUES('no-{tag}','{workspace}',1,'n','in_app','t','PRIVATE-{tag}','info','live','delivered','{{}}',{stamp});
             INSERT INTO channel_messages(gateway_id,direction,peer,text,status,created_ms,updated_ms)
               VALUES('g','in','p','PRIVATE-{tag}','received',{stamp},{stamp});
             INSERT INTO dlq_entries(id,workspace_id,workflow_id,workflow_name,run_id,source,error_message,
                 input_payload_json,node_outputs_json,status,created_at,updated_at)
               VALUES('dl-{tag}','{workspace}','w','W',{run},'manual','e','{{}}','{{}}','{dlq}',{stamp},{stamp});
             INSERT INTO arena_runs(id,workspace_id,prompt,candidates_json,results_json,created_at)
               VALUES('ar-{tag}','{workspace}','PRIVATE-{tag}','[]','[]',{stamp});
             INSERT INTO eval_runs(id,suite_id,workspace_id,status,summary_json,results_json,created_at)
               VALUES('ev-{tag}','s','{workspace}','completed','{{}}','[]',{stamp});
             INSERT INTO workflow_test_runs(id,workspace_id,workflow_id,total,passed,failed,duration_ms,results_json,created_at)
               VALUES('wt-{tag}','{workspace}','w',0,0,0,0,'[]',{stamp});
             INSERT INTO audit_events(id,workspace_id,entity_type,entity_id,entity_name,action,summary,metadata_json,
                 created_at,actor,actor_role)
               VALUES('au-{tag}','{workspace}','workflow','w','W','update','s','{{}}',{stamp},'system','system');"
        ))
        .unwrap();
}

fn counts(path: &Database) -> BTreeMap<String, i64> {
    let connection = raw(path);
    let mut tables = covered_tables();
    tables.push("chat_messages");
    tables
        .into_iter()
        .map(|table| {
            let rows = connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            (table.to_owned(), rows)
        })
        .collect()
}

fn retention_entries(path: &Database) -> Vec<(String, String, String)> {
    let connection = raw(path);
    let mut statement = connection
        .prepare(
            "SELECT workspace_id, summary, metadata_json FROM audit_events
             WHERE entity_id='history-retention' ORDER BY workspace_id",
        )
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// The default: no keep time, nothing is read for deletion, nothing is
/// removed, however old it is, and no audit entry is written.
#[test]
fn with_no_keep_time_nothing_is_ever_removed() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "ancient", 1, "default", 0, "dismissed");
    let before = counts(&path);
    let purged = store.purge_history(NOW, &Policy::default(), BATCH).unwrap();
    assert_eq!(purged.total(), 0);
    assert_eq!(counts(&path), before);
    assert!(retention_entries(&path).is_empty());
}

/// Each keep time removes only its own kind of history, and only rows past it.
#[test]
fn each_keep_time_removes_only_its_own_old_rows() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "old", NOW - 40 * DAY, "default", 0, "dismissed");
    seed(&path, "new", NOW - DAY, "default", 0, "dismissed");
    let all = counts(&path);
    assert!(all.values().all(|rows| *rows == 2), "{all:?}");

    let chat = store
        .purge_history(NOW, &Policy::from_days(Some(30), None, None), BATCH)
        .unwrap();
    assert_eq!(
        chat.rows,
        BTreeMap::from([("chat_sessions", 1), ("chat_messages", 1)])
    );
    let after_chat = counts(&path);
    for (table, rows) in &after_chat {
        let expected = if table.starts_with("chat_") { 1 } else { 2 };
        // The pass itself added one audit entry.
        let expected = if table == "audit_events" { 3 } else { expected };
        assert_eq!(*rows, expected, "{table}");
    }

    let trace = store
        .purge_history(NOW, &Policy::from_days(None, Some(30), None), BATCH)
        .unwrap();
    assert_eq!(trace.total(), 8, "{:?}", trace.rows);
    assert!(!trace.rows.contains_key("audit_events"));
    assert!(!trace.rows.contains_key("chat_sessions"));

    let audit = store
        .purge_history(NOW, &Policy::from_days(None, None, Some(30)), BATCH)
        .unwrap();
    assert_eq!(audit.rows, BTreeMap::from([("audit_events", 1)]));

    // What is left everywhere is the recent row; the old ones are gone.
    let connection = raw(&path);
    for (table, id) in [
        ("chat_sessions", "cs"),
        ("chat_messages", "cm"),
        ("run_agent_steps", "as"),
        ("trigger_events", "te"),
        ("notifications", "no"),
        ("dlq_entries", "dl"),
        ("arena_runs", "ar"),
        ("eval_runs", "ev"),
        ("workflow_test_runs", "wt"),
    ] {
        let ids: Vec<String> = connection
            .prepare(&format!("SELECT id FROM {table}"))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(ids, vec![format!("{id}-new")], "{table}");
    }
    let texts: Vec<String> = connection
        .prepare("SELECT text FROM channel_messages")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(texts, vec!["PRIVATE-new".to_owned()]);
    // A second pass with everything on finds nothing more to do, and says nothing.
    let entries = retention_entries(&path).len();
    let again = store
        .purge_history(NOW, &Policy::from_days(Some(30), Some(30), Some(30)), BATCH)
        .unwrap();
    assert_eq!(again.total(), 0);
    assert_eq!(retention_entries(&path).len(), entries);
}

/// A pinned thread is kept on purpose and an open dead-letter entry still
/// waits for someone: neither goes, whatever its age.
#[test]
fn pinned_threads_and_open_dead_letters_stay_whatever_their_age() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "kept", 1, "default", 1, "open");
    seed(&path, "gone", 1, "default", 0, "replayed");
    store
        .purge_history(NOW, &Policy::from_days(Some(1), Some(1), None), BATCH)
        .unwrap();
    let connection = raw(&path);
    let one = |sql: &str| -> Vec<String> {
        connection
            .prepare(sql)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(one("SELECT id FROM chat_sessions"), vec!["cs-kept"]);
    assert_eq!(one("SELECT id FROM chat_messages"), vec!["cm-kept"]);
    assert_eq!(one("SELECT id FROM dlq_entries"), vec!["dl-kept"]);
}

/// A pass takes a bounded number of rows per table, oldest first; the rest
/// goes in later passes until none is left.
#[test]
fn a_pass_is_bounded_and_later_passes_finish_the_backlog() {
    let path = Database::new();
    let mut store = path.open();
    for index in 0..10 {
        seed(
            &path,
            &format!("r{index}"),
            1_000 + index,
            "default",
            0,
            "dismissed",
        );
    }
    let policy = Policy::from_days(None, Some(1), None);
    let first = store.purge_history(NOW, &policy, 3).unwrap();
    assert!(
        first.rows.values().all(|rows| *rows == 3),
        "{:?}",
        first.rows
    );
    // Oldest first: the three earliest are the ones that went.
    let left: Vec<String> = raw(&path)
        .prepare("SELECT id FROM arena_runs ORDER BY created_at")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(left.first().map(String::as_str), Some("ar-r3"));
    let mut passes = 1;
    while store.purge_history(NOW, &policy, 3).unwrap().total() > 0 {
        passes += 1;
        assert!(passes < 10);
    }
    assert_eq!(passes, 4);
    assert_eq!(counts(&path)["arena_runs"], 0);
    assert_eq!(
        counts(&path)["chat_sessions"],
        10,
        "chat has no keep time here"
    );
}

/// Every pass that removes something leaves one audit entry per workspace:
/// counts and the policy, and none of the content that was removed. With an
/// audit keep time on, the entry it has just written is not swept away.
#[test]
fn a_pass_is_audited_per_workspace_with_numbers_only() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "a1", 1, "default", 0, "dismissed");
    seed(&path, "a2", 2, "default", 0, "dismissed");
    seed(&path, "b1", 3, "team-b", 0, "dismissed");
    store
        .purge_history(NOW, &Policy::from_days(Some(7), Some(7), Some(7)), BATCH)
        .unwrap();
    let entries = retention_entries(&path);
    assert_eq!(entries.len(), 2);
    let (workspace, summary, metadata) = &entries[0];
    assert_eq!(workspace, "default");
    let metadata: serde_json::Value = serde_json::from_str(metadata).unwrap();
    // Channel messages carry no workspace and are counted under the default one.
    assert_eq!(metadata["removed"]["channel_messages"], 3);
    assert_eq!(metadata["removed"]["chat_sessions"], 2);
    assert_eq!(metadata["removed"]["chat_messages"], 2);
    assert_eq!(metadata["removed"]["audit_events"], 2);
    assert_eq!(metadata["policy"]["chat_days"], 7);
    assert!(summary.starts_with("Retention removed "), "{summary}");
    let (workspace, _, metadata) = &entries[1];
    assert_eq!(workspace, "team-b");
    let metadata: serde_json::Value = serde_json::from_str(metadata).unwrap();
    assert_eq!(metadata["removed"]["chat_sessions"], 1);
    assert!(metadata["removed"].get("channel_messages").is_none());
    for (_, summary, metadata) in &entries {
        assert!(!summary.contains("PRIVATE") && !metadata.contains("PRIVATE"));
    }
    // Only the two entries about the pass are left in the audit log.
    assert_eq!(counts(&path)["audit_events"], 2);
}

/// If the audit entry cannot be written, the pass removes nothing: deletes
/// and their record are one transaction.
#[test]
fn a_pass_that_cannot_be_recorded_removes_nothing() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "old", 1, "default", 0, "dismissed");
    raw(&path)
        .execute_batch(
            "CREATE TRIGGER refuse_retention_audit BEFORE INSERT ON audit_events
             WHEN NEW.entity_id='history-retention'
             BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END;",
        )
        .unwrap();
    let before = counts(&path);
    assert!(
        store
            .purge_history(NOW, &Policy::from_days(Some(1), Some(1), Some(1)), BATCH)
            .is_err()
    );
    assert_eq!(counts(&path), before);
    // The store is left usable: with the obstacle gone, the next pass works.
    raw(&path)
        .execute_batch("DROP TRIGGER refuse_retention_audit")
        .unwrap();
    let purged = store
        .purge_history(NOW, &Policy::from_days(Some(1), Some(1), Some(1)), BATCH)
        .unwrap();
    assert_eq!(purged.total(), 11);
}

/// What the purge leaves in the live database files. Before it, the removed
/// text is there; after it, it is not: freed pages are overwritten and the
/// write-ahead log is emptied. This says nothing about earlier backups or
/// snapshots of the volume, which the process cannot reach.
#[test]
fn removed_history_is_no_longer_in_the_live_database_files() {
    let path = Database::new();
    let mut store = path.open();
    seed(&path, "zq7vanish", 1, "default", 0, "dismissed");
    seed(&path, "zq7stays", NOW, "default", 0, "dismissed");
    assert!(files_contain(&path, "PRIVATE-zq7vanish"));
    store
        .purge_history(NOW, &Policy::from_days(Some(1), Some(1), Some(1)), BATCH)
        .unwrap();
    assert!(!files_contain(&path, "PRIVATE-zq7vanish"));
    assert!(files_contain(&path, "PRIVATE-zq7stays"));
}
