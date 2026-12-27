//! Rented compute: a provider stores names and prices only, an approval is
//! held to the owner's ceilings, and an instance is owed a destroy until the
//! provider confirms it.
use super::Database;
use reddington::compute_rental::{ProviderDraft, UNASSIGNED, month_start_ms, worst_cost};
use reddington::model::Error;
use serde_json::json;

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

// `PATH` and `CARGO` are set whenever these tests run: the first stands for a
// key that is present, the second names a file that exists.
fn draft(id: &str) -> ProviderDraft {
    serde_json::from_value(json!({
        "id": id,
        "name": "GPU cloud",
        "api_key_env": "PATH",
        "manifest": {
            "base_url": "https://api.gpu.example",
            "create": {"method": "POST", "path": "/v1/instances", "body": {"name": "{{name}}"}},
            "status": {"method": "GET", "path": "/v1/instances/{{id}}"},
            "destroy": {"method": "DELETE", "path": "/v1/instances/{{id}}"},
            "id_path": "id",
            "state_path": "status",
            "ready_values": ["running"],
            "host_path": "ip",
            "start_minutes": 10
        },
        "hourly_usd": 1.2,
        "max_session_usd": 1.0,
        "max_month_usd": 2.0,
        "username": "ubuntu",
        "identity_file_env": "CARGO",
        "workdir": "/home/ubuntu/reddington",
        "max_minutes": 120,
        "idle_minutes": 10
    }))
    .unwrap()
}

const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJ";
const MINUTE: i64 = 60_000;
// 2026-12-10T00:00:00Z, well inside a month.
const NOW: i64 = 1_796_860_800_000;

#[test]
fn a_provider_stores_names_and_prices_and_stands_as_a_host() {
    let path = Database::new();
    let mut store = path.open();
    let provider = store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
    assert_eq!(provider.api_key_status, "SET");
    assert_eq!(
        (provider.auth_header.as_str(), provider.auth_prefix.as_str()),
        ("Authorization", "Bearer ")
    );
    assert_eq!(provider.month_usd, 0.0);
    // The provider is a compute host with no address until something is rented.
    let host = store.compute_host("default", "gpu").unwrap();
    assert_eq!(
        (host.host.as_str(), host.host_key.as_deref()),
        (UNASSIGNED, None)
    );
    assert_eq!((host.max_minutes, host.idle_minutes), (120, 10));
    assert!(store.is_compute_provider("default", "gpu").unwrap());
    assert!(!store.is_compute_provider("other", "gpu").unwrap());
    assert!(store.compute_providers("other", NOW).unwrap().is_empty());

    type Change = fn(&mut ProviderDraft);
    let bad: [(&str, Change); 6] = [
        ("a key instead of a variable's name", |d| {
            d.api_key_env = "the-key-itself-not-a-name".into()
        }),
        ("no price", |d| d.hourly_usd = 0.0),
        ("a monthly ceiling below one session's", |d| {
            d.max_month_usd = 0.5
        }),
        ("a header with a value", |d| {
            d.auth_header = Some("X-Key: abc".into())
        }),
        ("a key path instead of a variable's name", |d| {
            d.identity_file_env = "/root/.ssh/id".into()
        }),
        ("a folder that climbs", |d| d.workdir = "/srv/../etc".into()),
    ];
    for (name, change) in bad {
        let mut changed = draft("other");
        change(&mut changed);
        assert!(
            matches!(
                store.save_compute_provider("default", changed, NOW),
                Err(Error::Invalid(_))
            ),
            "{name}"
        );
    }
    // A plain host's id is not taken over, and nothing secret has a column.
    let plain: reddington::compute::HostDraft = serde_json::from_value(json!({
        "id": "box", "name": "Box", "host": "10.0.0.7", "username": "u",
        "identity_file_env": "CARGO", "workdir": "/srv/r"
    }))
    .unwrap();
    store.save_compute_host("default", plain, NOW).unwrap();
    assert!(matches!(
        store.save_compute_provider("default", draft("box"), NOW),
        Err(Error::Conflict(_))
    ));
    let columns: Vec<String> = raw(&path)
        .prepare("SELECT name FROM pragma_table_info('compute_providers')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        !columns
            .iter()
            .any(|name| name.contains("secret") || name.contains("token") || name == "api_key")
    );
    assert!(
        store
            .delete_compute_provider("default", "gpu", NOW)
            .unwrap()
    );
    assert!(matches!(
        store.compute_host("default", "gpu"),
        Err(Error::NotFound)
    ));
    assert!(
        !store
            .delete_compute_provider("default", "gpu", NOW)
            .unwrap()
    );
}

