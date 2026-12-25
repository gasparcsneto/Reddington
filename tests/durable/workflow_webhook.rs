use super::{CURRENT_SCHEMA_VERSION, Database, admission, publish, remove_workflow_webhook_schema};
use reddington::model::{Error, MAX_OPEN_RUNS, Publication};
use reddington::ports::{ExecutionEvents, ExecutionQueue};
use reddington::profile_routines::{MissedOccurrencePolicy, RoutineSchedule};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use reddington::workflow_schedule::WorkflowScheduleDefinition;
use reddington::workflow_webhook::{
    MAX_BODY_BYTES, WebhookAuthorization, WebhookCredential, WorkflowWebhookCommand as Command,
};
use rusqlite::Connection;
use serde_json::json;
use std::cell::Cell;
use std::sync::Barrier;

const OPERATOR: SkillAccess<'static> = SkillAccess::Operator("fixture-operator");
const BODY: &[u8] = br#"{"sample":1}"#;

fn token(symbol: char) -> String {
    format!("{}A", symbol.to_string().repeat(42))
}

fn credential(symbol: char) -> WebhookCredential {
    WebhookCredential::parse(&token(symbol)).unwrap()
}

fn register(store: &mut SqliteStore, endpoint: &str, symbol: char) {
    store
        .create_workflow_webhook(OPERATOR, endpoint, "demo", 1, &credential(symbol), || {
            Ok(100)
        })
        .unwrap();
    store
        .change_workflow_webhook(OPERATOR, endpoint, 1, Command::Enable, || Ok(101))
        .unwrap();
}

fn auth(store: &SqliteStore, endpoint: &str, symbol: char) -> WebhookAuthorization {
    store
        .authorize_workflow_webhook(true, endpoint, credential(symbol))
        .unwrap()
}

#[test]
fn v20_migration_preserves_publications_runs_and_schedules() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    let existing = store.submit(admission(Some("existing")), 1).unwrap();
    store
        .create_workflow_schedule(
            OPERATOR,
            "schedule",
            WorkflowScheduleDefinition {
                workflow_id: "demo".into(),
                publication: 1,
                schedule: RoutineSchedule {
                    anchor_ms: 300,
                    interval_ms: None,
                    grace_ms: 100,
                    misfire: MissedOccurrencePolicy::Skip,
                },
            },
            || Ok(2),
        )
        .unwrap();
    drop(store);
    let old = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    remove_workflow_webhook_schema(&old);
    old.execute_batch("PRAGMA user_version=20;").unwrap();
    let mut migrated = database.open();
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert_eq!(migrated.run(existing.run_id).unwrap().state, "queued");
    assert!(
        !migrated
            .workflow_schedule_history(OPERATOR, "schedule", None, 10)
            .unwrap()
            .schedule
            .enabled
    );
    register(&mut migrated, "entry", 'B');
    let scope = auth(&migrated, "entry", 'B');
    assert_eq!(
        migrated
            .admit_workflow_webhook(true, &scope, "event", BODY, || Ok(200))
            .unwrap()
            .revision,
        1
    );
}

