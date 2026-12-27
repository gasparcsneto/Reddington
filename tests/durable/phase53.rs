//! Agent sandboxes: one row, one slot and so one Linux user per session.
use super::Database;
use reddington::model::Error;
use reddington::sandbox::{Level, SLOTS};

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

#[test]
fn a_session_keeps_its_slot_and_no_two_sessions_share_one() {
    let path = Database::new();
    let mut store = path.open();
    let first = store
        .open_sandbox("run-1", "default", Some(1), Level::User, 10)
        .unwrap();
    let second = store
        .open_sandbox("run-2", "default", Some(2), Level::User, 11)
        .unwrap();
    let third = store
        .open_sandbox("run-3", "other", Some(3), Level::None, 12)
        .unwrap();
    assert_eq!((first, second, third), (0, 1, 2));
    // Asking again is the same session: same slot, later use.
    assert_eq!(
        store
            .open_sandbox("run-2", "default", Some(2), Level::User, 50)
            .unwrap(),
        1
    );
    let rows = store.sandboxes(None).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].session_key, "run-2");
    assert_eq!((rows[0].last_used_ms, rows[0].created_ms), (50, 11));
    // A user id only where the session has a user of its own, and never the same one twice.
    let uid = |key: &str| store.sandbox(key).unwrap().uid;
    assert_eq!(uid("run-3"), None);
    assert!(uid("run-1").is_some() && uid("run-1") != uid("run-2"));
    assert_eq!(uid("run-2").unwrap() - uid("run-1").unwrap(), 1);
    assert_eq!(store.sandboxes(Some("other")).unwrap().len(), 1);
    assert!(matches!(store.sandbox("run-9"), Err(Error::NotFound)));
}

#[test]
fn a_removed_session_frees_its_slot_for_the_next_one() {
    let path = Database::new();
    let mut store = path.open();
    for run in 1..=3 {
        store
            .open_sandbox(
                &format!("run-{run}"),
                "default",
                Some(run),
                Level::User,
                run,
            )
            .unwrap();
    }
    assert!(store.forget_sandbox("run-2").unwrap());
    assert!(!store.forget_sandbox("run-2").unwrap());
    // The lowest free slot, which is the one just freed.
    assert_eq!(
        store
            .open_sandbox("run-4", "default", Some(4), Level::User, 9)
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .open_sandbox("run-5", "default", Some(5), Level::User, 9)
            .unwrap(),
        3
    );
}

