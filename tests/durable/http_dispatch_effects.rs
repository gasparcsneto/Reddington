use super::{Database, ExecutionQueue, Failure, Publication, StartRun, WorkflowStore, json};
use reddington::dispatch_receipts::{EffectAdmission::Dispatch, EffectOrigin, EffectOutcome};
use reddington::model::{Claim, Error, Payload};
use reddington::sqlite::SqliteStore;

fn claim_http(store: &mut SqliteStore, item_batch: bool) -> Claim {
    let mut workflow = json!({
        "schema_version": 32,
        "id": "http-fixture",
        "name": "HTTP fixture",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
            {"id":"http","kind":"http","on_error":"continue","retry":{"max_retries":1,"backoff_ms":10},
             "http":{"method":"POST","url":"http://127.0.0.1:1/fixture","allow_private_hosts":true,
                     "pagination":{"mode":"page_number","param":"page","max_pages":2}}}
        ],
        "edges":[{"from":"start","from_port":"main","to":"http","to_port":"main"}]
    });
    let input = if item_batch {
        workflow["item_mode"] = json!(true);
        let binding = workflow["nodes"][1]["http"].as_object_mut().unwrap();
        binding.remove("pagination");
        binding.insert("max_mutating_items".into(), json!(3));
        serde_json::from_value(json!({"items":[{}, {}, {}]})).unwrap()
    } else {
        Payload::new()
    };
    let workflow = serde_json::from_value(workflow).unwrap();
    store
        .publish(Publication {
            workflow,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    store
        .submit(
            StartRun {
                workflow_id: "http-fixture".into(),
                revision: None,
                idempotency_key: None,
                stop_after: None,
                input,
            },
            10,
        )
        .unwrap();
    let start = store.claim("worker", 10).unwrap().unwrap();
    store.finish(&start, &start.input, 11).unwrap();
    store.claim("worker", 12).unwrap().unwrap()
}

fn start_page(store: &mut SqliteStore, claim: &Claim, position: u32, now: i64) -> String {
    let Dispatch(id) = store
        .begin_dispatch(
            claim,
            EffectOrigin::Http {
                workspace: "default",
                position,
            },
            now,
        )
        .unwrap()
    else {
        panic!("the HTTP effect should be admitted")
    };
    id
}

#[test]
fn a_proven_unsent_first_request_can_retry() {
    let db = Database::new();
    let mut store = db.open();
    let first = claim_http(&mut store, false);
    let receipt = start_page(&mut store, &first, 1, 13);
    store
        .settle_dispatch(&first, &receipt, EffectOutcome::NotSent, 14)
        .unwrap();
    store.fail(&first, Failure::Transient, 15).unwrap();
    let second = store.claim("retry", 100).unwrap().unwrap();
    assert_eq!(second.attempt, 2);
    let outcome = start_page(&mut store, &second, 1, 101);
    assert_ne!(receipt, outcome);
    store
        .settle_dispatch(&second, &outcome, EffectOutcome::Acknowledged, 102)
        .unwrap();
    store.finish(&second, &Payload::new(), 103).unwrap();
    assert_eq!(store.run(second.run_id).unwrap().state, "succeeded");
}

#[test]
fn a_local_failure_on_page_two_cannot_repeat_an_acknowledged_page() {
    let db = Database::new();
    let mut store = db.open();
    let claim = claim_http(&mut store, false);
    let first = start_page(&mut store, &claim, 1, 13);
    store
        .settle_dispatch(&claim, &first, EffectOutcome::Acknowledged, 14)
        .unwrap();
    let second = start_page(&mut store, &claim, 2, 15);
    store
        .settle_dispatch(&claim, &second, EffectOutcome::NotSent, 16)
        .unwrap();
    store.fail(&claim, Failure::Transient, 17).unwrap();
    assert!(store.claim("retry", 100).unwrap().is_none());
    let view = store.run(claim.run_id).unwrap();
    assert_eq!(view.state, "dead_letter");
    assert!(view.steps.iter().any(|step| {
        step.failure
            .as_ref()
            .is_some_and(|failure| failure.ends_with(&first))
    }));
}

#[test]
fn a_request_prepared_in_the_previous_workspace_cannot_dispatch() {
    let db = Database::new();
    let mut store = db.open();
    let claim = claim_http(&mut store, false);
    let workspace = serde_json::from_value(json!({"id":"other","name":"Other"})).unwrap();
    store.create_studio_workspace(workspace, 13).unwrap();
    store
        .assign_workflow_workspace("http-fixture", "other")
        .unwrap();
    assert!(matches!(
        store.begin_dispatch(
            &claim,
            EffectOrigin::Http {
                workspace: "default",
                position: 1
            },
            14
        ),
        Err(reddington::model::Error::Forbidden)
    ));
    let connection = rusqlite::Connection::open(db.0.join("ledger.sqlite")).unwrap();
    let receipts: i64 = connection
        .query_row(
            "SELECT count(*) FROM workflow_dispatch_receipts",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(receipts, 0);
}

#[test]
fn cancelling_between_items_preserves_the_first_receipt_and_fences_the_second() {
    let db = Database::new();
    let mut store = db.open();
    let claim = claim_http(&mut store, true);
    let first = start_page(&mut store, &claim, 1, 13);
    store
        .settle_dispatch(&claim, &first, EffectOutcome::Acknowledged, 14)
        .unwrap();
    assert_eq!(store.cancel(claim.run_id, 15).unwrap().state, "cancelled");
    assert!(matches!(
        store.prepare_item_http(&claim, &Payload::new(), 16),
        Err(Error::StaleLease)
    ));
    assert!(matches!(
        store.begin_dispatch(
            &claim,
            EffectOrigin::Http {
                workspace: "default",
                position: 2
            },
            16,
        ),
        Err(Error::StaleLease)
    ));
    drop(store);
    let mut reopened = db.open();
    let page = reopened
        .dispatch_receipt_page(claim.run_id, "default", None, None)
        .unwrap();
    let rows = serde_json::to_value(page).unwrap();
    let receipts = rows["receipts"].as_array().unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0]["operation_id"], first);
    assert_eq!(receipts[0]["position"], 1);
    assert_eq!(receipts[0]["state"], "acknowledged");
    assert!(matches!(
        reopened.replay(claim.run_id, 17),
        Err(Error::Conflict(reason)) if reason.ends_with(&first)
    ));
    assert!(reopened.claim("retry", 18).unwrap().is_none());
}

#[test]
fn an_unfinished_item_batch_with_only_a_proven_unsent_receipt_can_replay() {
    let db = Database::new();
    let mut store = db.open();
    let claim = claim_http(&mut store, true);
    let first = start_page(&mut store, &claim, 1, 13);
    store
        .settle_dispatch(&claim, &first, EffectOutcome::NotSent, 14)
        .unwrap();
    store.cancel(claim.run_id, 15).unwrap();
    let replay = store.replay(claim.run_id, 16).unwrap();
    assert_ne!(replay.run_id, claim.run_id);
}
