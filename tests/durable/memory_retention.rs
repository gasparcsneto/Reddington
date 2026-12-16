use super::Database;
use reddington::agent::{DeterministicProvider, MemoryRetention, TurnRequest};
use reddington::model::Error;
use reddington::model_turns::{
    ModelFinish, ModelOutput, ModelTurnAdmission, ModelTurnLogin, ModelTurnPolicy, ModelTurnRequest,
};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use serde_json::json;
use std::sync::mpsc;
use std::time::Duration;

const MARKER: &str = "memory value fixture";

fn remember_until(store: &mut SqliteStore, profile: &str, key: &str, now: i64, expires_ms: i64) {
    store
        .remember_with_retention(
            profile,
            key,
            MARKER.into(),
            Some(MemoryRetention::Until { expires_ms }),
            || Ok(now),
        )
        .unwrap();
}

fn request(key: &str) -> TurnRequest {
    TurnRequest {
        request_key: key.into(),
        input: "Record a synthetic turn".into(),
        recall_key: Some("note".into()),
        tool: None,
        skill: None,
    }
}

#[test]
fn v9_migration_preserves_legacy_notes_and_receipt_shape() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    store.remember("alpha", "note", MARKER.into(), 10).unwrap();
    let old_receipt = store
        .agent_turn(
            "alpha",
            "session",
            request("legacy"),
            &DeterministicProvider,
            11,
        )
        .unwrap();
    let original = serde_json::to_value(old_receipt).unwrap();
    drop(store);

    let v9 = Connection::open(&file).unwrap();
    super::remove_memory_sharing_schema(&v9);
    v9.execute_batch(
        "DROP INDEX profile_memory_expiry; ALTER TABLE profile_memory DROP COLUMN expires_ms;
         PRAGMA user_version=9;",
    )
    .unwrap();
    drop(v9);
    assert_eq!(reddington::backup::verify(&file).unwrap().schema_version, 9);

    let mut upgraded = path.open();
    let note = upgraded.recall_at("alpha", "note", i64::MAX).unwrap();
    assert_eq!(
        serde_json::to_value(note).unwrap(),
        json!({"key":"note","value":MARKER,"updated_ms":10})
    );
    let search = upgraded
        .search_memory("alpha", MARKER, 10, None, || Ok(i64::MAX))
        .unwrap();
    assert_eq!(
        serde_json::to_value(search).unwrap(),
        json!({"items":[{"key":"note","updated_ms":10}],"next_after":null})
    );
    let history = upgraded
        .agent_history("alpha", "session", i64::MAX)
        .unwrap();
    assert_eq!(serde_json::to_value(&history[0]).unwrap(), original);
    let replay = upgraded
        .agent_turn(
            "alpha",
            "session",
            request("legacy"),
            &DeterministicProvider,
            20,
        )
        .unwrap();
    assert_eq!(serde_json::to_value(replay).unwrap(), original);
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
}

