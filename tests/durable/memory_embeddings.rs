use super::{Database, remove_memory_embedding_schema};
use reddington::agent::MemoryRetention;
use reddington::memory_embeddings::{MemoryEmbeddingLease, MemoryEmbeddingModel, MemoryIndexState};
use reddington::model::Error;
use reddington::sqlite::SqliteStore;
use rusqlite::Connection;
use serde_json::json;
use std::sync::Barrier;

const FIRST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECOND: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn configure(store: &mut SqliteStore, profile: &str) -> MemoryEmbeddingModel {
    store
        .configure_memory_embeddings(profile, FIRST, 3, false)
        .unwrap()
}

fn claim(store: &mut SqliteStore, model: &MemoryEmbeddingModel, now: i64) -> MemoryEmbeddingLease {
    store
        .claim_memory_embedding(model, || Ok(now))
        .unwrap()
        .unwrap()
}

fn add_note(store: &mut SqliteStore, profile: &str, key: &str) {
    store
        .remember(profile, key, "synthetic note".into(), 10)
        .unwrap();
}

#[test]
fn v13_migration_preserves_notes_and_keeps_profiles_opt_in() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    add_note(&mut store, "alpha", "note");
    let original = store.recall_at("alpha", "note", 10).unwrap();
    drop(store);

    let v13 = Connection::open(&file).unwrap();
    remove_memory_embedding_schema(&v13);
    v13.execute_batch("PRAGMA user_version=13;").unwrap();
    drop(v13);

    let mut upgraded = path.open();
    assert_eq!(
        reddington::backup::verify(&file).unwrap().schema_version,
        super::CURRENT_SCHEMA_VERSION
    );
    assert_eq!(
        serde_json::to_value(upgraded.recall_at("alpha", "note", 10).unwrap()).unwrap(),
        serde_json::to_value(original).unwrap()
    );
    assert!(upgraded.memory_embedding_model("alpha").unwrap().is_none());
    let model = configure(&mut upgraded, "alpha");
    assert_eq!(model.fingerprint(), FIRST);
    assert_eq!(model.dimension(), 3);
    assert_eq!(claim(&mut upgraded, &model, 10).text(), "synthetic note");
}

