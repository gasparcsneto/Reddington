use super::Database;
use reddington::studio_audit::{AuditDraft, AuditQuery, events_to_csv};
use rusqlite::Connection;
use serde_json::json;

fn draft(id: &'static str) -> AuditDraft<'static> {
    AuditDraft {
        workspace_id: "default",
        entity_type: "workflow",
        entity_id: id,
        entity_name: "Flow",
        action: "update",
        summary: "Edited the flow",
        metadata: json!({}),
    }
}

#[test]
fn audit_events_name_the_actor_and_can_be_filtered_by_it() {
    let database = Database::new();
    let mut store = database.open();
    let background = store.record_audit(draft("flow-a"), 10).unwrap();
    assert_eq!(
        (background.actor.as_str(), background.actor_role.as_str()),
        ("system", "system")
    );

    store.set_audit_actor(Some(("ana".into(), "editor".into())));
    let edited = store.record_audit(draft("flow-b"), 20).unwrap();
    assert_eq!(
        (edited.actor.as_str(), edited.actor_role.as_str()),
        ("ana", "editor")
    );
    // An actor that is not a plain id is dropped rather than stored.
    store.set_audit_actor(Some(("ana; DROP".into(), "editor".into())));
    assert_eq!(
        store.record_audit(draft("flow-c"), 30).unwrap().actor,
        "system"
    );
    store.set_audit_actor(None);

    let by_ana = store
        .list_audit_events(&AuditQuery {
            actor: Some("ana".into()),
            ..AuditQuery::default()
        })
        .unwrap();
    assert_eq!(by_ana.len(), 1);
    assert_eq!(by_ana[0].entity_id, "flow-b");
    let searched = store
        .list_audit_events(&AuditQuery {
            q: Some("ANA".into()),
            ..AuditQuery::default()
        })
        .unwrap();
    assert_eq!(searched.len(), 1, "free-text search covers the actor");
    let csv = events_to_csv(&by_ana);
    assert!(csv.starts_with("id,workspace_id,entity_type,entity_id,entity_name,action,summary,created_at,actor,actor_role\n"));
    assert!(csv.trim_end().ends_with(",ana,editor"), "{csv}");
}

#[test]
fn events_from_before_roles_existed_belong_to_the_local_operator() {
    let database = Database::new();
    let file = database.0.join("ledger.sqlite");
    {
        let mut store = database.open();
        store.record_audit(draft("legacy"), 10).unwrap();
    }
    {
        // Put the table back in its version-56 shape.
        let db = Connection::open(&file).unwrap();
        db.execute_batch(
            "DROP INDEX audit_events_actor;
             ALTER TABLE audit_events DROP COLUMN actor;
             ALTER TABLE audit_events DROP COLUMN actor_role;
             PRAGMA user_version=56;",
        )
        .unwrap();
    }
    let store = database.open();
    let events = store.list_audit_events(&AuditQuery::default()).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].actor.as_str(), events[0].actor_role.as_str()),
        ("local-operator", "owner")
    );
    drop(store);
    // Opening again changes nothing.
    let store = database.open();
    assert_eq!(
        store
            .list_audit_events(&AuditQuery::default())
            .unwrap()
            .len(),
        1
    );
    let version: i64 = Connection::open(&file)
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
}
