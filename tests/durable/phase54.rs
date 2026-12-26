//! Compute hosts and their sessions: only a person opens one, a host has at
//! most one, and time or idleness ends it.
use super::Database;
use reddington::compute::HostDraft;
use reddington::model::Error;

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

fn draft(id: &str, key: bool) -> HostDraft {
    HostDraft {
        id: id.into(),
        name: "GPU box".into(),
        host: "10.0.0.7".into(),
        port: None,
        username: "trainer".into(),
        identity_file_env: "COMPUTE_TEST_KEY_FILE".into(),
        host_key: key.then(|| "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ".into()),
        workdir: "/srv/reddington".into(),
        max_minutes: Some(30),
        idle_minutes: Some(5),
        enabled: None,
    }
}

const MINUTE: i64 = 60_000;

#[test]
fn a_host_stores_names_and_a_public_key_only() {
    let path = Database::new();
    let mut store = path.open();
    let host = store
        .save_compute_host("default", draft("gpu", true), 10)
        .unwrap();
    assert_eq!(
        (host.port, host.max_minutes, host.idle_minutes, host.enabled),
        (22, 30, 5, true)
    );
    assert_eq!(host.identity_status, "MISSING ENV");
    assert!(
        host.host_key_fingerprint
            .as_deref()
            .is_some_and(|print| print.starts_with("SHA256:"))
    );
    // Saving again updates in place; workspaces do not see each other's hosts.
    let mut renamed = draft("gpu", true);
    renamed.name = "Big GPU box".into();
    let again = store.save_compute_host("default", renamed, 20).unwrap();
    assert_eq!(
        (again.name.as_str(), again.created_ms, again.updated_ms),
        ("Big GPU box", 10, 20)
    );
    assert_eq!(store.compute_hosts("default").unwrap().len(), 1);
    assert!(store.compute_hosts("other").unwrap().is_empty());
    assert!(matches!(
        store.compute_host("other", "gpu"),
        Err(Error::NotFound)
    ));
    let mut bad = draft("gpu2", true);
    bad.identity_file_env = "/root/.ssh/id_ed25519".into();
    assert!(matches!(
        store.save_compute_host("default", bad, 30),
        Err(Error::Invalid(_))
    ));
    let columns: Vec<String> = raw(&path)
        .prepare("SELECT name FROM pragma_table_info('compute_hosts')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(!columns.iter().any(|name| name.contains("private")
        || name.contains("password")
        || name == "identity_file"));
}

#[test]
fn only_a_grant_opens_a_session_and_a_host_has_one() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_host("default", draft("gpu", true), 1)
        .unwrap();
    store
        .save_compute_host("default", draft("unpinned", false), 1)
        .unwrap();
    // Nothing is usable until a person grants.
    assert!(matches!(
        store.use_compute_session("default", "gpu", 5),
        Err(Error::Invalid(_))
    ));
    let asked = store
        .request_compute_session("default", "gpu", "agent:worker", "train", Some(600), 10)
        .unwrap();
    assert_eq!(
        (
            asked.status.as_str(),
            asked.minutes,
            asked.granted_by.as_deref()
        ),
        ("requested", 30, None)
    );
    // Asking again does not pile up requests, and a request is not a session.
    let again = store
        .request_compute_session("default", "gpu", "agent:other", "more", None, 11)
        .unwrap();
    assert_eq!(again.id, asked.id);
    assert!(matches!(
        store.use_compute_session("default", "gpu", 12),
        Err(Error::Invalid(_))
    ));
    // A host with no pinned key gets no session.
    assert!(matches!(
        store.grant_compute_session("default", "unpinned", None, "owner", 12),
        Err(Error::Invalid(_))
    ));
    let granted = store
        .grant_compute_session("default", "gpu", Some(10), "owner", 20)
        .unwrap();
    assert_eq!(granted.id, asked.id);
    assert_eq!((granted.status.as_str(), granted.minutes), ("active", 10));
    assert_eq!(
        (granted.granted_by.as_deref(), granted.expires_ms),
        (Some("owner"), Some(20 + 10 * MINUTE))
    );
    assert!(matches!(
        store.grant_compute_session("default", "gpu", None, "owner", 21),
        Err(Error::Conflict(_))
    ));
    // While it is live an agent's request returns it, and the host cannot move or go.
    let live = store
        .request_compute_session("default", "gpu", "agent:worker", "", None, 22)
        .unwrap();
    assert_eq!((live.id, live.status.as_str()), (asked.id, "active"));
    let mut moved = draft("gpu", true);
    moved.host = "10.0.0.8".into();
    assert!(matches!(
        store.save_compute_host("default", moved, 23),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.delete_compute_host("default", "gpu"),
        Err(Error::Conflict(_))
    ));
    let (used, _) = store.use_compute_session("default", "gpu", 30).unwrap();
    assert_eq!((used.commands, used.last_used_ms), (1, Some(30)));
    // The grant is longer than the host allows: held to the host's ceiling.
    store
        .end_compute_session(asked.id, "stopped", 40)
        .unwrap()
        .unwrap();
    assert!(
        store
            .end_compute_session(asked.id, "stopped", 41)
            .unwrap()
            .is_none()
    );
    let long = store
        .grant_compute_session("default", "gpu", Some(1440), "owner", 50)
        .unwrap();
    assert_eq!(long.minutes, 30);
    assert_ne!(long.id, asked.id);
}

