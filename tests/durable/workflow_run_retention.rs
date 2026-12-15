use super::{CURRENT_SCHEMA_VERSION, Database, remove_workflow_retention_schema};
use reddington::agent::{DeterministicProvider, TurnRequest};
use reddington::effects::{EffectRequest, Grant, Policy, TOOL};
use reddington::model::{Error, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_run_retention::RetentionPage;
use rusqlite::Connection;
use serde_json::json;
use std::sync::Barrier;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("operator");

fn setup(store: &mut SqliteStore) {
    let doc = json!({"schema_version":6,"id":"retained","name":"Retention fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"wait","kind":"wait","wait_ms":1},
        {"id":"batch","kind":"batch","item_path":["items"],"batch_size":1}
    ],"edges":[
        {"from":"start","from_port":"main","to":"wait","to_port":"main"},
        {"from":"wait","from_port":"main","to":"batch","to_port":"main"}
    ]});
    store
        .publish(Publication {
            workflow: serde_json::from_value(doc).unwrap(),
            expected_revision: None,
        })
        .unwrap();
}

fn submit(store: &mut SqliteStore, key: Option<&str>) -> i64 {
    store
        .submit(
            StartRun {
                workflow_id: "retained".into(),
                revision: Some(1),
                idempotency_key: key.map(str::to_owned),
                input: json!({"items":[1,2],"message":"fixture data"})
                    .as_object()
                    .unwrap()
                    .clone(),
            },
            1,
        )
        .unwrap()
        .run_id
}

fn completed(store: &mut SqliteStore, key: Option<&str>) -> i64 {
    let id = submit(store, key);
    for now in 2..25 {
        tick(store, &PureExecutor, "retention-test", || now).unwrap();
        if store.run(id).unwrap().state == "succeeded" {
            return id;
        }
    }
    panic!("retention test fixture did not settle");
}

fn configured(store: &mut SqliteStore) {
    store
        .configure_run_retention(OPERATOR, "retained", 0, Some(5))
        .unwrap();
}

fn preview(store: &SqliteStore) -> RetentionPage {
    store
        .preview_run_retention(OPERATOR, "retained", None, 100)
        .unwrap()
}

#[test]
fn workflow_run_retention_preserves_ids_high_water_and_backup() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    assert!(matches!(
        store.preview_run_retention(OPERATOR, "retained", None, 100),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        store.configure_run_retention(SkillAccess::Profile("alpha"), "retained", 0, Some(5)),
        Err(Error::Forbidden)
    ));
    configured(&mut store);
    let view = store.run(run).unwrap();
    let boundary = view.finished_ms.unwrap() + 5;
    assert!(
        store
            .preview_run_retention(OPERATOR, "retained", None, boundary)
            .unwrap()
            .plan
            .candidates
            .is_empty()
    );
    let page = preview(&store);
    assert_eq!(page.plan.candidates[0].run_id, run);
    let high_water = store.events(run, 0, 200).unwrap().last().unwrap().sequence;
    let result = store
        .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100)
        .unwrap();
    assert_eq!(result.run_ids, [run]);
    assert!(!result.reused);
    assert!(matches!(store.run(run), Err(Error::Gone)));
    assert!(matches!(store.replay(run, 101), Err(Error::Gone)));
    assert!(matches!(store.events(run, 0, 20), Err(Error::Gone)));
    let summary = &store.runs("retained", i64::MAX).unwrap()[0];
    assert_eq!((summary.id, summary.expired_ms), (run, Some(100)));
    let next = submit(&mut store, None);
    assert!(next > run);
    assert!(store.events(next, high_water, 20).unwrap()[0].sequence > high_water);
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    for table in [
        "steps",
        "workflow_inputs",
        "workflow_wait_timers",
        "workflow_batches",
        "workflow_batch_slices",
    ] {
        let rows: i64 = db
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE run_id=?1"),
                [run],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    let compacted: (String, i64) = db.query_row(
        "SELECT input,(SELECT count(*) FROM events WHERE run_id=?1 AND kind='retention.applied') FROM runs WHERE id=?1",
        [run], |row| Ok((row.get(0)?,row.get(1)?)),
    ).unwrap();
    assert_eq!(compacted, ("{}".into(), 1));
    let path = database.0.join("retention-backup.sqlite");
    assert_eq!(
        reddington::backup::create(&database.0.join("ledger.sqlite"), &path)
            .unwrap()
            .schema_version,
        CURRENT_SCHEMA_VERSION
    );
    let restored = SqliteStore::open(path).unwrap();
    assert!(matches!(restored.run(run), Err(Error::Gone)));
    assert_eq!(restored.run(next).unwrap().revision, 1);
}