#[test]
fn registration_needs_operator_live_clock_and_pure_publication() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    let token = credential('B');
    for access in [SkillAccess::Profile("fixture"), SkillAccess::Legacy] {
        assert_eq!(
            store.create_workflow_webhook(access, "entry", "demo", 1, &token, || Ok(1)),
            Err(Error::Forbidden)
        );
        assert_eq!(
            store.workflow_webhook(access, "entry"),
            Err(Error::Forbidden)
        );
    }
    let v2 = serde_json::from_str::<reddington::model::Workflow>(include_str!(
        "../fixtures/workflow-mcp-v2.json"
    ))
    .unwrap();
    let id = v2.id.clone();
    store
        .publish_mcp(
            Publication {
                workflow: v2,
                expected_revision: None,
                version_note: None,
            },
            "350811c5637e3e11fe34efc431e75e77c53c7dbea47f0125ebea3c5934a00b2b",
        )
        .unwrap();
    assert!(matches!(
        store.create_workflow_webhook(OPERATOR, "entry", &id, 1, &token, || Ok(1)),
        Err(Error::Invalid(_))
    ));
    let calls = Cell::new(0);
    let denied = store.create_workflow_webhook(OPERATOR, "entry", "demo", 1, &token, || {
        if calls.replace(calls.get() + 1) == 0 {
            Ok(10)
        } else {
            Err(Error::Forbidden)
        }
    });
    assert_eq!(denied, Err(Error::Forbidden));
    assert_eq!(
        store.workflow_webhook(OPERATOR, "entry"),
        Err(Error::NotFound)
    );
    let paused = store
        .create_workflow_webhook(OPERATOR, "entry", "demo", 1, &token, || Ok(11))
        .unwrap();
    assert_eq!(paused.state, "paused");
    assert!(matches!(
        store.authorize_workflow_webhook(true, "entry", credential('B')),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        store.create_workflow_webhook(OPERATOR, "another", "demo", 1, &token, || Ok(12)),
        Err(Error::Conflict(_))
    ));
    store
        .change_workflow_webhook(OPERATOR, "entry", 1, Command::Enable, || Ok(13))
        .unwrap();
    assert!(matches!(
        store.authorize_workflow_webhook(false, "entry", credential('B')),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        WebhookCredential::parse(&"A".repeat(42)),
        Err(Error::Forbidden)
    ));
    assert!(matches!(
        WebhookCredential::parse(&"B".repeat(43)),
        Err(Error::Forbidden)
    ));
}

#[test]
fn existing_queue_runs_pinned_ir_and_delivers_receipt_after_reopen() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    register(&mut store, "second", 'C');
    publish(&mut store, 22, Some(1));
    let scope = auth(&store, "entry", 'B');
    let other = auth(&store, "second", 'C');
    assert!(matches!(
        store.authorize_workflow_webhook(true, "second", credential('B')),
        Err(Error::Forbidden)
    ));
    let first = store
        .admit_workflow_webhook(true, &scope, "same", BODY, || Ok(300))
        .unwrap();
    assert!(!first.reused);
    let second = store
        .admit_workflow_webhook(true, &other, "same", b"{}", || Ok(301))
        .unwrap();
    let manual = store.submit(admission(Some("same")), 302).unwrap();
    assert_ne!(first.run_id, second.run_id);
    assert_ne!(first.run_id, manual.run_id);
    for now in 400..406 {
        assert!(tick(&mut store, &PureExecutor, "fixture", || now).unwrap());
    }
    let run = store.run(first.run_id).unwrap();
    assert_eq!(run.state, "succeeded");
    assert_eq!(run.revision, 1);
    assert_eq!(run.output["set"]["value"], 11);
    assert_eq!(
        run.input,
        json!({"trigger":{"kind":"webhook","endpoint":"entry"},"event":{"sample":1}})
            .as_object()
            .unwrap()
            .clone()
    );
    assert_eq!(
        store.events(first.run_id, 0, 32).unwrap()[0].kind,
        "run.queued"
    );
    drop(store);
    let mut reopened = database.open();
    let scope = auth(&reopened, "entry", 'B');
    let receipt = reopened
        .admit_workflow_webhook(true, &scope, "same", BODY, || {
            panic!("reuse has no new timestamp")
        })
        .unwrap();
    assert_eq!(receipt.run_id, first.run_id);
    assert!(receipt.reused);
    assert!(matches!(
        reopened.admit_workflow_webhook(true, &scope, "same", br#"{"sample": 1}"#, || Ok(303)),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn generation_fences_stale_authority_and_rotation_preserves_receipts() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    let scope = auth(&store, "entry", 'B');
    let first = store
        .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(300))
        .unwrap();
    let mut operator = database.open();
    assert!(matches!(
        operator.change_workflow_webhook(
            OPERATOR,
            "entry",
            1,
            Command::Rotate(&credential('C')),
            || Ok(301)
        ),
        Err(Error::Conflict(_))
    ));
    operator
        .change_workflow_webhook(
            OPERATOR,
            "entry",
            2,
            Command::Rotate(&credential('C')),
            || Ok(302),
        )
        .unwrap();
    assert!(matches!(
        store.admit_workflow_webhook(true, &scope, "another", BODY, || Ok(303)),
        Err(Error::Forbidden)
    ));
    let renewed = auth(&store, "entry", 'C');
    assert_eq!(
        store
            .admit_workflow_webhook(true, &renewed, "first", BODY, || Ok(304))
            .unwrap()
            .run_id,
        first.run_id
    );
    operator
        .change_workflow_webhook(OPERATOR, "entry", 3, Command::Revoke, || Ok(305))
        .unwrap();
    for key in ["first", "another"] {
        assert!(matches!(
            store.admit_workflow_webhook(true, &renewed, key, BODY, || Ok(306)),
            Err(Error::Forbidden)
        ));
    }
    assert_eq!(store.run(first.run_id).unwrap().state, "queued");
    assert!(
        !store
            .workflow_webhook(OPERATOR, "entry")
            .unwrap()
            .credential_configured
    );
}

#[test]
fn shared_backpressure_leaves_retry_key_available() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    let scope = auth(&store, "entry", 'B');
    let first = store
        .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(200))
        .unwrap();
    for _ in 1..MAX_OPEN_RUNS {
        store.submit(admission(None), 201).unwrap();
    }
    assert!(
        store
            .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(202))
            .unwrap()
            .reused
    );
    assert!(matches!(
        store.admit_workflow_webhook(true, &scope, "retry", BODY, || Ok(203)),
        Err(Error::Capacity)
    ));
    store.cancel(first.run_id, 204).unwrap();
    assert!(
        !store
            .admit_workflow_webhook(true, &scope, "retry", BODY, || Ok(205))
            .unwrap()
            .reused
    );
}