#[test]
fn an_approval_is_held_to_the_session_and_monthly_ceilings() {
    let path = Database::new();
    let mut store = path.open();
    let provider = store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
    // The ceiling counts the 10 minutes the instance may take to start.
    assert!((worst_cost(&provider, 30) - 0.8).abs() < 1e-9);
    let refused = store
        .approve_compute_rental("default", "gpu", 45, "ana", NOW)
        .unwrap_err();
    assert!(
        matches!(&refused, Error::Invalid(text) if text.contains("ceiling of $1.00 per session")),
        "{refused:?}"
    );
    assert!(matches!(
        store.approve_compute_rental("default", "gpu", 0, "ana", NOW),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.approve_compute_rental("default", "gpu", 121, "ana", NOW),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.approve_compute_rental("default", "nope", 10, "ana", NOW),
        Err(Error::NotFound)
    ));

    let first = store
        .approve_compute_rental("default", "gpu", 30, "ana", NOW)
        .unwrap();
    assert_eq!(
        (first.status.as_str(), first.label.as_str(), first.minutes),
        ("creating", "reddington-gpu-1", 30)
    );
    assert_eq!(first.hourly_usd, 1.2);
    // One instance per provider, whatever its state.
    assert!(matches!(
        store.approve_compute_rental("default", "gpu", 10, "ana", NOW),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.save_compute_provider("default", draft("gpu"), NOW),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.delete_compute_provider("default", "gpu", NOW),
        Err(Error::Conflict(_))
    ));

    // It ran for an hour: $1.20 of this month's $2.00 is spent.
    store.set_compute_rental_instance(first.id, "i-1").unwrap();
    store
        .start_compute_rental(first.id, "203.0.113.9", 22, KEY, &json!({}), NOW + MINUTE)
        .unwrap();
    let session = store
        .active_compute_session("default", "gpu")
        .unwrap()
        .unwrap();
    store
        .end_compute_session(session.id, "stopped", NOW + 59 * MINUTE)
        .unwrap();
    store
        .release_compute_rental(first.id, None, NOW + 59 * MINUTE)
        .unwrap();
    store
        .finish_compute_rental(first.id, NOW + 60 * MINUTE)
        .unwrap();
    let spent = store
        .compute_provider("default", "gpu", NOW + 61 * MINUTE)
        .unwrap()
        .month_usd;
    assert!((spent - 1.2).abs() < 1e-9, "{spent}");
    // 35 min + start would be $0.90 more: over the month. 20 min ($0.60) still fits.
    let over = store
        .approve_compute_rental("default", "gpu", 35, "ana", NOW + 61 * MINUTE)
        .unwrap_err();
    assert!(
        matches!(&over, Error::Invalid(text) if text.contains("monthly ceiling of $2.00")),
        "{over:?}"
    );
    let second = store
        .approve_compute_rental("default", "gpu", 20, "ana", NOW + 61 * MINUTE)
        .unwrap();
    // A rental that never got an instance costs nothing and frees the provider.
    store
        .fail_uncreated_rental(second.id, "the provider refused", NOW + 62 * MINUTE)
        .unwrap();
    let failed = store
        .compute_rental(second.id, NOW + 62 * MINUTE)
        .unwrap();
    assert_eq!((failed.status.as_str(), failed.cost_usd), ("failed", 0.0));
    assert_eq!(failed.last_error.as_deref(), Some("the provider refused"));
    // Next month the count starts again.
    let next_month = month_start_ms(NOW) + 32 * 24 * 60 * MINUTE;
    assert_eq!(
        store
            .compute_provider("default", "gpu", next_month)
            .unwrap()
            .month_usd,
        0.0
    );
    store
        .approve_compute_rental("default", "gpu", 30, "ana", next_month)
        .unwrap();
}