fn effect_for(
    store: &mut SqliteStore,
    run: i64,
) -> reddington::model::Result<reddington::effects::Effect> {
    let control = Policy {
        socket: "/tmp/unused-retention-fixture.sock".into(),
        replay_safe: true,
        grants: vec![Grant {
            profile: "alpha".into(),
            workflow: "retained".into(),
            revision: 1,
            tool: TOOL.into(),
            compensate: false,
        }],
    };
    let turn = store
        .agent_turn(
            "alpha",
            "session",
            TurnRequest {
                request_key: "reservation".into(),
                input: "Test retention".into(),
                recall_key: None,
                tool: None,
                skill: None,
            },
            &DeterministicProvider,
            50,
        )
        .unwrap();
    store.request_effect(
        EffectRequest {
            run_id: run,
            turn_id: turn.id,
            request_key: "effect".into(),
            reservation: "sample".into(),
            compensate_of: None,
        },
        &control,
        50,
        "operator",
    )
}

#[test]
fn workflow_run_retention_revalidates_bindings_and_rejects_stale_review() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let removable = completed(&mut store, None);
    let attach_effect = completed(&mut store, None);
    let keyed = completed(&mut store, Some("dedup"));
    configured(&mut store);
    let old = preview(&store);
    assert_eq!(old.protected, 1);
    store
        .configure_run_retention(OPERATOR, "retained", 1, Some(5))
        .unwrap();
    assert!(matches!(
        store.apply_run_retention(OPERATOR, &old.plan, &old.confirmation, 100),
        Err(Error::Conflict(_))
    ));
    let reviewed = preview(&store);
    let effect = effect_for(&mut store, attach_effect).unwrap();
    assert_eq!(effect.run_id, attach_effect);
    assert!(matches!(
        store.apply_run_retention(OPERATOR, &reviewed.plan, &reviewed.confirmation, 100),
        Err(Error::Conflict(_))
    ));
    assert_eq!(store.run(removable).unwrap().state, "succeeded");
    let new = preview(&store);
    assert_eq!(new.protected, 2);
    assert_eq!(
        store
            .apply_run_retention(OPERATOR, &new.plan, &new.confirmation, 100)
            .unwrap()
            .run_ids,
        [removable]
    );
    assert!(matches!(
        effect_for(&mut store, removable),
        Err(Error::Gone)
    ));
    assert_eq!(submit(&mut store, Some("dedup")), keyed);
    assert_eq!(store.effect(effect.id).unwrap().run_id, attach_effect);
}

#[test]
fn workflow_run_retention_rolls_back_and_reuses_receipt_after_reopen() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let page = preview(&store);
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_retention_receipt BEFORE INSERT ON workflow_run_retention_receipts
                      BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    )
    .unwrap();
    assert!(
        store
            .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100)
            .is_err()
    );
    assert_eq!(store.run(run).unwrap().input["message"], "fixture data");
    db.execute_batch("DROP TRIGGER fail_retention_receipt;")
        .unwrap();
    assert!(
        !store
            .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100)
            .unwrap()
            .reused
    );
    drop(store);
    let result = database
        .open()
        .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 101)
        .unwrap();
    assert_eq!(result.run_ids, [run]);
    assert_eq!(result.applied_ms, 100);
    assert!(result.reused);
}

#[test]
fn workflow_run_retention_and_replay_bind_exclusively() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let page = preview(&store);
    let mut replay = database.open();
    let barrier = Barrier::new(2);
    let (retained, replayed) = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            barrier.wait();
            replay.replay(run, 100)
        });
        barrier.wait();
        let retention = store.apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100);
        (retention, other.join().unwrap())
    });
    match (retained, replayed) {
        (Ok(_), Err(Error::Gone)) | (Err(Error::Conflict(_)), Ok(_)) => {}
        outcome => panic!("unstable retention/replay outcome: {outcome:?}"),
    }
}