#[test]
fn ranking_is_private_bounded_deterministic_and_metadata_only() {
    let path = Database::new();
    let mut store = path.open();
    let alpha = configure(&mut store, "alpha");
    let beta = configure(&mut store, "beta");
    for key in ["bike", "rate", "transit"] {
        add_note(&mut store, "alpha", key);
    }
    add_note(&mut store, "beta", "foreign");
    assert_eq!(
        store
            .rank_memory_embeddings(&alpha, &[1.0, 0.0, 0.0], 16, || Ok(11))
            .unwrap()
            .index_state,
        MemoryIndexState::Indexing
    );
    for (expected, values) in [
        ("bike", [2.0, 0.0, 0.0]),
        ("rate", [8.0, 0.0, 0.0]),
        ("transit", [0.0, -1.0, 0.0]),
    ] {
        let lease = claim(&mut store, &alpha, 11);
        assert_eq!(lease.key(), expected);
        store
            .publish_memory_embedding(&lease, &values, || Ok(12))
            .unwrap();
    }
    let foreign = claim(&mut store, &beta, 11);
    store
        .publish_memory_embedding(&foreign, &[1.0, 0.0, 0.0], || Ok(12))
        .unwrap();
    let results = store
        .rank_memory_embeddings(&alpha, &[1.0, 0.0, 0.0], 2, || Ok(12))
        .unwrap();
    assert_eq!(
        serde_json::to_value(results).unwrap(),
        json!({"index_state":"ready","items":[
            {"key":"bike","updated_ms":10}, {"key":"rate","updated_ms":10}
        ]})
    );
    for vector in [
        &[1.0, 2.0][..],
        &[0.0, 0.0, 0.0],
        &[f32::INFINITY, 0.0, 0.0],
        &[f32::NAN, 0.0, 0.0],
    ] {
        assert!(matches!(
            store.rank_memory_embeddings(&alpha, vector, 2, || Ok(12)),
            Err(Error::Invalid(_))
        ));
    }
    for limit in [0, 17] {
        assert!(matches!(
            store.rank_memory_embeddings(&alpha, &[1.0, 0.0, 0.0], limit, || Ok(12)),
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        store.configure_memory_embeddings("alpha", FIRST, 1025, false),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn edit_expiry_delete_and_prune_fence_in_flight_work() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let mut store = path.open();
    let mut writer = path.open();
    let model = configure(&mut store, "alpha");
    add_note(&mut store, "alpha", "note");
    let old = claim(&mut store, &model, 11);
    writer
        .remember_with_retention(
            "alpha",
            "note",
            "edit".into(),
            Some(MemoryRetention::Until { expires_ms: 16 }),
            || Ok(12),
        )
        .unwrap();
    assert_eq!(
        store.publish_memory_embedding(&old, &[1.0, 0.0, 0.0], || Ok(12)),
        Err(Error::StaleLease)
    );
    let fresh = claim(&mut store, &model, 12);
    assert_eq!(fresh.text(), "edit");
    assert_eq!(
        store.publish_memory_embedding(&fresh, &[1.0, 0.0, 0.0], || Ok(16)),
        Err(Error::StaleLease)
    );
    assert!(
        store
            .rank_memory_embeddings(&model, &[1.0, 0.0, 0.0], 2, || Ok(16))
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(writer.prune_expired_memory(|| Ok(16)).unwrap(), 1);

    writer
        .remember("alpha", "note", "reinserted".into(), 17)
        .unwrap();
    let recreated = claim(&mut store, &model, 17);
    assert_eq!(
        store.publish_memory_embedding(&fresh, &[1.0, 0.0, 0.0], || Ok(17)),
        Err(Error::StaleLease)
    );
    store
        .publish_memory_embedding(&recreated, &[1.0, 0.0, 0.0], || Ok(17))
        .unwrap();
    writer
        .remember("alpha", "note", "replace after publication".into(), 18)
        .unwrap();
    let page = store
        .rank_memory_embeddings(&model, &[1.0, 0.0, 0.0], 2, || Ok(18))
        .unwrap();
    assert_eq!(page.index_state, MemoryIndexState::Indexing);
    assert!(page.items.is_empty());
    let deletion = claim(&mut store, &model, 18);
    writer
        .forget_with_clock("alpha", "note", || Ok(19))
        .unwrap();
    assert_eq!(
        store.fail_memory_embedding(&deletion, true, || Ok(20)),
        Err(Error::StaleLease)
    );
    let db = Connection::open(file).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM memory_embedding_jobs", [], |row| row
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        0
    );
}

#[test]
fn model_switch_rebuild_and_disable_invalidate_generations() {
    let path = Database::new();
    let mut store = path.open();
    let alpha = configure(&mut store, "alpha");
    add_note(&mut store, "alpha", "note");
    let lease = claim(&mut store, &alpha, 11);
    assert_eq!(configure(&mut store, "alpha"), alpha);
    assert!(
        store
            .claim_memory_embedding(&alpha, || Ok(11))
            .unwrap()
            .is_none()
    );
    let replaced = store
        .configure_memory_embeddings("alpha", SECOND, 3, false)
        .unwrap();
    let returned = configure(&mut store, "alpha");
    assert_ne!(alpha, returned);
    assert_ne!(replaced, returned);
    assert_eq!(
        store.publish_memory_embedding(&lease, &[1.0, 0.0, 0.0], || Ok(12)),
        Err(Error::StaleLease)
    );
    assert!(matches!(
        store.rank_memory_embeddings(&alpha, &[1.0, 0.0, 0.0], 2, || Ok(12)),
        Err(Error::Conflict(_))
    ));
    let rebuilt = store
        .configure_memory_embeddings("alpha", FIRST, 3, true)
        .unwrap();
    assert_ne!(returned, rebuilt);
    let removed = claim(&mut store, &rebuilt, 13);
    store.disable_memory_embeddings("alpha").unwrap();
    let reopened = configure(&mut store, "alpha");
    assert_ne!(rebuilt, reopened);
    assert_eq!(
        store.publish_memory_embedding(&removed, &[1.0, 0.0, 0.0], || Ok(14)),
        Err(Error::StaleLease)
    );
}

#[test]
fn independent_claims_deduplicate_and_recover_with_bounded_attempts() {
    let path = Database::new();
    let mut store = path.open();
    let alpha = configure(&mut store, "alpha");
    add_note(&mut store, "alpha", "note");
    let barrier = Barrier::new(2);
    let pick = || {
        let mut connection = path.open();
        barrier.wait();
        connection
            .claim_memory_embedding(&alpha, || Ok(11))
            .unwrap()
    };
    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(pick);
        let right = pick();
        (left.join().unwrap(), right)
    });
    assert_ne!(left.is_some(), right.is_some());
    let original = left.or(right).unwrap();
    drop(store);

    let mut restarted = path.open();
    assert!(
        restarted
            .claim_memory_embedding(&alpha, || Ok(30_010))
            .unwrap()
            .is_none()
    );
    let retry = claim(&mut restarted, &alpha, 30_011);
    assert_eq!(
        restarted.publish_memory_embedding(&original, &[1.0, 0.0, 0.0], || Ok(30_011)),
        Err(Error::StaleLease)
    );
    restarted
        .fail_memory_embedding(&retry, true, || Ok(30_012))
        .unwrap();
    assert!(
        restarted
            .claim_memory_embedding(&alpha, || Ok(32_011))
            .unwrap()
            .is_none()
    );
    let final_attempt = claim(&mut restarted, &alpha, 32_012);
    assert!(matches!(
        restarted.publish_memory_embedding(&final_attempt, &[1.0, 0.0], || Ok(32_012)),
        Err(Error::Invalid(_))
    ));
    restarted
        .fail_memory_embedding(&final_attempt, true, || Ok(32_013))
        .unwrap();
    assert!(
        restarted
            .claim_memory_embedding(&alpha, || Ok(99_999))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        restarted
            .rank_memory_embeddings(&alpha, &[1.0, 0.0, 0.0], 2, || Ok(99_999))
            .unwrap()
            .index_state,
        MemoryIndexState::Indexing
    );
    restarted
        .remember("alpha", "note", "fresh revision".into(), 100_000)
        .unwrap();
    let fresh = claim(&mut restarted, &alpha, 100_000);
    restarted
        .fail_memory_embedding(&fresh, false, || Ok(100_001))
        .unwrap();
    assert!(
        restarted
            .claim_memory_embedding(&alpha, || Ok(200_000))
            .unwrap()
            .is_none()
    );
    let db = Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let counters: (u32, bool) = db
        .query_row(
            "SELECT attempt,terminal FROM memory_embedding_jobs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(counters, (1, true));
}

#[test]
fn managed_backup_excludes_work_and_vectors_and_rebuilds_only_live_notes() {
    let path = Database::new();
    let file = path.0.join("ledger.sqlite");
    let copy = path.0.join("backup.sqlite");
    let mut store = path.open();
    let alpha = configure(&mut store, "alpha");
    store
        .remember_with_retention(
            "alpha",
            "expires",
            "time-limited".into(),
            Some(MemoryRetention::Until { expires_ms: 20 }),
            || Ok(10),
        )
        .unwrap();
    add_note(&mut store, "alpha", "live");
    let done = claim(&mut store, &alpha, 11);
    let distinct = [0.618_033_95_f32, 0.0, 0.786_151_4];
    store
        .publish_memory_embedding(&done, &distinct, || Ok(12))
        .unwrap();
    let pending = claim(&mut store, &alpha, 12);
    assert_eq!(pending.key(), "live");
    let before = store
        .rank_memory_embeddings(&alpha, &distinct, 2, || Ok(19))
        .unwrap();
    assert_eq!(before.items[0].key, "expires");
    let after = store
        .rank_memory_embeddings(&alpha, &distinct, 2, || Ok(20))
        .unwrap();
    assert_eq!(after.index_state, MemoryIndexState::Indexing);
    assert!(after.items.is_empty());
    let disk = Connection::open(&file).unwrap();
    let vector: Vec<u8> = disk
        .query_row(
            "SELECT embedding FROM memory_embedding_jobs WHERE key='expires'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    reddington::backup::create(&file, &copy).unwrap();
    let raw = std::fs::read(&copy).unwrap();
    assert!(
        !raw.windows(vector.len())
            .any(|candidate| candidate == vector)
    );
    assert_eq!(
        disk.query_row("SELECT count(*) FROM memory_embedding_jobs", [], |row| row
            .get::<_, u32>(
            0
        ))
        .unwrap(),
        2
    );
    let snapshot = Connection::open(&copy).unwrap();
    for table in ["memory_embedding_models", "memory_embedding_jobs"] {
        assert_eq!(
            snapshot
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, u32>(0))
                .unwrap(),
            0
        );
    }
    let mut restored = SqliteStore::open(&copy).unwrap();
    assert!(restored.memory_embedding_model("alpha").unwrap().is_none());
    let reopened = configure(&mut restored, "alpha");
    assert_ne!(alpha, reopened);
    assert_eq!(
        restored.publish_memory_embedding(&pending, &[1.0, 0.0, 0.0], || Ok(20)),
        Err(Error::StaleLease)
    );
    assert_eq!(claim(&mut restored, &reopened, 20).key(), "live");
    assert!(
        restored
            .claim_memory_embedding(&reopened, || Ok(20))
            .unwrap()
            .is_none()
    );
}
