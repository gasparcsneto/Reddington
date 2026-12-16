use super::{Database, workflow};
use reddington::model::{Error, Publication, Workflow};
use reddington::ports::WorkflowStore;
use reddington::skills::SkillAccess;
use reddington::workflow_draft::SaveWorkflowDraft;
use reddington::workflow_revision_comparison::Selector;
use serde_json::json;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("operator");

fn seed(database: &Database, before: Workflow, after: Workflow) -> String {
    let id = before.id.clone();
    let mut store = database.open();
    store
        .publish(Publication {
            workflow: before,
            expected_revision: None,
        })
        .unwrap();
    store
        .save_workflow_draft(
            OPERATOR,
            SaveWorkflowDraft {
                expected_generation: None,
                base_revision: Some(1),
                workflow: after,
            },
            1,
        )
        .unwrap();
    id
}

fn select(workflow: &str) -> Selector<'_> {
    Selector {
        workflow,
        revision: 1,
        generation: 1,
        after: 0,
        limit: 20,
    }
}

#[test]
fn typed_fields_are_reported_without_leaking_values_and_pages_are_pinned() {
    let database = Database::new();
    let mut before = workflow(5);
    let fields = before.nodes[1].fields.as_mut().unwrap();
    fields.insert("number".into(), json!(1));
    fields.insert("note".into(), json!("synthetic private value"));
    let mut after = before.clone();
    after.name = "Changed synthetic workflow".into();
    let node = after.nodes[1].id.clone();
    after.nodes[1]
        .fields
        .as_mut()
        .unwrap()
        .insert("number".into(), json!(1.0));
    let id = seed(&database, before, after);
    let mut store = database.open();
    store
        .publish(Publication {
            workflow: workflow(99),
            expected_revision: Some(1),
        })
        .unwrap();
    drop(store);

    let store = database.open();
    let first = store
        .compare_workflow_draft(
            OPERATOR,
            Selector {
                limit: 1,
                ..select(&id)
            },
        )
        .unwrap();
    let first = serde_json::to_value(first).unwrap();
    assert_eq!(
        first["items"],
        json!([{"kind": "workflow_field", "field": "name"}])
    );
    assert_eq!(first["next_after"], 1);
    let second = store
        .compare_workflow_draft(
            OPERATOR,
            Selector {
                after: 1,
                limit: 1,
                ..select(&id)
            },
        )
        .unwrap();
    let second = serde_json::to_value(second).unwrap();
    assert_eq!(
        second["items"],
        json!([{"kind": "node_changed", "node": node, "fields": ["fields"]}])
    );
    assert_eq!(second["revision"], 1);
    assert_eq!(second["next_after"], serde_json::Value::Null);
    assert!(!second.to_string().contains("synthetic private value"));
}

#[test]
fn named_routes_remain_distinct_from_ports_and_duplicate_connections_are_counted() {
    let database = Database::new();
    let before = workflow(5);
    let mut after = before.clone();
    after.edges[0].to_port = Some("main".into());
    let mut renamed = before.edges[0].clone();
    renamed.from_route = Some("main".into());
    after.edges.push(renamed.clone());
    after.edges.push(renamed);
    let id = seed(&database, before, after);
    let comparison = database
        .open()
        .compare_workflow_draft(OPERATOR, select(&id))
        .unwrap();
    let result = serde_json::to_value(comparison).unwrap();
    assert_eq!(result["items"].as_array().unwrap().len(), 1);
    assert_eq!(result["items"][0]["edge"]["output_kind"], "route");
    assert_eq!(result["items"][0]["edge"]["output"], "main");
    assert_eq!(result["items"][0]["before_count"], 0);
    assert_eq!(result["items"][0]["after_count"], 2);
}

#[test]
fn generation_and_operator_scope_are_enforced_for_each_read() {
    let database = Database::new();
    let id = seed(&database, workflow(1), workflow(2));
    let mut store = database.open();
    assert!(matches!(
        store.compare_workflow_draft(SkillAccess::Profile("alpha"), select(&id)),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.compare_workflow_draft(
            OPERATOR,
            Selector {
                revision: 2,
                ..select(&id)
            }
        ),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.compare_workflow_draft(
            OPERATOR,
            Selector {
                limit: 51,
                ..select(&id)
            }
        ),
        Err(Error::Invalid(_))
    ));
    store
        .save_workflow_draft(
            OPERATOR,
            SaveWorkflowDraft {
                expected_generation: Some(1),
                base_revision: Some(1),
                workflow: workflow(3),
            },
            2,
        )
        .unwrap();
    assert!(matches!(
        store.compare_workflow_draft(
            OPERATOR,
            Selector {
                after: 1,
                ..select(&id)
            }
        ),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn an_ambiguous_draft_node_identity_is_rejected() {
    let database = Database::new();
    let mut after = workflow(5);
    after.nodes.push(after.nodes[1].clone());
    let id = seed(&database, workflow(5), after);
    assert!(matches!(
        database
            .open()
            .compare_workflow_draft(OPERATOR, select(&id)),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn a_draft_connection_with_two_source_selectors_is_rejected() {
    let database = Database::new();
    let mut after = workflow(5);
    after.edges[0].from_route = Some("main".into());
    after.edges[0].from_port = Some(reddington::workflow_conditions::Port::Main);
    let id = seed(&database, workflow(5), after);
    assert!(matches!(
        database
            .open()
            .compare_workflow_draft(OPERATOR, select(&id)),
        Err(Error::Invalid(_))
    ));
}
