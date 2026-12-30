use super::{
    Database, Error, ExecutionQueue, Publication, StartRun, Workflow, WorkflowStore, json,
};
use reddington::dispatch_receipts::EffectAdmission::{Dispatch, Reconcile};
use reddington::dispatch_receipts::{EffectOrigin, target_ref};
use reddington::model::Claim;
use reddington::model::Payload;
use reddington::model_providers::{Classification, Locality, ProviderDraft, ProviderKind};
use reddington::sqlite::SqliteStore;

fn origin(workspace: &str, position: u32) -> EffectOrigin<'_> {
    EffectOrigin::Agent {
        workspace,
        agent: "pilot",
        position,
        connector: "counter",
        tool: "example.increment",
    }
}

fn lease(store: &mut SqliteStore) -> Claim {
    store
        .create_model_provider(
            ProviderDraft {
                id: "fixture".into(),
                name: "Local fixture".into(),
                kind: ProviderKind::OpenaiCompatible,
                classification: Classification::Standard,
                locality: Locality::Local,
                model_id: "fixture".into(),
                base_url: Some("http://127.0.0.1:1/v1".into()),
                context_window: Some(8192),
                api_key_env: None,
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            1,
        )
        .unwrap();
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 32,
        "id": "pilot",
        "name": "MCP pilot",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
            {"id":"worker","kind":"agent","on_error":"continue","agent":{
                "provider_id":"fixture","harness":"openai_compatible","prompt":"Count once.","allowed_tools":["mcp_call"]
            }}
        ],
        "edges":[{"from":"start","from_port":"main","to":"worker","to_port":"main"}]
    }))
    .unwrap();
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
                workflow_id: "pilot".into(),
                revision: None,
                idempotency_key: None,
                stop_after: None,
                input: Payload::new(),
            },
            10,
        )
        .unwrap();
    let start = store.claim("original", 10).unwrap().unwrap();
    assert_eq!(start.node.id, "start");
    store.finish(&start, &Payload::new(), 11).unwrap();
    let claim = store.claim("original", 12).unwrap().unwrap();
    assert_eq!(claim.node.id, "worker");
    claim
}

#[test]
fn agent_mcp_effect_has_one_dispatch_and_survives_restart_and_lease_replacement() {
    let database = Database::new();
    let mut worker = database.open();
    let original = lease(&mut worker);
    assert!(matches!(
        worker.begin_dispatch(&original, origin("another", 1), 13),
        Err(Error::Forbidden)
    ));
    let mut second = database.open();
    let (first, other) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            worker
                .begin_dispatch(&original, origin("default", 1), 13)
                .unwrap()
        });
        let b = scope.spawn(|| {
            second
                .begin_dispatch(&original, origin("default", 1), 13)
                .unwrap()
        });
        (a.join().unwrap(), b.join().unwrap())
    });
    let effect = match (first, other) {
        (Dispatch(a), Reconcile(b)) | (Reconcile(b), Dispatch(a)) if a == b => a,
        result => panic!("one dispatch and one fence expected, got {result:?}"),
    };
    drop(worker);
    drop(second);

    let mut resumed = database.open();
    let now = original.deadline_ms;
    let replacement = resumed.claim("replacement", now).unwrap().unwrap();
    assert_eq!(replacement.run_id, original.run_id);
    assert!(replacement.epoch > original.epoch);
    assert!(matches!(
        resumed.begin_dispatch(&original, origin("default", 2), now),
        Err(Error::StaleLease)
    ));
    assert_eq!(
        resumed
            .begin_dispatch(&replacement, origin("default", 2), now)
            .unwrap(),
        Reconcile(effect.clone())
    );
    let public = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let receipt: (String, i64, String, String, String, String) = public
        .query_row(
            "SELECT workspace_id, revision, agent_id, state, connector_ref, tool_ref
         FROM mcp_effect_receipts WHERE operation_id=?1",
            [&effect],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        receipt,
        (
            "default".into(),
            1,
            "pilot".into(),
            "indeterminate".into(),
            "counter".into(),
            "example.increment".into()
        )
    );
    assert!(
        resumed
            .settle_mcp_effect(&replacement, &effect, true, now)
            .is_err()
    );
    resumed
        .settle_mcp_effect(&original, &effect, true, now)
        .unwrap();
    assert_eq!(
        resumed
            .begin_dispatch(&replacement, origin("default", 3), now)
            .unwrap(),
        Reconcile(effect.clone())
    );
    assert_eq!(
        resumed.dispatch_to_reconcile(&replacement, now).unwrap(),
        Some(effect.clone())
    );
    // Storage refuses an apparent success even if a caller skips the worker preflight.
    resumed.finish(&replacement, &Payload::new(), now).unwrap();
    assert_reconciliation(&resumed, &replacement, &effect);
}