#[test]
fn a_ready_instance_becomes_the_host_and_opens_the_approved_session() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
    // An agent asked first; the approval answers its request.
    let asked = store
        .request_compute_session("default", "gpu", "run-7", "train", Some(30), NOW)
        .unwrap();
    let rental = store
        .approve_compute_rental("default", "gpu", 30, "ana", NOW)
        .unwrap();
    // No session exists while the instance starts.
    assert!(
        store
            .active_compute_session("default", "gpu")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .grant_compute_session("default", "gpu", Some(5), "ana", NOW)
            .is_err()
    );
    store.set_compute_rental_instance(rental.id, "i-9").unwrap();
    assert!(matches!(
        store.start_compute_rental(rental.id, "203.0.113.9", 2201, "not a key", &json!({}), NOW),
        Err(Error::Invalid(_))
    ));
    let info = json!({"gpus": ["RTX 4090, 24564 MiB"]});
    let session = store
        .start_compute_rental(rental.id, "203.0.113.9", 2201, KEY, &info, NOW + 2 * MINUTE)
        .unwrap();
    assert_eq!(
        (session.id, session.status.as_str(), session.minutes),
        (asked.id, "active", 30)
    );
    assert_eq!(session.granted_by.as_deref(), Some("ana"));
    assert_eq!(session.info.as_ref(), Some(&info));
    let host = store.compute_host("default", "gpu").unwrap();
    assert_eq!(
        (host.host.as_str(), host.port, host.host_key.as_deref()),
        ("203.0.113.9", 2201, Some(KEY))
    );
    let running = store.compute_rental(rental.id, NOW + 2 * MINUTE).unwrap();
    assert_eq!(
        (running.status.as_str(), running.running_ms),
        ("running", Some(NOW + 2 * MINUTE))
    );
    // It cannot start twice.
    assert!(matches!(
        store.start_compute_rental(rental.id, "203.0.113.9", 2201, KEY, &info, NOW + 3 * MINUTE),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn an_instance_is_owed_a_destroy_until_the_provider_confirms() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
    let rental = store
        .approve_compute_rental("default", "gpu", 30, "ana", NOW)
        .unwrap();
    store.set_compute_rental_instance(rental.id, "i-3").unwrap();
    let session = store
        .start_compute_rental(rental.id, "203.0.113.9", 22, KEY, &json!({}), NOW)
        .unwrap();
    store
        .end_compute_session(session.id, "time", NOW + 30 * MINUTE)
        .unwrap();
    let owed = store
        .release_compute_rental(rental.id, None, NOW + 30 * MINUTE)
        .unwrap();
    assert_eq!(
        (owed.status.as_str(), owed.destroy_ms),
        ("destroying", Some(NOW + 30 * MINUTE))
    );
    // Nothing else is rented from this provider while the destroy is owed.
    assert!(matches!(
        store.approve_compute_rental("default", "gpu", 10, "ana", NOW + 31 * MINUTE),
        Err(Error::Conflict(_))
    ));
    // The provider does not answer: it stays owed, across a restart, and keeps costing.
    store
        .note_compute_rental_attempt(rental.id, "the provider's API could not be reached")
        .unwrap();
    drop(store);
    let mut store = path.open();
    let open = store.open_compute_rentals(NOW + 90 * MINUTE).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].attempts, open[0].status.as_str()),
        (1, "destroying")
    );
    assert!(
        (open[0].cost_usd - 1.8).abs() < 1e-9,
        "{}",
        open[0].cost_usd
    );
    // The host still names the machine, so its jobs can be stopped meanwhile.
    assert_eq!(
        store.compute_host("default", "gpu").unwrap().host,
        "203.0.113.9"
    );
    assert_eq!(
        store
            .uncleaned_compute_sessions(NOW + 40 * MINUTE)
            .unwrap()
            .len(),
        1
    );
    // Confirmed: the cost stops, the address and its key are forgotten, nothing is owed to the session.
    store
        .finish_compute_rental(rental.id, NOW + 100 * MINUTE)
        .unwrap();
    let done = store.compute_rental(rental.id, NOW + 500 * MINUTE).unwrap();
    assert_eq!(
        (done.status.as_str(), done.destroyed_ms),
        ("destroyed", Some(NOW + 100 * MINUTE))
    );
    assert!((done.cost_usd - 2.0).abs() < 1e-9);
    let host = store.compute_host("default", "gpu").unwrap();
    assert_eq!((host.host.as_str(), host.host_key), (UNASSIGNED, None));
    assert!(
        store
            .uncleaned_compute_sessions(NOW + 101 * MINUTE)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .open_compute_rentals(NOW + 101 * MINUTE)
            .unwrap()
            .is_empty()
    );
    // Finishing again changes nothing.
    store
        .finish_compute_rental(rental.id, NOW + 200 * MINUTE)
        .unwrap();
    assert_eq!(
        store
            .compute_rental(rental.id, NOW + 500 * MINUTE)
            .unwrap()
            .destroyed_ms,
        Some(NOW + 100 * MINUTE)
    );
}

#[test]
fn stopping_while_it_starts_destroys_what_exists() {
    let path = Database::new();
    let mut store = path.open();
    store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
    store
        .request_compute_session("default", "gpu", "run-1", "", None, NOW)
        .unwrap();
    let rental = store
        .approve_compute_rental("default", "gpu", 30, "ana", NOW)
        .unwrap();
    store.set_compute_rental_instance(rental.id, "i-5").unwrap();
    let owed = store
        .release_compute_rental(rental.id, Some("stopped by a person"), NOW + MINUTE)
        .unwrap();
    assert_eq!(owed.status, "destroying");
    // The request that waited for the machine is closed, not left pending.
    let sessions = store.compute_sessions("default", 10).unwrap();
    assert_eq!(sessions[0].status, "denied");
    assert!(matches!(
        store.start_compute_rental(
            rental.id,
            "203.0.113.9",
            22,
            KEY,
            &json!({}),
            NOW + 2 * MINUTE
        ),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn a_version_63_database_is_upgraded_in_place() {
    let path = Database::new();
    drop(path.open());
    raw(&path)
        .execute_batch(
            "DROP TABLE compute_rentals; DROP TABLE compute_providers; PRAGMA user_version=63;",
        )
        .unwrap();
    let mut store = path.open();
    let version: i64 = raw(&path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
    assert!(store.compute_providers("default", NOW).unwrap().is_empty());
    store
        .save_compute_provider("default", draft("gpu"), NOW)
        .unwrap();
}
