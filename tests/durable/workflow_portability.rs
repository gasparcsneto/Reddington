use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_portability_schema};
use reddington::model::{Error, Publication, StartRun};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_portability::PublicationRef;
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Barrier};

fn reference(id: &str, revision: i64) -> PublicationRef {
    PublicationRef {
        id: id.into(),
        revision,
    }
}

fn pure(id: &str, value: i64) -> Value {
    json!({"schema_version":5,"id":id,"name":"Portable child","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"leaf","kind":"set","fields":{"value":value,"fraction":1.0,"integer":9007199254740993_u64,"zero":0}}
    ],"edges":[{"from":"start","from_port":"main","to":"leaf","to_port":"main"}]})
}

fn publish(store: &mut SqliteStore, document: Value, expected_revision: Option<i64>) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(document).unwrap(),
            expected_revision,
        })
        .unwrap();
}

fn graph(store: &mut SqliteStore) -> Vec<u8> {
    publish(store, pure("child", 314), None);
    publish(store, pure("child", 999), Some(1));
    publish(store, pure("unrelated", 1), None);
    publish(
        store,
        json!({"schema_version":7,"id":"parent","name":"Portable root","nodes":[
            {"id":"start","kind":"manual"},
            {"id":"first","kind":"call","workflow_id":"child","revision":1},
            {"id":"second","kind":"call","workflow_id":"child","revision":2}
        ],"edges":[
            {"from":"start","from_port":"main","to":"first","to_port":"main"},
            {"from":"start","from_port":"main","to":"second","to_port":"main"}
        ]}),
        None,
    );
    store
        .export_workflow_bundle(reference("parent", 1))
        .unwrap()
}

fn import(store: &mut SqliteStore, bytes: &[u8], namespace: &str) -> bool {
    let plan = store.preview_workflow_bundle(bytes, namespace).unwrap();
    store
        .import_workflow_bundle(bytes, namespace, &plan.confirmation)
        .unwrap()
        .reused
}

fn replacement(bundle: &mut Value, change: impl FnOnce(&str) -> String) {
    let entry = &mut bundle["documents"][0];
    let document = change(entry["json"].as_str().unwrap());
    entry["sha256"] = json!(format!("{:x}", Sha256::digest(document.as_bytes())));
    entry["json"] = json!(document);
}

