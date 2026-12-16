use super::{Database, admission, publish, workflow};
use reddington::model::{Error, Publication, Workflow};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::workflow_draft::RestoreWorkflowDraft;
use std::sync::Barrier;

const ACTOR: SkillAccess<'static> = SkillAccess::Operator("operator");
const MCP_FIXTURE: &str = "350811c5637e3e11fe34efc431e75e77c53c7dbea47f0125ebea3c5934a00b2b";

fn request(key: &str) -> RestoreWorkflowDraft {
    RestoreWorkflowDraft {
        request_key: key.into(),
        source_revision: 1,
        expected_revision: 2,
        expected_generation: None,
    }
}

fn seed(store: &mut SqliteStore) {
    publish(store, 10, None);
    publish(store, 20, Some(1));
}

#[test]
fn historic_content_becomes_a_draft_without_changing_active_runs() {
    let db = Database::new();
    let mut store = db.open();
    seed(&mut store);
    let active = store.submit(admission(None), 1).unwrap();
    let restored = store
        .restore_workflow_draft(ACTOR, "demo", request("copy"), 2)
        .unwrap();
    assert_eq!(
        (
            restored.source_revision,
            restored.base_revision,
            restored.generation
        ),
        (1, 2, 1)
    );
    assert_eq!(
        store.workflow_draft(ACTOR, "demo").unwrap().workflow,
        workflow(10)
    );
    assert_eq!(store.revision("demo", None).unwrap().workflow, workflow(20));
    assert_eq!(store.run(active.run_id).unwrap().revision, 2);
    assert_eq!(store.submit(admission(None), 3).unwrap().revision, 2);
}

#[test]
fn an_exact_retry_after_restart_returns_the_old_receipt_without_replacing_new_work() {
    let db = Database::new();
    let mut store = db.open();
    seed(&mut store);
    let first = store
        .restore_workflow_draft(ACTOR, "demo", request("first"), 1)
        .unwrap();
    let second = RestoreWorkflowDraft {
        source_revision: 2,
        expected_generation: Some(1),
        ..request("second")
    };
    store
        .restore_workflow_draft(ACTOR, "demo", second, 2)
        .unwrap();
    publish(&mut store, 30, Some(2));
    drop(store);
    let mut store = db.open();

    assert_eq!(
        store
            .restore_workflow_draft(ACTOR, "demo", request("first"), 3)
            .unwrap(),
        first
    );
    assert!(matches!(
        store.restore_workflow_draft(
            SkillAccess::Operator("another"),
            "demo",
            request("first"),
            4
        ),
        Err(Error::Conflict(_))
    ));
    let changed = RestoreWorkflowDraft {
        source_revision: 2,
        ..request("first")
    };
    assert!(matches!(
        store.restore_workflow_draft(ACTOR, "demo", changed, 5),
        Err(Error::Conflict(_))
    ));
    let draft = store.workflow_draft(ACTOR, "demo").unwrap();
    assert_eq!(draft.generation, 2);
    assert_eq!(draft.workflow, workflow(20));
    assert_eq!(store.revision("demo", None).unwrap().revision, 3);
}

#[test]
fn stale_confirmation_and_nonoperator_cannot_restore() {
    let db = Database::new();
    let mut store = db.open();
    seed(&mut store);
    assert!(matches!(
        store.restore_workflow_draft(SkillAccess::Profile("alpha"), "demo", request("denied"), 1),
        Err(Error::Forbidden)
    ));
    let stale = RestoreWorkflowDraft {
        expected_revision: 1,
        ..request("stale")
    };
    assert!(matches!(
        store.restore_workflow_draft(ACTOR, "demo", stale, 2),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.workflow_draft(ACTOR, "demo"),
        Err(Error::NotFound)
    ));
}

#[test]
fn a_protected_origin_or_active_publication_cannot_be_restored_as_a_manual_draft() {
    let db = Database::new();
    let mut store = db.open();
    let protected: Workflow =
        serde_json::from_str(include_str!("../fixtures/workflow-mcp-v2.json")).unwrap();
    let mut manual = workflow(10);
    manual.id.clone_from(&protected.id);
    store
        .publish(Publication {
            workflow: manual.clone(),
            expected_revision: None,
        })
        .unwrap();
    store
        .publish_mcp(
            Publication {
                workflow: protected.clone(),
                expected_revision: Some(1),
            },
            MCP_FIXTURE,
        )
        .unwrap();
    assert!(matches!(
        store.restore_workflow_draft(ACTOR, &protected.id, request("protected-live"), 1),
        Err(Error::Forbidden)
    ));
    store
        .publish(Publication {
            workflow: manual,
            expected_revision: Some(2),
        })
        .unwrap();
    let historical = RestoreWorkflowDraft {
        source_revision: 2,
        expected_revision: 3,
        ..request("protected-source")
    };
    assert!(matches!(
        store.restore_workflow_draft(ACTOR, &protected.id, historical, 2),
        Err(Error::Forbidden)
    ));
}

#[test]
fn concurrent_confirmations_admit_one_generation() {
    let db = Database::new();
    seed(&mut db.open());
    let barrier = Barrier::new(2);
    let results = std::thread::scope(|threads| {
        let restore = |key| {
            let mut store = db.open();
            barrier.wait();
            store.restore_workflow_draft(ACTOR, "demo", request(key), 1)
        };
        let left = threads.spawn(move || restore("left"));
        let right = threads.spawn(move || restore("right"));
        [left.join().unwrap(), right.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|value| value.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|value| matches!(value, Err(Error::Conflict(_))))
            .count(),
        1
    );
    assert_eq!(
        db.open().workflow_draft(ACTOR, "demo").unwrap().generation,
        1
    );
}

#[test]
fn failure_recording_the_receipt_rolls_back_the_copy() {
    let db = Database::new();
    let mut store = db.open();
    seed(&mut store);
    let sql = rusqlite::Connection::open(db.0.join("ledger.sqlite")).unwrap();
    sql.execute_batch(
        "CREATE TRIGGER fail_restore BEFORE INSERT ON workflow_draft_restorations
                       BEGIN SELECT RAISE(ABORT, 'fixture abort'); END;",
    )
    .unwrap();
    assert!(matches!(
        store.restore_workflow_draft(ACTOR, "demo", request("atomic"), 1),
        Err(Error::Storage(_))
    ));
    assert!(matches!(
        store.workflow_draft(ACTOR, "demo"),
        Err(Error::NotFound)
    ));
    sql.execute_batch("DROP TRIGGER fail_restore").unwrap();
    assert_eq!(
        store
            .restore_workflow_draft(ACTOR, "demo", request("atomic"), 2)
            .unwrap()
            .generation,
        1
    );
}

#[test]
fn migration_from_33_preserves_rows_needed_for_restore() {
    let db = Database::new();
    let path = db.0.join("ledger.sqlite");
    let mut store = db.open();
    seed(&mut store);
    drop(store);
    let sql = rusqlite::Connection::open(&path).unwrap();
    super::remove_workflow_draft_restore_schema(&sql);
    sql.execute_batch("PRAGMA user_version=33;").unwrap();
    drop(sql);
    let mut migrated = SqliteStore::open(&path).unwrap();
    assert_eq!(migrated.revision("demo", None).unwrap().revision, 2);
    assert_eq!(
        migrated
            .restore_workflow_draft(ACTOR, "demo", request("migrated"), 3)
            .unwrap()
            .generation,
        1
    );
}