#[test]
fn workflow_run_retention_migrates_v27_with_policies_disabled() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    drop(store);
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_retention_schema(&control);
    control.pragma_update(None, "user_version", 27).unwrap();
    let store = database.open();
    let version: i64 = control
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    assert_eq!(
        store
            .run_retention_policy(OPERATOR, "retained")
            .unwrap()
            .age_ms,
        None
    );
    assert_eq!(store.run(run).unwrap().input["message"], "fixture data");
}

#[test]
fn workflow_run_retention_cursor_advances_across_protected_runs() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let db = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    db.execute_batch(
        "
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<128)
        INSERT INTO runs(workflow_id,revision,idempotency_key,input,state,created_ms,finished_ms)
        SELECT 'retained',1,'key-'||i,'{}','succeeded',1,2 FROM n;
    ",
    )
    .unwrap();
    let later = completed(&mut store, None);
    configured(&mut store);
    let page = preview(&store);
    assert_eq!((page.examined, page.protected), (128, 128));
    assert!(page.plan.candidates.is_empty());
    let next = store
        .preview_run_retention(OPERATOR, "retained", page.next, 120)
        .unwrap();
    assert_eq!(next.plan.cutoff_ms, page.plan.cutoff_ms);
    assert_eq!(next.plan.candidates[0].run_id, later);
    assert!(next.next.is_none());
}

#[test]
fn workflow_run_retention_competing_confirmations_return_one_new_receipt() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let page = preview(&store);
    let mut second = database.open();
    let barrier = Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            barrier.wait();
            second
                .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 101)
                .unwrap()
        });
        barrier.wait();
        let first = store
            .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100)
            .unwrap();
        (first, other.join().unwrap())
    });
    assert_ne!(first.reused, second.reused);
    assert_eq!(first.run_ids, [run]);
    assert_eq!(first.run_ids, second.run_ids);
    assert_eq!(first.applied_ms, second.applied_ms);
}

#[test]
fn workflow_run_retention_preserves_both_members_of_a_call_tree() {
    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let parent = json!({"schema_version":7,"id":"parent","name":"Pinned retention fixture","nodes":[
        {"id":"start","kind":"manual"},
        {"id":"child","kind":"call","workflow_id":"retained","revision":1}
    ],"edges":[{"from":"start","from_port":"main","to":"child","to_port":"main"}]});
    store
        .publish(Publication {
            workflow: serde_json::from_value(parent).unwrap(),
            expected_revision: None,
        })
        .unwrap();
    let root = store
        .submit(
            StartRun {
                workflow_id: "parent".into(),
                revision: Some(1),
                idempotency_key: None,
                input: json!({"items":[1,2]}).as_object().unwrap().clone(),
            },
            1,
        )
        .unwrap()
        .run_id;
    for now in 2..25 {
        if store.run(root).unwrap().state == "succeeded" {
            break;
        }
        tick(&mut store, &PureExecutor, "retention-test", || now).unwrap();
    }
    let view = store.run(root).unwrap();
    assert_eq!(view.state, "succeeded");
    let child = view
        .steps
        .into_iter()
        .find_map(|step| step.child_run)
        .unwrap();
    let independent = completed(&mut store, None);
    configured(&mut store);
    store
        .configure_run_retention(OPERATOR, "parent", 0, Some(5))
        .unwrap();
    let plan = preview(&store);
    assert_eq!(plan.protected, 1);
    assert_eq!(
        store
            .apply_run_retention(OPERATOR, &plan.plan, &plan.confirmation, 100)
            .unwrap()
            .run_ids,
        [independent]
    );
    let plan = store
        .preview_run_retention(OPERATOR, "parent", None, 100)
        .unwrap();
    assert_eq!(plan.protected, 1);
    assert!(plan.plan.candidates.is_empty());
    assert_eq!(store.run(child).unwrap().parent_run, Some(root));
    assert!(!store.events(root, 0, 200).unwrap().is_empty());
}