#[test]
fn workflow_portability_rewrites_pins_and_preserves_json_number_tokens() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    assert_eq!(
        store
            .export_workflow_bundle(reference("parent", 1))
            .unwrap(),
        source
    );
    let mut bundle: Value = serde_json::from_slice(&source).unwrap();
    assert_eq!(bundle["documents"].as_array().unwrap().len(), 3);
    replacement(&mut bundle, |document| {
        document
            .replace(r#""fraction":1.0"#, r#""fraction":1e0"#)
            .replace(r#""zero":0"#, r#""zero":-0"#)
    });
    let bytes = serde_json::to_vec(&bundle).unwrap();
    let plan = store.preview_workflow_bundle(&bytes, "adopt").unwrap();
    assert_eq!(plan.root_id, "adopt-03");
    assert_eq!(plan.publications[0].source, reference("child", 1));
    assert_eq!(plan.publications[1].source, reference("child", 2));
    assert_eq!(plan.publications[0].target, reference("adopt-01", 1));
    assert_eq!(plan.publications[1].target, reference("adopt-02", 1));
    assert!(matches!(
        store.export_workflow_bundle(reference("adopt-03", 1)),
        Err(Error::NotFound)
    ));
    assert!(!import(&mut store, &bytes, "adopt"));

    let reexport = store
        .export_workflow_bundle(reference("adopt-03", 1))
        .unwrap();
    let exported: Value = serde_json::from_slice(&reexport).unwrap();
    let raw = exported["documents"][0]["json"].as_str().unwrap();
    for token in [
        r#""fraction":1e0"#,
        r#""integer":9007199254740993"#,
        r#""zero":-0"#,
    ] {
        assert!(raw.contains(token), "{token}: {raw}");
    }
    let run = store
        .submit(
            StartRun {
                workflow_id: "adopt-03".into(),
                revision: Some(1),
                input: Default::default(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap()
        .run_id;
    for _ in 0..16 {
        if !tick(&mut store, &PureExecutor, "portable-test", || 1).unwrap() {
            break;
        }
    }
    let run = store.run(run).unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(run.output["first"]["outputs"]["leaf"]["value"], 314);
    assert_eq!(run.output["second"]["outputs"]["leaf"]["value"], 999);
    drop(store);
    let mut store = database.open();
    publish(&mut store, pure("adopt-01", 42), Some(1));
    assert!(import(&mut store, &bytes, "adopt"));
    assert_eq!(
        store
            .export_workflow_bundle(reference("adopt-03", 1))
            .unwrap(),
        reexport
    );
}

#[test]
fn workflow_portability_rejects_changed_review_and_new_collision() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    let plan = store.preview_workflow_bundle(&source, "adopt").unwrap();
    let mut whitespace = source.clone();
    whitespace.push(b' ');
    for (bytes, namespace) in [(&whitespace, "adopt"), (&source, "other")] {
        assert!(matches!(
            store.import_workflow_bundle(bytes, namespace, &plan.confirmation),
            Err(Error::Conflict(_))
        ));
    }
    publish(&mut store, pure("adopt-02", 42), None);
    assert!(matches!(
        store.import_workflow_bundle(&source, "adopt", &plan.confirmation),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.export_workflow_bundle(reference("adopt-01", 1)),
        Err(Error::NotFound)
    ));
}

#[test]
fn workflow_portability_rejects_malformed_or_incomplete_bundles() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    let bundle: Value = serde_json::from_slice(&source).unwrap();
    let mut missing = bundle.clone();
    missing["documents"].as_array_mut().unwrap().remove(1);
    let mut checksum = bundle.clone();
    checksum["documents"][0]["sha256"] = json!("0".repeat(64));
    let mut duplicate = bundle.clone();
    replacement(&mut duplicate, |doc| {
        doc.replace(r#""value":314"#, r#""value":314,"value":999"#)
    });
    let mut unsupported = bundle;
    replacement(&mut unsupported, |doc| {
        doc.replace(r#""schema_version":5"#, r#""schema_version":2"#)
    });
    for invalid in [missing, checksum, duplicate, unsupported] {
        assert!(matches!(
            store.preview_workflow_bundle(&serde_json::to_vec(&invalid).unwrap(), "adopt"),
            Err(Error::Invalid(_))
        ));
    }
}

#[test]
fn workflow_portability_rolls_back_publications_if_receipt_cannot_commit() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    let plan = store.preview_workflow_bundle(&source, "adopt").unwrap();
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER fail_receipt BEFORE INSERT ON workflow_import_receipts
         BEGIN SELECT RAISE(ABORT,'fixture failure'); END;",
        )
        .unwrap();
    assert!(
        store
            .import_workflow_bundle(&source, "adopt", &plan.confirmation)
            .is_err()
    );
    let created: i64 = control
        .query_row(
            "SELECT count(*) FROM workflows WHERE id LIKE 'adopt-%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(created, 0);
    control.execute_batch("DROP TRIGGER fail_receipt;").unwrap();
    drop(store);
    assert!(!import(&mut database.open(), &source, "adopt"));
}

#[test]
fn workflow_portability_competing_confirmations_commit_only_once() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    let plan = store.preview_workflow_bundle(&source, "adopt").unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let mut competing_store = database.open();
    let other_source = source.clone();
    let other_confirmation = plan.confirmation.clone();
    let other_barrier = barrier.clone();
    let competing = std::thread::spawn(move || {
        other_barrier.wait();
        competing_store
            .import_workflow_bundle(&other_source, "adopt", &other_confirmation)
            .unwrap()
            .reused
    });
    barrier.wait();
    let reused = store
        .import_workflow_bundle(&source, "adopt", &plan.confirmation)
        .unwrap()
        .reused;
    assert_ne!(reused, competing.join().unwrap());
}

#[test]
fn workflow_portability_migrates_existing_publications_and_runs() {
    let database = Database::new();
    let mut store = database.open();
    let source = graph(&mut store);
    let run = store
        .submit(
            StartRun {
                workflow_id: "parent".into(),
                revision: Some(1),
                input: Default::default(),
                idempotency_key: None,
            },
            1,
        )
        .unwrap()
        .run_id;
    drop(store);
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_portability_schema(&control);
    control.pragma_update(None, "user_version", 26).unwrap();
    let mut store = database.open();
    let version: i64 = control
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!(store.run(run).unwrap().state, "queued");
    assert_eq!(
        store
            .export_workflow_bundle(reference("parent", 1))
            .unwrap(),
        source
    );
    assert!(!import(&mut store, &source, "adopt"));
}