#[test]
fn time_and_idleness_end_a_session() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_host("default", draft("gpu", true), 0)
        .unwrap();
    let session = store
        .grant_compute_session("default", "gpu", Some(20), "owner", 0)
        .unwrap();
    assert!(store.due_compute_sessions(4 * MINUTE).unwrap().is_empty());
    // Idle for the host's five minutes: due, and no longer usable even before the janitor runs.
    let due = store.due_compute_sessions(5 * MINUTE).unwrap();
    assert_eq!((due.len(), due[0].0.id, due[0].2), (1, session.id, "idle"));
    assert!(matches!(
        store.use_compute_session("default", "gpu", 5 * MINUTE),
        Err(Error::Invalid(_))
    ));
    store
        .end_compute_session(session.id, "idle", 5 * MINUTE)
        .unwrap()
        .unwrap();
    // Kept busy, it still ends at its time.
    let busy = store
        .grant_compute_session("default", "gpu", Some(20), "owner", 10 * MINUTE)
        .unwrap();
    for minute in (12..30).step_by(2) {
        store
            .use_compute_session("default", "gpu", minute * MINUTE)
            .unwrap();
    }
    assert!(matches!(
        store.use_compute_session("default", "gpu", 30 * MINUTE),
        Err(Error::Invalid(_))
    ));
    let due = store.due_compute_sessions(30 * MINUTE).unwrap();
    assert_eq!((due[0].0.id, due[0].2), (busy.id, "time"));
    // A disabled host refuses work at once.
    store
        .end_compute_session(busy.id, "time", 30 * MINUTE)
        .unwrap();
    store
        .grant_compute_session("default", "gpu", None, "owner", 40 * MINUTE)
        .unwrap();
    let mut off = draft("gpu", true);
    off.enabled = Some(false);
    store
        .save_compute_host("default", off, 41 * MINUTE)
        .unwrap();
    assert!(matches!(
        store.use_compute_session("default", "gpu", 41 * MINUTE),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn a_request_can_be_denied_and_goes_with_its_host() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_host("default", draft("gpu", true), 0)
        .unwrap();
    let asked = store
        .request_compute_session("default", "gpu", "agent:a", "", None, 1)
        .unwrap();
    let denied = store.deny_compute_session(asked.id, "owner", 2).unwrap();
    assert_eq!(
        (denied.status.as_str(), denied.end_reason.as_deref()),
        ("denied", Some("denied"))
    );
    assert!(matches!(
        store.deny_compute_session(asked.id, "owner", 3),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.deny_compute_session(9999, "owner", 3),
        Err(Error::NotFound)
    ));
    let next = store
        .request_compute_session("default", "gpu", "agent:a", "", None, 4)
        .unwrap();
    assert_ne!(next.id, asked.id);
    assert!(store.delete_compute_host("default", "gpu").unwrap());
    assert_eq!(store.compute_session(next.id).unwrap().status, "denied");
    assert!(!store.delete_compute_host("default", "gpu").unwrap());
    // The table itself refuses two live sessions on one host.
    let connection = raw(&path);
    let insert = "INSERT INTO compute_sessions(workspace_id,host_id,status,requested_by,minutes,created_ms) VALUES('default','x','active','a',5,1)";
    connection.execute(insert, []).unwrap();
    assert!(connection.execute(insert, []).is_err());
}

/// An ended session owes its host a cleanup until the host confirms it, for an hour.
#[test]
fn an_ended_session_is_owed_a_cleanup_until_the_host_confirms() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_host("default", draft("gpu", true), 0)
        .unwrap();
    let session = store
        .grant_compute_session("default", "gpu", None, "owner", 0)
        .unwrap();
    // Active sessions, and requests that never ran, owe nothing.
    assert!(store.uncleaned_compute_sessions(MINUTE).unwrap().is_empty());
    store
        .end_compute_session(session.id, "stopped", MINUTE)
        .unwrap()
        .unwrap();
    let asked = store
        .request_compute_session("default", "gpu", "agent:a", "", None, MINUTE)
        .unwrap();
    store
        .deny_compute_session(asked.id, "owner", MINUTE)
        .unwrap();
    // As if the server had gone down right after ending it: the next pass still finds it.
    drop(store);
    let mut store = path.open();
    let owed = store.uncleaned_compute_sessions(2 * MINUTE).unwrap();
    assert_eq!((owed.len(), owed[0].0.id), (1, session.id));
    assert_eq!(
        store.uncleaned_compute_sessions(60 * MINUTE).unwrap().len(),
        1
    );
    // After an hour without an answer it is left to a person.
    assert!(
        store
            .uncleaned_compute_sessions(62 * MINUTE)
            .unwrap()
            .is_empty()
    );
    store
        .mark_compute_session_cleaned(session.id, 3 * MINUTE)
        .unwrap();
    assert!(
        store
            .uncleaned_compute_sessions(4 * MINUTE)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.compute_session(session.id).unwrap().cleaned_ms,
        Some(3 * MINUTE)
    );
}

/// A version 62 database gains the two compute tables and nothing else changes.
#[test]
fn a_version_62_database_is_upgraded_in_place() {
    let path = Database::new();
    drop(path.open());
    raw(&path)
        .execute_batch(
            "DROP TABLE compute_sessions; DROP TABLE compute_hosts; PRAGMA user_version=62;",
        )
        .unwrap();
    let mut store = path.open();
    let version: i64 = raw(&path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
    assert!(store.compute_hosts("default").unwrap().is_empty());
    store
        .save_compute_host("default", draft("gpu", true), 1)
        .unwrap();
}