#[test]
fn slots_run_out_instead_of_being_shared() {
    let path = Database::new();
    let mut store = path.open();
    {
        let connection = raw(&path);
        let tx = connection.unchecked_transaction().unwrap();
        for slot in 0..SLOTS {
            tx.execute(
                "INSERT INTO agent_sandboxes(session_key,workspace_id,slot,level,created_ms,last_used_ms)
                 VALUES(?1,'default',?2,'user',1,1)",
                rusqlite::params![format!("held-{slot}"), slot],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    assert!(matches!(
        store.open_sandbox("run-1", "default", Some(1), Level::User, 2),
        Err(Error::Conflict(_))
    ));
    // The table itself refuses a second session on a slot, and a slot outside the range.
    let connection = raw(&path);
    for (key, slot) in [("twin", 5), ("beyond", 1000)] {
        assert!(
            connection
                .execute(
                    "INSERT INTO agent_sandboxes(session_key,workspace_id,slot,level,created_ms,last_used_ms)
                     VALUES(?1,'default',?2,'user',1,1)",
                    rusqlite::params![key, slot],
                )
                .is_err(),
            "{key}"
        );
    }
    assert!(store.forget_sandbox("held-7").unwrap());
    assert_eq!(
        store
            .open_sandbox("run-1", "default", Some(1), Level::User, 2)
            .unwrap(),
        7
    );
}

#[test]
fn keys_are_plain_and_idle_sessions_are_found_oldest_first() {
    let path = Database::new();
    let mut store = path.open();
    for bad in ["", "../etc", "a/b", "a b", "run.1"] {
        assert!(
            matches!(
                store.open_sandbox(bad, "default", None, Level::None, 1),
                Err(Error::Invalid(_))
            ),
            "{bad:?}"
        );
    }
    store
        .open_sandbox("old", "default", None, Level::None, 100)
        .unwrap();
    store
        .open_sandbox("older", "default", None, Level::None, 50)
        .unwrap();
    store
        .open_sandbox("fresh", "default", None, Level::None, 900)
        .unwrap();
    let idle: Vec<String> = store
        .idle_sandboxes(500, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.session_key)
        .collect();
    assert_eq!(idle, ["older", "old"]);
    assert_eq!(store.idle_sandboxes(500, 1).unwrap().len(), 1);
    store.measure_sandbox("old", 4096, true, 600).unwrap();
    let row = store.sandbox("old").unwrap();
    assert_eq!(
        (row.bytes, row.over_quota, row.last_used_ms),
        (4096, true, 600)
    );
    assert_eq!(store.idle_sandboxes(500, 10).unwrap().len(), 1);
}

/// A version 61 database gains the sandbox table and nothing else changes.
#[test]
fn a_version_61_database_is_upgraded_in_place() {
    let path = Database::new();
    drop(path.open());
    raw(&path)
        .execute_batch("DROP TABLE agent_sandboxes; PRAGMA user_version=61;")
        .unwrap();
    let mut store = path.open();
    let version: i64 = raw(&path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
    assert!(store.sandboxes(None).unwrap().is_empty());
    assert_eq!(
        store
            .open_sandbox("run-1", "default", Some(1), Level::None, 1)
            .unwrap(),
        0
    );
}

/// The database is the server user's alone: a sandboxed command runs as another user.
#[cfg(unix)]
#[test]
fn the_database_file_is_closed_to_other_users() {
    use std::os::unix::fs::PermissionsExt;
    let path = Database::new();
    drop(path.open());
    let file = path.0.join("ledger.sqlite");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let store = path.open();
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(store);
}

#[test]
fn with_most_slots_taken_the_sandboxes_of_ended_runs_are_offered_for_removal() {
    use reddington::sandbox::CROWDED_SLOTS;
    let path = Database::new();
    let mut store = path.open();
    let open = |store: &mut reddington::sqlite::SqliteStore, run: i64| {
        store
            .open_sandbox(
                &format!("run-{run}"),
                "default",
                Some(run),
                Level::User,
                run,
            )
            .unwrap()
    };
    for run in 1..i64::from(CROWDED_SLOTS) {
        open(&mut store, run);
    }
    // Runs 1 to 5 are still going; a thread's sandbox and one without a run are never taken.
    let ledger = raw(&path);
    // The rows stand for runs; their workflow is not part of what is checked.
    ledger.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    for run in 1..=5 {
        ledger
            .execute(
                "INSERT INTO runs(id,workflow_id,revision,input,state,created_ms) VALUES(?1,'w',1,'{}','running',0)",
                [run],
            )
            .unwrap();
    }
    ledger
        .execute(
            "INSERT INTO runs(id,workflow_id,revision,input,state,created_ms,finished_ms) VALUES(6,'w',1,'{}','succeeded',0,9)",
            [],
        )
        .unwrap();
    // One slot short of crowded: nothing is offered, however many runs have ended.
    assert!(store.crowded_sandboxes(25).unwrap().is_empty());
    store
        .open_sandbox("chat-7", "default", None, Level::User, 0)
        .unwrap();
    let offered = store.crowded_sandboxes(25).unwrap();
    let keys: Vec<_> = offered.iter().map(|row| row.session_key.as_str()).collect();
    // Oldest first, past the runs still going: run 6 has ended, and so has
    // every run whose record is no longer kept.
    assert_eq!(keys.len(), 25);
    assert_eq!(&keys[..3], ["run-6", "run-7", "run-8"]);
    assert!(!keys.iter().any(|key| key.starts_with("chat-")));
    // Removing them makes room, and then nothing more is offered.
    for row in &offered {
        assert!(store.forget_sandbox(&row.session_key).unwrap());
    }
    assert!(store.crowded_sandboxes(25).unwrap().is_empty());
    assert_eq!(open(&mut store, 5_000), 5);
}