#[test]
fn absolute_deadline_survives_retries_and_expiry_is_inclusive() {
    let path = Database::new();
    let mut store = path.open();
    remember_until(&mut store, "alpha", "note", 10, 30);
    store
        .remember("alpha", "note", "revised".into(), 20)
        .unwrap();
    let note = store.recall_at("alpha", "note", 29).unwrap();
    assert_eq!(note.value, "revised");
    assert_eq!(note.expires_ms, Some(30));
    assert!(matches!(
        store.recall_at("alpha", "note", 30),
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.forget_with_clock("alpha", "note", || Ok(30)),
        Err(Error::NotFound)
    );
    for (now, deadline) in [
        (30, 30),
        (30, 30 + 365 * 24 * 60 * 60 * 1_000 + 1),
        (i64::MIN, i64::MAX),
    ] {
        assert!(matches!(
            store.remember_with_retention(
                "alpha",
                "note",
                "invalid".into(),
                Some(MemoryRetention::Until {
                    expires_ms: deadline
                }),
                || Ok(now)
            ),
            Err(Error::Invalid(_))
        ));
    }
    assert_eq!(store.prune_expired_memory(|| Ok(30)).unwrap(), 1);
    remember_until(&mut store, "alpha", "note", 30, 60);
    let note = store
        .remember_with_retention(
            "alpha",
            "note",
            "retained".into(),
            Some(MemoryRetention::UntilDeleted),
            || Ok(40),
        )
        .unwrap();
    assert_eq!(note.expires_ms, None);
    assert_eq!(
        store.recall_at("alpha", "note", 60).unwrap().value,
        "retained"
    );
}

#[test]
fn write_reclaims_expired_profile_quota_without_deleting_neighbor_notes() {
    let path = Database::new();
    let mut store = path.open();
    remember_until(&mut store, "alpha", "old", 10, 20);
    store
        .remember("beta", "old", "neighbor".into(), 10)
        .unwrap();
    for index in 0..31 {
        store
            .remember("alpha", &format!("note-{index}"), MARKER.into(), 11)
            .unwrap();
    }
    assert!(matches!(
        store.remember("alpha", "new", MARKER.into(), 19),
        Err(Error::Conflict(_))
    ));
    store.remember("alpha", "new", MARKER.into(), 20).unwrap();
    assert_eq!(store.prune_expired_memory(|| Ok(20)).unwrap(), 0);
    assert!(matches!(
        store.recall_at("alpha", "old", 20),
        Err(Error::NotFound)
    ));
    assert_eq!(
        store.recall_at("beta", "old", 20).unwrap().value,
        "neighbor"
    );
    assert_eq!(
        store.recall_at("alpha", "new", 20).unwrap().expires_ms,
        None
    );
}

#[test]
fn prune_is_bounded_and_samples_committed_renewal_after_the_writer() {
    let path = Database::new();
    let mut store = path.open();
    for profile in 0..5 {
        for number in 0..32 {
            remember_until(
                &mut store,
                &format!("profile-{profile}"),
                &format!("note-{number:02}"),
                10,
                20,
            );
        }
    }
    let mut collector = path.open();
    let probe = Connection::open(path.0.join("ledger.sqlite")).unwrap();
    probe.busy_timeout(Duration::ZERO).unwrap();
    let (held, acquire) = mpsc::sync_channel(0);
    let (release, proceed) = mpsc::sync_channel(0);
    std::thread::scope(|threads| {
        let writer = threads.spawn(move || {
            store
                .remember_with_retention(
                    "profile-0",
                    "note-00",
                    "renewed".into(),
                    Some(MemoryRetention::Until { expires_ms: 40 }),
                    || {
                        held.send(()).unwrap();
                        proceed.recv_timeout(Duration::from_secs(2)).unwrap();
                        Ok(19)
                    },
                )
                .unwrap();
        });
        acquire.recv_timeout(Duration::from_secs(2)).unwrap();
        let blocked = probe.execute_batch("BEGIN IMMEDIATE");
        release.send(()).unwrap();
        assert!(matches!(
            blocked,
            Err(rusqlite::Error::SqliteFailure(error, _)) if error.code == rusqlite::ErrorCode::DatabaseBusy
        ));
        assert_eq!(collector.prune_expired_memory(|| Ok(20)).unwrap(), 128);
        writer.join().unwrap();
    });
    assert_eq!(
        collector
            .recall_at("profile-0", "note-00", 20)
            .unwrap()
            .value,
        "renewed"
    );
    assert!(matches!(
        collector.recall_at("profile-4", "note-31", 20),
        Err(Error::NotFound)
    ));
    assert_eq!(collector.prune_expired_memory(|| Ok(20)).unwrap(), 31);
    assert_eq!(collector.prune_expired_memory(|| Ok(40)).unwrap(), 1);
}

#[test]
fn deterministic_history_and_replay_store_only_provenance_of_timed_notes() {
    let path = Database::new();
    let mut store = path.open();
    remember_until(&mut store, "alpha", "note", 10, 20);
    let first = store
        .agent_turn(
            "alpha",
            "session",
            request("original"),
            &DeterministicProvider,
            19,
        )
        .unwrap();
    assert!(first.reply.recalled.is_none());
    assert_eq!(
        serde_json::to_value(&first.reply.recalled_source).unwrap(),
        json!({"key":"note", "updated_ms":10, "expires_ms":20})
    );
    assert!(!serde_json::to_string(&first).unwrap().contains(MARKER));
    assert_eq!(store.prune_expired_memory(|| Ok(20)).unwrap(), 1);
    drop(store);

    let mut restarted = path.open();
    let replay = restarted
        .agent_turn(
            "alpha",
            "session",
            request("original"),
            &DeterministicProvider,
            21,
        )
        .unwrap();
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        serde_json::to_value(&replay).unwrap()
    );
    let history = restarted
        .agent_history("alpha", "session", i64::MAX)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&history[0]).unwrap(),
        serde_json::to_value(&first).unwrap()
    );
    let new = restarted
        .agent_turn(
            "alpha",
            "session",
            request("new"),
            &DeterministicProvider,
            21,
        )
        .unwrap();
    assert!(new.reply.recalled.is_none() && new.reply.recalled_source.is_none());
}

#[test]
fn model_admission_preserves_valid_snapshot_and_refuses_expired_new_dispatch() {
    let path = Database::new();
    let mut store = path.open();
    remember_until(&mut store, "alpha", "note", 10, 20);
    let login = || ModelTurnLogin {
        access: SkillAccess::Profile("alpha"),
        profile: "alpha",
        scope_nonce: &[1; 32],
    };
    let policy = || ModelTurnPolicy {
        config_id: "local-v1",
        granted: true,
        slot_reserved: true,
    };
    let request = |key: &str| ModelTurnRequest {
        request_key: key.into(),
        input: "Synthetic prompt".into(),
        recall_key: Some("note".into()),
        skill: None,
        context_route: None,
    };
    let ModelTurnAdmission::Admitted(dispatch) = store
        .admit_model_turn(login(), "session", request("first"), policy(), || Ok(19))
        .unwrap()
    else {
        panic!("expected a new attempt");
    };
    assert!(matches!(
        store.admit_model_turn(login(), "session", request("expired"), policy(), || Ok(20)),
        Err(Error::NotFound)
    ));
    assert_eq!(store.prune_expired_memory(|| Ok(20)).unwrap(), 1);
    assert_eq!(dispatch.memory.unwrap().value, MARKER);
    store
        .complete_model_turn(
            login(),
            dispatch.receipt.id,
            ModelOutput {
                text: "Confirmed output".into(),
                finish: ModelFinish::Stop,
                usage: None,
            },
            || Ok(21),
        )
        .unwrap();
    drop(store);

    let mut restarted = path.open();
    let ModelTurnAdmission::Existing(receipt) = restarted
        .admit_model_turn(login(), "session", request("first"), policy(), || Ok(22))
        .unwrap()
    else {
        panic!("expected previous receipt");
    };
    assert_eq!(receipt.state, "succeeded");
    assert_eq!(receipt.context.memory.unwrap().expires_ms, Some(20));
    assert_eq!(
        restarted.model_turn(SkillAccess::Profile("alpha"), "alpha", "session", "expired"),
        Err(Error::NotFound)
    );
}