#[test]
fn agent_mcp_effect_blocks_followup_on_an_indeterminate_result_in_the_same_attempt() {
    let database = Database::new();
    let mut store = database.open();
    let claim = lease(&mut store);
    let Dispatch(one) = store
        .begin_dispatch(&claim, origin("default", 1), 13)
        .unwrap()
    else {
        panic!("first dispatch should be admitted");
    };
    store.settle_mcp_effect(&claim, &one, true, 14).unwrap();
    let Dispatch(two) = store
        .begin_dispatch(&claim, origin("default", 2), 15)
        .unwrap()
    else {
        panic!("a new position after an acknowledgment should be admitted");
    };
    assert_ne!(one, two);
    store.settle_mcp_effect(&claim, &two, false, 16).unwrap();
    assert_eq!(
        store
            .begin_dispatch(&claim, origin("default", 3), 17)
            .unwrap(),
        Reconcile(two.clone())
    );
    store
        .fail(&claim, reddington::ports::Failure::Transient, 18)
        .unwrap();
    assert_reconciliation(&store, &claim, &two);
}

fn assert_reconciliation(store: &SqliteStore, claim: &Claim, operation: &str) {
    let run = store.run(claim.run_id).unwrap();
    assert_eq!(run.state.as_str(), "dead_letter");
    let failed = run
        .steps
        .iter()
        .find(|step| step.node_id == claim.node.id)
        .unwrap();
    let reason = failed.failure.as_deref().unwrap();
    assert!(reason.starts_with("stopped: operator reconciliation required"));
    assert!(reason.ends_with(operation));
}

#[test]
fn pilot_receipts_upgrade_without_inventing_historical_targets() {
    let database = Database::new();
    let mut store = database.open();
    let claim = lease(&mut store);
    let Dispatch(operation) = store
        .begin_dispatch(&claim, origin("default", 1), 13)
        .unwrap()
    else {
        panic!("the initial MCP effect must dispatch")
    };
    drop(store);
    let raw = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.execute_batch(
        "DROP VIEW mcp_effect_receipts;
         CREATE TABLE mcp_effect_receipts AS
           SELECT operation_id,run_id,node_id,workflow_id,workspace_id,revision,agent_id,
                  epoch,attempt,position,tool,state,started_ms,settled_ms
           FROM workflow_dispatch_receipts;
         DROP TABLE workflow_dispatch_receipts;",
    )
    .unwrap();
    let upgraded = database.open();
    assert_eq!(
        upgraded.dispatch_to_reconcile(&claim, 14).unwrap(),
        Some(operation)
    );
    let target: (Option<String>, Option<String>) = raw
        .query_row(
            "SELECT connector_ref, tool_ref FROM mcp_effect_receipts",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(target, (None, None));
    assert_eq!(target_ref("example.increment"), "example.increment");
    let opaque = target_ref("https://peer.invalid/unsafe tool name");
    assert!(opaque.starts_with("sha256:") && opaque.len() == 71);
}
