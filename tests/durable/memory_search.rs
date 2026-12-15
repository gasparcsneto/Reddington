use super::Database;
use reddington::agent::MemoryRetention;
use reddington::model::Error;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::json;
use std::time::Instant;

#[test]
fn search_reopens_with_scoped_literal_matches_and_current_deadlines() {
    let database = Database::new();
    let mut store = database.open();
    let needle = "café %_ '";
    for (key, text, expires_ms) in [
        ("at-boundary", needle, 20),
        ("future", needle, 21),
        ("uppercase", "CAFÉ %_ '", 40),
        ("decomposed", "cafe\u{301} %_ '", 40),
    ] {
        store
            .remember_with_retention(
                "alpha",
                key,
                text.into(),
                Some(MemoryRetention::Until { expires_ms }),
                || Ok(10),
            )
            .unwrap();
    }
    store
        .remember("beta", "foreign", needle.into(), 10)
        .unwrap();
    drop(store);

    let store = database.open();
    let page = store
        .search_memory("alpha", needle, 10, None, || Ok(20))
        .unwrap();
    assert_eq!(
        serde_json::to_value(page).unwrap(),
        json!({
            "items":[{"key":"future","updated_ms":10,"expires_ms":21}],"next_after":null
        })
    );
    assert!(
        store
            .search_memory("alpha", needle, 10, None, || Ok(21))
            .unwrap()
            .items
            .is_empty()
    );
    assert!(
        store
            .search_memory("alpha", "' OR 1=1 --", 10, None, || Ok(20))
            .unwrap()
            .items
            .is_empty()
    );
    let neighbor = store
        .search_memory("beta", needle, 10, None, || Ok(20))
        .unwrap();
    assert_eq!(
        serde_json::to_value(neighbor).unwrap(),
        json!({
            "items":[{"key":"foreign","updated_ms":10}],"next_after":null
        })
    );
}

#[test]
fn search_pages_by_binary_key_after_cursor_removal() {
    let database = Database::new();
    let mut store = database.open();
    for key in ["a", "b", "_", "A"] {
        store.remember("alpha", key, "abc".into(), 10).unwrap();
    }
    for index in 0..28 {
        store
            .remember("alpha", &format!("z{index:02}"), "abc".into(), 10)
            .unwrap();
    }
    let first = store
        .search_memory("alpha", "abc", 16, None, || Ok(20))
        .unwrap();
    assert_eq!(first.items.len(), 16);
    assert_eq!(
        first
            .items
            .iter()
            .take(4)
            .map(|item| item.key.as_str())
            .collect::<Vec<_>>(),
        ["A", "_", "a", "b"]
    );
    let cursor = first.next_after.as_deref().unwrap();
    assert_eq!(cursor, "z11");
    store.forget_with_clock("alpha", cursor, || Ok(21)).unwrap();
    let second = store
        .search_memory("alpha", "abc", 16, Some(cursor), || Ok(22))
        .unwrap();
    assert_eq!(second.items.len(), 16);
    assert_eq!(second.items[0].key, "z12");
    assert_eq!(second.items[15].key, "z27");
    assert_eq!(second.next_after, None);
    let by_key = store
        .search_memory("alpha", "z27", 16, None, || Ok(22))
        .unwrap();
    assert_eq!(by_key.items.len(), 1);
    assert_eq!(by_key.items[0].key, "z27");
}

#[test]
fn search_validates_inputs_before_reading_clock() {
    let database = Database::new();
    let mut store = database.open();
    let accepted = "é".repeat(128);
    let rejected = "é".repeat(129);
    for (profile, query, limit, after) in [
        ("invalid profile", "x", 1, None),
        ("alpha", "x", 1, Some("")),
        ("alpha", "x", 1, Some("../x")),
        ("alpha", "x", 0, None),
        ("alpha", "x", 17, None),
        ("alpha", "", 1, None),
        ("alpha", "\x0b\x0c \n", 1, None),
        ("alpha", "x\0y", 1, None),
        ("alpha", rejected.as_str(), 1, None),
    ] {
        let result = store.search_memory(profile, query, limit, after, || {
            panic!("invalid search read clock")
        });
        assert!(matches!(result, Err(Error::Invalid(_))));
    }
    store
        .remember("alpha", "valid", accepted.clone(), 10)
        .unwrap();
    let page = store
        .search_memory("alpha", &accepted, 1, None, || Ok(20))
        .unwrap();
    assert_eq!(page.items[0].key, "valid");
    assert_eq!(page.next_after, None);
    assert_eq!(
        store.search_memory("alpha", "x", 1, None, || Err(Error::Forbidden)),
        Err(Error::Forbidden)
    );
}

#[test]
fn search_sees_committed_notes_during_an_independent_write() {
    let database = Database::new();
    let mut reader = database.open();
    reader
        .remember("alpha", "note", "before".into(), 10)
        .unwrap();
    let mut writer = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let transaction = writer
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    transaction.execute(
        "UPDATE profile_memory SET value='after',updated_ms=12,expires_ms=21 WHERE profile='alpha' AND key='note'",
        [],
    ).unwrap();
    let before = reader
        .search_memory("alpha", "before", 10, None, || Ok(20))
        .unwrap();
    assert_eq!(before.items[0].updated_ms, 10);
    assert_eq!(before.items[0].expires_ms, None);
    assert!(
        reader
            .search_memory("alpha", "after", 10, None, || Ok(20))
            .unwrap()
            .items
            .is_empty()
    );
    transaction.commit().unwrap();
    assert!(
        reader
            .search_memory("alpha", "before", 10, None, || Ok(20))
            .unwrap()
            .items
            .is_empty()
    );
    let after = reader
        .search_memory("alpha", "after", 10, None, || Ok(20))
        .unwrap();
    assert_eq!(after.items[0].updated_ms, 12);
    assert_eq!(after.items[0].expires_ms, Some(21));
}

#[test]
#[ignore = "opt-in timing probe for the SQLite memory store"]
fn search_store_latency() {
    const WARMUP: usize = 100;
    const SAMPLES: usize = 1_000;
    let database = Database::new();
    let mut store = database.open();
    for index in 0..32 {
        let suffix = if index == 31 { "match" } else { "other" };
        let value = format!("{}{suffix}", "a".repeat(4091));
        store
            .remember("alpha", &format!("note{index:02}"), value, 10)
            .unwrap();
    }
    for (term, expected) in [("absent", 0), ("match", 1)] {
        for _ in 0..WARMUP {
            assert_eq!(
                store
                    .search_memory("alpha", term, 10, None, || Ok(20))
                    .unwrap()
                    .items
                    .len(),
                expected
            );
        }
        let mut samples = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let started = Instant::now();
            let page = store
                .search_memory("alpha", term, 10, None, || Ok(20))
                .unwrap();
            samples.push(started.elapsed().as_nanos());
            assert_eq!(page.items.len(), expected);
        }
        samples.sort_unstable();
        println!(
            "{}",
            json!({
                "scenario": term,
                "sqlite": rusqlite::version(),
                "debug_assertions": cfg!(debug_assertions),
                "warmup": WARMUP,
                "samples": SAMPLES,
                "p50_ns": samples[SAMPLES * 50 / 100 - 1],
                "p95_ns": samples[SAMPLES * 95 / 100 - 1],
                "p99_ns": samples[SAMPLES * 99 / 100 - 1],
            })
        );
    }
}