#[test]
fn workflow_webhook_body_limits_duplicate_keys_and_credential_redaction() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    let scope = auth(&store, "entry", 'B');
    let secret = token('B');
    let embedded = format!(r#"{{"sample":"{}\u0041"}}"#, &secret[..42]);
    let secret_name = json!({ secret.clone(): true }).to_string();
    let oversized = vec![b' '; MAX_BODY_BYTES + 1];
    for body in [
        br#"[{"sample":1}]"#.as_slice(),
        br#"{"nest":{"x":1,"\u0078":2}}"#,
        br#"{"sample":1e999}"#,
        br#"{"sample":18446744073709551616}"#,
        br#"{"sample":"\ud800"}"#,
        embedded.as_bytes(),
        secret_name.as_bytes(),
        &oversized,
    ] {
        assert!(matches!(
            store.admit_workflow_webhook(true, &scope, "fixture-key", body, || Ok(200)),
            Err(Error::Invalid(_))
        ));
    }
    assert!(matches!(
        store.admit_workflow_webhook(true, &scope, &secret, BODY, || Ok(201)),
        Err(Error::Invalid(_))
    ));
    let mut bounded = BODY.to_vec();
    bounded.resize(MAX_BODY_BYTES, b' ');
    store
        .admit_workflow_webhook(true, &scope, "fixture-key", &bounded, || Ok(202))
        .unwrap();
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let audit: Vec<String> = raw.prepare("SELECT json_array(generation,kind,actor_ref,run,recorded_ms) FROM workflow_webhook_audit ORDER BY id").unwrap()
        .query_map([], |row| row.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap();
    assert_eq!(
        audit,
        [
            r#"[1,"create","fixture-operator",null,100]"#,
            r#"[2,"enable","fixture-operator",null,101]"#,
            r#"[2,"admit",null,1,202]"#
        ]
    );
    assert!(
        !std::fs::read(database.0.join("ledger.sqlite-wal"))
            .unwrap()
            .windows(secret.len())
            .any(|window| window == secret.as_bytes())
    );
}

#[test]
fn independent_connections_share_one_receipt_and_rollback_releases_key() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    let raw = Connection::open(database.0.join("ledger.sqlite")).unwrap();
    raw.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON workflow_webhook_audit WHEN NEW.kind='admit' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    let scope = auth(&store, "entry", 'B');
    assert!(matches!(
        store.admit_workflow_webhook(true, &scope, "first", BODY, || Ok(200)),
        Err(Error::Storage(_))
    ));
    for table in ["runs", "steps", "events", "workflow_webhook_receipts"] {
        assert_eq!(
            raw.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| row
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
    }
    raw.execute_batch("DROP TRIGGER fail_audit;").unwrap();
    let gate = Barrier::new(2);
    std::thread::scope(|threads| {
        let admit = || {
            let mut connection = database.open();
            let scope = auth(&connection, "entry", 'B');
            gate.wait();
            connection
                .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(201))
                .unwrap()
        };
        let other = threads.spawn(admit);
        let (a, b) = (admit(), other.join().unwrap());
        assert_eq!(a.run_id, b.run_id);
        assert_ne!(a.reused, b.reused);
    });
    assert_eq!(
        raw.query_row(
            "SELECT COUNT(*) FROM workflow_webhook_receipts",
            [],
            |row| row.get::<_, u32>(0)
        )
        .unwrap(),
        1
    );
}