#[test]
fn issued_retention_review_is_session_bound_and_expires_at_its_deadline() {
    use reddington::mcp_approval::Scope;

    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let original = Scope {
        operator: "operator".into(),
        login_scope: [1; 32],
    };
    let renewed = Scope {
        operator: "operator".into(),
        login_scope: [2; 32],
    };
    let other = Scope {
        operator: "different".into(),
        login_scope: [1; 32],
    };
    let planned = preview(&store);
    assert!(matches!(
        store.apply_issued_run_retention(&original, &planned.plan, &planned.confirmation, || Ok(
            100
        )),
        Err(Error::Conflict(_))
    ));
    let issued = store
        .issue_run_retention_review(&original, "retained", None, 100)
        .unwrap();
    for scope in [&renewed, &other] {
        assert!(matches!(
            store.apply_issued_run_retention(scope, &issued.plan, &issued.confirmation, || Ok(100)),
            Err(Error::Conflict(_))
        ));
    }
    assert!(matches!(
        store.apply_issued_run_retention(&original, &issued.plan, &issued.confirmation, || Ok(
            300_100
        )),
        Err(Error::Conflict(_))
    ));
    assert_eq!(store.run(run).unwrap().state, "succeeded");
    let valid = store
        .issue_run_retention_review(&renewed, "retained", None, 300_100)
        .unwrap();
    assert!(
        !store
            .apply_issued_run_retention(&renewed, &valid.plan, &valid.confirmation, || Ok(300_100))
            .unwrap()
            .reused
    );
    assert!(matches!(
        store.apply_issued_run_retention(&other, &valid.plan, &valid.confirmation, || Ok(300_100)),
        Err(Error::Conflict(_))
    ));
    assert!(
        database
            .open()
            .apply_issued_run_retention(&original, &valid.plan, &valid.confirmation, || Ok(700_000))
            .unwrap()
            .reused
    );
}

#[test]
fn issued_retention_review_caps_its_registry_and_releases_expired_slots() {
    use reddington::mcp_approval::Scope;

    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<128)
        INSERT INTO workflow_run_retention_reviews(actor,workflow_id,login_digest,sha256,expires_ms)
        SELECT 'operator-'||i,'retained',zeroblob(32),printf('%064d',i),101 FROM n;
    ",
        )
        .unwrap();
    let scope = Scope {
        operator: "operator".into(),
        login_scope: [1; 32],
    };
    assert!(matches!(
        store.issue_run_retention_review(&scope, "retained", None, 100),
        Err(Error::Conflict(_))
    ));
    let new = store
        .issue_run_retention_review(&scope, "retained", None, 101)
        .unwrap();
    let count: i64 = control
        .query_row(
            "SELECT count(*) FROM workflow_run_retention_reviews",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        store
            .apply_issued_run_retention(&scope, &new.plan, &new.confirmation, || Ok(101))
            .unwrap()
            .run_ids,
        [run]
    );
    let count: i64 = control
        .query_row(
            "SELECT count(*) FROM workflow_run_retention_reviews",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
}

#[test]
fn issued_retention_review_migrates_v28_and_preserves_prior_receipt() {
    use super::remove_workflow_retention_review_schema;
    use reddington::mcp_approval::Scope;

    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let page = preview(&store);
    store
        .apply_run_retention(OPERATOR, &page.plan, &page.confirmation, 100)
        .unwrap();
    drop(store);
    let control = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_retention_review_schema(&control);
    control.pragma_update(None, "user_version", 28).unwrap();
    let mut store = database.open();
    let version: i64 = control
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, CURRENT_SCHEMA_VERSION);
    let scope = Scope {
        operator: "operator".into(),
        login_scope: [3; 32],
    };
    let receipt = store
        .apply_issued_run_retention(&scope, &page.plan, &page.confirmation, || Ok(101))
        .unwrap();
    assert!(receipt.reused);
    assert_eq!(receipt.run_ids, [run]);
    assert!(matches!(store.run(run), Err(Error::Gone)));
}

#[test]
fn issued_retention_review_rolls_back_if_session_expires_before_commit() {
    use reddington::mcp_approval::Scope;
    use std::cell::Cell;

    let database = Database::new();
    let mut store = database.open();
    setup(&mut store);
    let run = completed(&mut store, None);
    configured(&mut store);
    let scope = Scope {
        operator: "operator".into(),
        login_scope: [1; 32],
    };
    let page = store
        .issue_run_retention_review(&scope, "retained", None, 100)
        .unwrap();
    let checked = Cell::new(false);
    let outcome = store.apply_issued_run_retention(&scope, &page.plan, &page.confirmation, || {
        if checked.replace(true) {
            Err(Error::Forbidden)
        } else {
            Ok(100)
        }
    });
    assert!(matches!(outcome, Err(Error::Forbidden)));
    assert_eq!(store.run(run).unwrap().state, "succeeded");
    assert!(
        !store
            .apply_issued_run_retention(&scope, &page.plan, &page.confirmation, || Ok(101))
            .unwrap()
            .reused
    );
}
