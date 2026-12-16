use super::{Database, workflow};
use reddington::model::{Error, Publication};
use reddington::ports::WorkflowStore;
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::workflow_draft::SaveWorkflowDraft;
use std::sync::Barrier;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("operator");

fn draft(value: i64, generation: Option<i64>, base: Option<i64>) -> SaveWorkflowDraft {
    SaveWorkflowDraft {
        expected_generation: generation,
        base_revision: base,
        workflow: workflow(value),
    }
}

#[test]
fn unpublished_draft_is_private_and_missing_from_execution_catalogue() {
    let database = Database::new();
    let mut store = database.open();
    let request = draft(11, None, None);
    let id = request.workflow.id.clone();
    assert!(matches!(
        store.save_workflow_draft(SkillAccess::Profile("alpha"), request, 1),
        Err(Error::Forbidden)
    ));
    let mut incomplete = draft(11, None, None);
    incomplete.workflow.nodes.clear();
    incomplete.workflow.edges.clear();
    let saved = store.save_workflow_draft(OPERATOR, incomplete, 2).unwrap();
    assert_eq!(saved.generation, 1);
    assert_eq!(saved.actor, "operator");
    assert!(store.workflows().unwrap().is_empty());
    assert!(matches!(store.revision(&id, None), Err(Error::NotFound)));
    assert!(matches!(
        store.workflow_draft(SkillAccess::Profile("alpha"), &id),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.publish_workflow_draft(OPERATOR, &id, 1, None),
        Err(Error::Invalid(_))
    ));
    assert!(store.workflows().unwrap().is_empty());
}

#[test]
fn rebase_and_published_receipt_survive_restart() {
    let database = Database::new();
    let mut store = database.open();
    let id = workflow(11).id;
    store
        .publish(Publication {
            workflow: workflow(10),
            expected_revision: None,
        })
        .unwrap();
    store
        .save_workflow_draft(OPERATOR, draft(11, None, Some(1)), 2)
        .unwrap();
    store
        .publish(Publication {
            workflow: workflow(12),
            expected_revision: Some(1),
        })
        .unwrap();
    assert!(matches!(
        store.publish_workflow_draft(OPERATOR, &id, 1, Some(1)),
        Err(Error::Conflict(_))
    ));
    let rebased = store
        .save_workflow_draft(OPERATOR, draft(14, Some(1), Some(2)), 3)
        .unwrap();
    let published = store
        .publish_workflow_draft(OPERATOR, &id, 2, Some(2))
        .unwrap();
    assert_eq!(published.revision, 3);
    assert_eq!(published.workflow, rebased.workflow);
    store
        .publish(Publication {
            workflow: workflow(15),
            expected_revision: Some(3),
        })
        .unwrap();
    drop(store);
    let mut store = database.open();
    assert_eq!(store.workflow_draft(OPERATOR, &id).unwrap().generation, 2);
    assert_eq!(
        store
            .publish_workflow_draft(OPERATOR, &id, 2, Some(2))
            .unwrap()
            .revision,
        3
    );
    assert_eq!(store.revision(&id, Some(1)).unwrap().workflow, workflow(10));
    assert_eq!(store.revision(&id, None).unwrap().workflow, workflow(15));
}

#[test]
fn competing_direct_and_draft_publications_use_one_revision() {
    let database = Database::new();
    let mut store = database.open();
    let id = workflow(11).id;
    store
        .save_workflow_draft(OPERATOR, draft(11, None, None), 1)
        .unwrap();
    let barrier = Barrier::new(2);
    let outcomes = std::thread::scope(|threads| {
        let via_draft = threads.spawn(|| {
            let mut store = database.open();
            barrier.wait();
            store.publish_workflow_draft(OPERATOR, &id, 1, None)
        });
        let legacy = threads.spawn(|| {
            let mut store = database.open();
            barrier.wait();
            store.publish(Publication {
                workflow: workflow(12),
                expected_revision: None,
            })
        });
        [via_draft.join().unwrap(), legacy.join().unwrap()]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(Error::Conflict(_))))
            .count(),
        1
    );
    assert_eq!(store.revision(&id, None).unwrap().revision, 1);
}

#[test]
fn upgrades_schema_32_without_rewriting_publications() {
    let database = Database::new();
    let path = database.0.join("ledger.sqlite");
    let mut store = database.open();
    let original = store
        .publish(Publication {
            workflow: workflow(11),
            expected_revision: None,
        })
        .unwrap();
    drop(store);
    let sql = rusqlite::Connection::open(&path).unwrap();
    super::remove_workflow_draft_schema(&sql);
    sql.execute_batch("PRAGMA user_version=32").unwrap();
    drop(sql);

    let mut store = SqliteStore::open(&path).unwrap();
    assert_eq!(
        store
            .revision(&original.workflow.id, None)
            .unwrap()
            .workflow,
        original.workflow
    );
    let record = store
        .save_workflow_draft(OPERATOR, draft(12, None, Some(1)), 1)
        .unwrap();
    assert_eq!(record.generation, 1);
    assert_eq!(record.base_revision, Some(1));
}

#[test]
fn publication_rolls_back_if_receipt_write_fails() {
    let database = Database::new();
    let mut store = database.open();
    let id = workflow(11).id;
    store
        .save_workflow_draft(OPERATOR, draft(11, None, None), 1)
        .unwrap();
    let sql = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    sql.execute_batch(
        "CREATE TRIGGER fail_receipt BEFORE INSERT ON workflow_draft_publications
         BEGIN SELECT RAISE(ABORT, 'fixture abort'); END;",
    )
    .unwrap();
    assert!(matches!(
        store.publish_workflow_draft(OPERATOR, &id, 1, None),
        Err(Error::Storage(_))
    ));
    assert!(matches!(store.revision(&id, None), Err(Error::NotFound)));
    assert_eq!(store.workflow_draft(OPERATOR, &id).unwrap().generation, 1);

    sql.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    assert_eq!(
        store
            .publish_workflow_draft(OPERATOR, &id, 1, None)
            .unwrap()
            .revision,
        1
    );
}

#[test]
fn competing_saves_can_advance_the_draft_generation_once() {
    let database = Database::new();
    let mut store = database.open();
    let id = workflow(11).id;
    store
        .save_workflow_draft(OPERATOR, draft(11, None, None), 1)
        .unwrap();
    let barrier = Barrier::new(2);
    let outcomes = std::thread::scope(|threads| {
        let save = |value| {
            let mut writer = database.open();
            barrier.wait();
            writer.save_workflow_draft(OPERATOR, draft(value, Some(1), None), value)
        };
        let left = threads.spawn(move || save(12));
        let right = threads.spawn(move || save(13));
        [left.join().unwrap(), right.join().unwrap()]
    });
    assert_eq!(outcomes.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|result| matches!(result, Err(Error::Conflict(_))))
            .count(),
        1
    );
    assert_eq!(store.workflow_draft(OPERATOR, &id).unwrap().generation, 2);
}