#[test]
fn managed_backup_clears_verifiers_and_retains_receipts() {
    let database = Database::new();
    let mut store = database.open();
    publish(&mut store, 11, None);
    register(&mut store, "entry", 'B');
    let scope = auth(&store, "entry", 'B');
    let first = store
        .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(200))
        .unwrap();
    let source = database.0.join("ledger.sqlite");
    let raw = Connection::open(&source).unwrap();
    let verifier: Vec<u8> = raw
        .query_row("SELECT verifier FROM workflow_webhooks", [], |row| {
            row.get(0)
        })
        .unwrap();
    let snapshot = database.0.join("snapshot.sqlite");
    let report = reddington::backup::create(&source, &snapshot).unwrap();
    assert_eq!(report.schema_version, CURRENT_SCHEMA_VERSION);
    assert!(
        !std::fs::read(&snapshot)
            .unwrap()
            .windows(verifier.len())
            .any(|window| window == verifier)
    );
    let mut restored = SqliteStore::open(snapshot).unwrap();
    assert_eq!(
        store.workflow_webhook(OPERATOR, "entry").unwrap().state,
        "enabled"
    );
    let paused = restored.workflow_webhook(OPERATOR, "entry").unwrap();
    assert_eq!(paused.state, "paused");
    assert!(!paused.credential_configured);
    assert!(matches!(
        restored.change_workflow_webhook(
            OPERATOR,
            "entry",
            paused.generation,
            Command::Enable,
            || Ok(201)
        ),
        Err(Error::Conflict(_))
    ));
    let rotated = restored
        .change_workflow_webhook(
            OPERATOR,
            "entry",
            paused.generation,
            Command::Rotate(&credential('C')),
            || Ok(202),
        )
        .unwrap();
    restored
        .change_workflow_webhook(
            OPERATOR,
            "entry",
            rotated.generation,
            Command::Enable,
            || Ok(203),
        )
        .unwrap();
    let scope = auth(&restored, "entry", 'C');
    assert_eq!(
        restored
            .admit_workflow_webhook(true, &scope, "first", BODY, || Ok(204))
            .unwrap()
            .run_id,
        first.run_id
    );
    assert_eq!(restored.run(first.run_id).unwrap().state, "queued");
}
