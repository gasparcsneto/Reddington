#![cfg(all(feature = "postgres-experimental", unix))]

use postgres::config::SslMode;
use postgres::{Client, Config, NoTls};
use reddington::model::{Claim, Error, MAX_OPEN_RUNS, Publication, Result, StartRun, Workflow};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::postgres_admission::{PostgresAdmissionStore, migrate};
use serde_json::json;
use std::env;
use std::path::Path;
use std::sync::Barrier;
use std::time::{Duration, Instant};

#[cfg(feature = "postgres-tls")]
#[path = "durable/postgres_container.rs"]
mod postgres_container;

fn client() -> Client {
    let mut client = client_as(&env::var("REDDINGTON_TEST_PG_ROLE").unwrap());
    let socket = env::var("REDDINGTON_TEST_PG_SOCKET").unwrap();
    let root = Path::new(&socket).parent().unwrap();
    let listeners: String = client
        .query_one("SHOW listen_addresses", &[])
        .unwrap()
        .get(0);
    let data: String = client.query_one("SHOW data_directory", &[]).unwrap().get(0);
    assert!(listeners.is_empty());
    assert_eq!(Path::new(&data), root.join("data"));
    client
}

fn client_as(role: &str) -> Client {
    let path =
        env::var("REDDINGTON_TEST_PG_SOCKET").expect("run with the disposable cluster harness");
    let socket = Path::new(&path);
    let root = socket.parent().unwrap();
    assert!(socket.is_absolute() && socket.ends_with("socket"));
    assert!(
        root.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("reddington-pg-probe-"))
    );
    Config::new()
        .host_path(socket)
        .port(
            env::var("REDDINGTON_TEST_PG_PORT")
                .unwrap()
                .parse()
                .unwrap(),
        )
        .user(role)
        .dbname(&env::var("REDDINGTON_TEST_PG_DATABASE").unwrap())
        .ssl_mode(SslMode::Disable)
        .connect_timeout(Duration::from_secs(3))
        .options("-c statement_timeout=5000 -c lock_timeout=2500")
        .connect(NoTls)
        .unwrap()
}

fn fixture(version_value: i64) -> Workflow {
    serde_json::from_value(json!({"schema_version":1,"id":"pure","name":format!("Workflow {version_value}"),
        "nodes":[{"id":"start","kind":"manual"},{"id":"result","kind":"set","fields":{"result":version_value}}],
        "edges":[{"from":"start","to":"result"}]})).unwrap()
}

fn request(workflow: &str, key: Option<&str>) -> StartRun {
    StartRun {
        workflow_id: workflow.to_owned(),
        input: serde_json::from_value(json!({"numeric":1.0})).unwrap(),
        idempotency_key: key.map(str::to_owned),
        revision: None,
    }
}

fn counts(client: &mut Client) -> (i64, i64, i64) {
    let row = client
        .query_one(
            "SELECT (SELECT count(*) FROM reddington_pure.runs),
                (SELECT count(*) FROM reddington_pure.steps),
                (SELECT count(*) FROM reddington_pure.events)",
            &[],
        )
        .unwrap();
    (row.get(0), row.get(1), row.get(2))
}

#[test]
#[ignore = "requires the disposable PostgreSQL Unix-socket harness"]
fn postgres_pure_admission_contract() {
    assert!(matches!(
        PostgresAdmissionStore::attach(client()),
        Err(Error::Storage(_))
    ));
    let mut control = client();
    migrate(&mut control).unwrap();
    migrate(&mut control).unwrap();
    let mut left = PostgresAdmissionStore::attach(client()).unwrap();
    let mut right = PostgresAdmissionStore::attach(client()).unwrap();
    let barrier = Barrier::new(2);
    let publication = Publication {
        workflow: fixture(10),
        expected_revision: None,
    };
    let publications = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            left.publish(publication.clone())
        });
        let b = scope.spawn(|| {
            barrier.wait();
            right.publish(publication.clone())
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(
        publications
            .iter()
            .filter(|result| matches!(result, Ok(r) if r.revision == 1))
            .count(),
        1
    );
    assert_eq!(
        publications
            .iter()
            .filter(|result| matches!(result, Err(Error::Conflict(_))))
            .count(),
        1
    );
    assert_eq!(left.workflows().unwrap()[0].revision, 1);

    let receipts = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            left.submit(request("pure", Some("stable")), 10).unwrap()
        });
        let b = scope.spawn(|| {
            barrier.wait();
            right.submit(request("pure", Some("stable")), 11).unwrap()
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(receipts[0].run_id, receipts[1].run_id);
    assert_ne!(receipts[0].reused, receipts[1].reused);
    assert!(receipts.iter().all(|receipt| receipt.revision == 1));
    assert_eq!(counts(&mut control), (1, 2, 1));
    let events = left.events(receipts[0].run_id, 0, 10).unwrap();
    assert_eq!(
        (events[0].sequence, events[0].kind.as_str()),
        (1, "run.queued")
    );
    assert!(left.events(receipts[0].run_id, 1, 10).unwrap().is_empty());
    let nodes=control.query("SELECT node_id,state,parent_id FROM reddington_pure.steps ORDER BY node_id COLLATE \"C\"",&[]).unwrap();
    assert_eq!(nodes[0].get::<_, String>(0), "result");
    assert_eq!(nodes[0].get::<_, String>(1), "waiting");
    assert_eq!(
        nodes[0].get::<_, Option<String>>(2).as_deref(),
        Some("start")
    );
    assert_eq!(nodes[1].get::<_, String>(1), "ready");

    let second = left
        .publish(Publication {
            workflow: fixture(20),
            expected_revision: Some(1),
        })
        .unwrap();
    assert_eq!(second.revision, 2);
    assert_eq!(
        right.revision("pure", Some(1)).unwrap().workflow.name,
        "Workflow 10"
    );
    assert_eq!(
        right.revision("pure", None).unwrap().workflow.name,
        "Workflow 20"
    );
    let old = right.submit(request("pure", Some("stable")), 12).unwrap();
    assert!(old.reused && old.revision == 1 && old.run_id == receipts[0].run_id);
    let mut integer = request("pure", Some("stable"));
    integer.input.insert("numeric".into(), json!(1));
    assert!(matches!(left.submit(integer, 12), Err(Error::Conflict(_))));

    let protected: Workflow =
        serde_json::from_str(include_str!("fixtures/workflow-mcp-v2.json")).unwrap();
    assert_eq!(
        left.publish(Publication {
            workflow: protected.clone(),
            expected_revision: None
        })
        .unwrap_err(),
        Error::Forbidden
    );
    let document = serde_json::to_string(&protected).unwrap();
    control
        .execute(
            "INSERT INTO reddington_pure.workflows VALUES($1,$2,1)",
            &[&protected.id, &protected.name],
        )
        .unwrap();
    control
        .execute(
            "INSERT INTO reddington_pure.revisions VALUES($1,1,$2)",
            &[&protected.id, &document],
        )
        .unwrap();
    control.batch_execute("CREATE FUNCTION reddington_pure.reject_fixture_write() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'controlled fixture failure'; END $$;
     CREATE TRIGGER reject_run BEFORE INSERT ON reddington_pure.runs FOR EACH ROW EXECUTE FUNCTION reddington_pure.reject_fixture_write();").unwrap();
    assert_eq!(
        right
            .submit(request(&protected.id, Some("denied")), 13)
            .unwrap_err(),
        Error::Forbidden
    );
    assert_eq!(counts(&mut control), (1, 2, 1));
    control.batch_execute("DROP TRIGGER reject_run ON reddington_pure.runs;
     CREATE TRIGGER reject_event BEFORE INSERT ON reddington_pure.events FOR EACH ROW EXECUTE FUNCTION reddington_pure.reject_fixture_write();").unwrap();
    assert!(matches!(
        left.submit(request("pure", Some("after-fault")), 14),
        Err(Error::Storage(_))
    ));
    assert_eq!(counts(&mut control), (1, 2, 1));
    control.batch_execute("DROP TRIGGER reject_event ON reddington_pure.events; DROP FUNCTION reddington_pure.reject_fixture_write();").unwrap();
    let recovered = right
        .submit(request("pure", Some("after-fault")), 15)
        .unwrap();
    assert_eq!(recovered.revision, 2);
    assert_eq!(counts(&mut control), (2, 4, 2));
    let events = right.events(recovered.run_id, 0, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(
        (events[0].run_id, events[0].sequence),
        (recovered.run_id, 1)
    );
    assert!(right.events(recovered.run_id, 1, 10).unwrap().is_empty());
    for _ in 2..MAX_OPEN_RUNS {
        left.submit(request("pure", None), 16).unwrap();
    }
    assert!(matches!(
        right.submit(request("pure", None), 17),
        Err(Error::Capacity)
    ));
    assert_eq!(
        right
            .submit(request("pure", Some("stable")), 17)
            .unwrap()
            .run_id,
        old.run_id
    );
}

fn legacy_run(control: &mut Client) -> i64 {
    control.batch_execute(
        "CREATE SCHEMA reddington_pure;
         CREATE TABLE reddington_pure.metadata (singleton BOOLEAN PRIMARY KEY CHECK(singleton), version INTEGER NOT NULL);
         INSERT INTO reddington_pure.metadata VALUES(TRUE,1);",
    ).unwrap();
    control
        .batch_execute(include_str!(
            "../src/postgres_admission/0001-publication.sql"
        ))
        .unwrap();
    let document = serde_json::to_string(&fixture(10)).unwrap();
    control
        .execute(
            "INSERT INTO reddington_pure.workflows VALUES('pure','Workflow 10',1)",
            &[],
        )
        .unwrap();
    control
        .execute(
            "INSERT INTO reddington_pure.revisions VALUES('pure',1,$1)",
            &[&document],
        )
        .unwrap();
    let run: i64 = control
        .query_one(
            "INSERT INTO reddington_pure.runs(workflow_id,revision,input,state,created_ms)
         VALUES('pure',1,'{\"numeric\":1.0}','queued',0) RETURNING id",
            &[],
        )
        .unwrap()
        .get(0);
    control.execute(
        "INSERT INTO reddington_pure.steps VALUES($1,'start',NULL,'ready',0),($1,'result','start','waiting',0)",
        &[&run],
    ).unwrap();
    control
        .execute(
            "INSERT INTO reddington_pure.events VALUES($1,1,'run.queued',0)",
            &[&run],
        )
        .unwrap();
    run
}

type LeaseSnapshot = (
    String,
    Option<String>,
    Option<i64>,
    i64,
    Option<String>,
    i64,
);

fn lease_snapshot(control: &mut Client, claim: &Claim) -> LeaseSnapshot {
    let row = control
        .query_one(
            "SELECT s.state,s.worker,s.deadline_ms,s.epoch,s.output,
            (SELECT COUNT(*) FROM reddington_pure.events WHERE run_id=s.run_id)
         FROM reddington_pure.steps s WHERE s.run_id=$1 AND s.node_id=$2",
            &[&claim.run_id, &claim.node.id],
        )
        .unwrap();
    (
        row.get(0),
        row.get(1),
        row.get(2),
        row.get(3),
        row.get(4),
        row.get(5),
    )
}

enum HeldLock {
    Queue,
    Step,
}

fn expect_stale_after_wait(
    control: &mut Client,
    claim: &Claim,
    held_lock: HeldLock,
    mutate: impl FnOnce(&mut PostgresAdmissionStore) -> Result<()> + Send,
) {
    let mut connection = client();
    let pid: i32 = connection
        .query_one("SELECT pg_backend_pid()", &[])
        .unwrap()
        .get(0);
    let mut store = PostgresAdmissionStore::attach(connection).unwrap();
    let deadline: i64 = control.query_one(
        "UPDATE reddington_pure.steps SET deadline_ms=floor(extract(epoch FROM clock_timestamp())*1000)::bigint+1200
         WHERE run_id=$1 AND node_id=$2 RETURNING deadline_ms",
        &[&claim.run_id,&claim.node.id],
    ).unwrap().get(0);
    let expected = lease_snapshot(control, claim);
    let mut guard = control.transaction().unwrap();
    match held_lock {
        HeldLock::Queue => guard.query_one(
            "SELECT version FROM reddington_pure.metadata WHERE singleton FOR UPDATE",
            &[],
        ),
        HeldLock::Step => guard.query_one(
            "SELECT epoch FROM reddington_pure.steps WHERE run_id=$1 AND node_id=$2 FOR UPDATE",
            &[&claim.run_id, &claim.node.id],
        ),
    }
    .unwrap();
    let mut monitor = client();
    std::thread::scope(|scope| {
        let operation = scope.spawn(|| mutate(&mut store));
        let limit = Instant::now() + Duration::from_millis(900);
        loop {
            let row = monitor.query_one(
                "SELECT wait_event_type, floor(extract(epoch FROM clock_timestamp())*1000)::bigint
                 FROM pg_stat_activity WHERE pid=$1",
                &[&pid],
            ).unwrap();
            let waiting = row.get::<_, Option<String>>(0).as_deref() == Some("Lock");
            assert!(
                Instant::now() < limit,
                "fixture worker did not wait for the PostgreSQL lock"
            );
            if waiting {
                assert!(
                    row.get::<_, i64>(1) < deadline,
                    "lease must be live at lock wait"
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let now: i64 = monitor
            .query_one(
                "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
                &[],
            )
            .unwrap()
            .get(0);
        std::thread::sleep(Duration::from_millis((deadline - now).max(0) as u64 + 5));
        guard.commit().unwrap();
        assert_eq!(operation.join().unwrap().unwrap_err(), Error::StaleLease);
    });
    assert_eq!(lease_snapshot(control, claim), expected);
}

#[test]
#[ignore = "requires a separate disposable PostgreSQL Unix-socket cluster"]
fn postgres_pure_leases_contract() {
    let mut control = client();
    let run = legacy_run(&mut control);
    assert!(matches!(
        PostgresAdmissionStore::attach(client()),
        Err(Error::Storage(_))
    ));
    migrate(&mut control).unwrap();
    migrate(&mut control).unwrap();
    let mut left = PostgresAdmissionStore::attach(client()).unwrap();
    let mut right = PostgresAdmissionStore::attach(client()).unwrap();
    assert_eq!(left.events(run, 0, 10).unwrap()[0].kind, "run.queued");
    let barrier = Barrier::new(2);
    let claims = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            left.claim_pure("left").unwrap()
        });
        let b = scope.spawn(|| {
            barrier.wait();
            right.claim_pure("right").unwrap()
        });
        [a.join().unwrap(), b.join().unwrap()]
    });
    let mut claims = claims.into_iter().flatten();
    let original = claims.next().unwrap();
    assert!(claims.next().is_none());
    assert_eq!(
        (original.run_id, original.epoch, original.attempt),
        (run, 1, 1)
    );
    let mut forged = original.clone();
    forged.epoch += 1;
    assert_eq!(
        right.heartbeat_pure(&forged).unwrap_err(),
        Error::StaleLease
    );
    forged.epoch = original.epoch;
    forged.worker = "other".to_owned();
    assert_eq!(
        right.heartbeat_pure(&forged).unwrap_err(),
        Error::StaleLease
    );
    assert!(right.heartbeat_pure(&original).unwrap() >= original.deadline_ms);

    let snapshot = lease_snapshot(&mut control, &original);
    control.batch_execute(
        "CREATE FUNCTION reddington_pure.reject_result_event() RETURNS trigger LANGUAGE plpgsql AS
         $$ BEGIN RAISE EXCEPTION 'controlled lease fixture failure'; END $$;
         CREATE TRIGGER reject_result_event BEFORE INSERT ON reddington_pure.events FOR EACH ROW
         WHEN (NEW.kind='step.succeeded') EXECUTE FUNCTION reddington_pure.reject_result_event();",
    ).unwrap();
    assert!(matches!(
        left.finish_pure(&original, &original.input),
        Err(Error::Storage(_))
    ));
    assert_eq!(lease_snapshot(&mut control, &original), snapshot);
    assert!(right.claim_pure("right").unwrap().is_none());
    control
        .batch_execute("DROP TRIGGER reject_result_event ON reddington_pure.events;")
        .unwrap();

    left.finish_pure(&original, &original.input).unwrap();
    let result = right.claim_pure("right").unwrap().unwrap();
    assert_eq!(result.node.id, "result");
    assert_eq!(original.input, result.input);
    right.finish_pure(&result, &result.input).unwrap();
    let events = left.events(run, 0, 16).unwrap();
    assert_eq!(
        events.iter().map(|e| e.sequence).collect::<Vec<_>>(),
        (1..=7).collect::<Vec<_>>()
    );
    assert_eq!(events.last().unwrap().kind, "run.succeeded");
    assert_eq!(events[2].worker.as_deref(), Some(original.worker.as_str()));
    assert_eq!(events[2].node_id.as_deref(), Some("start"));

    let admitted = left.submit(request("pure", Some("expired")), 0).unwrap();
    let first = left.claim_pure("left").unwrap().unwrap();
    expect_stale_after_wait(&mut control, &first, HeldLock::Queue, |store| {
        store.heartbeat_pure(&first).map(|_| ())
    });
    let second = right.claim_pure("right").unwrap().unwrap();
    assert_eq!((second.epoch, second.attempt), (2, 2));
    assert_eq!(left.heartbeat_pure(&first).unwrap_err(), Error::StaleLease);
    expect_stale_after_wait(&mut control, &second, HeldLock::Step, |store| {
        store.finish_pure(&second, &second.input)
    });
    let third = left.claim_pure("left").unwrap().unwrap();
    assert_eq!((third.epoch, third.attempt), (3, 3));
    assert_eq!(third.run_id, admitted.run_id);
    expect_stale_after_wait(&mut control, &third, HeldLock::Queue, |store| {
        store.fail_pure(&third, Failure::Transient)
    });
    assert!(right.claim_pure("right").unwrap().is_none());
    let state = control.query_one(
        "SELECT r.state,s.state,s.failure FROM reddington_pure.runs r JOIN reddington_pure.steps s ON s.run_id=r.id
         WHERE r.id=$1 AND s.node_id='start'",
        &[&admitted.run_id],
    ).unwrap();
    assert_eq!(state.get::<_, String>(0), "dead_letter");
    assert_eq!(state.get::<_, String>(1), "dead_letter");
    assert_eq!(state.get::<_, String>(2), "lease_attempt_limit");
    let events = left.events(admitted.run_id, 0, 30).unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "step.lease_expired")
            .count(),
        3
    );
    assert_eq!(events.last().unwrap().kind, "run.dead_letter");

    let retry = left.submit(request("pure", Some("retry")), 0).unwrap();
    let pending = left.claim_pure("left").unwrap().unwrap();
    left.fail_pure(&pending, Failure::Transient).unwrap();
    let row = control.query_one(
        "SELECT s.ready_ms,e.time_ms FROM reddington_pure.steps s JOIN reddington_pure.events e ON s.run_id=e.run_id
         WHERE s.run_id=$1 AND s.node_id='start' AND e.kind='step.retry_scheduled'",
        &[&retry.run_id],
    ).unwrap();
    assert_eq!(row.get::<_, i64>(0) - row.get::<_, i64>(1), 100);
    control
        .execute(
            "UPDATE reddington_pure.steps SET ready_ms=0 WHERE run_id=$1 AND node_id='start'",
            &[&retry.run_id],
        )
        .unwrap();
    let retried = right.claim_pure("right").unwrap().unwrap();
    assert_eq!(retried.attempt, 2);
    left.fail_pure(&retried, Failure::InvalidOutput).unwrap();
    assert_eq!(
        left.events(retry.run_id, 0, 15)
            .unwrap()
            .last()
            .unwrap()
            .kind,
        "run.dead_letter"
    );
}

#[path = "durable/queue_port_contract.rs"]
#[allow(dead_code)] // PostgreSQL's deadline tests use the database clock and lock observation.
mod queue_port_contract;

fn migrate_fresh_port_fixture() {
    let mut control = client();
    control
        .batch_execute("DROP SCHEMA IF EXISTS reddington_pure CASCADE")
        .unwrap();
    migrate(&mut control).unwrap();
}

fn open_port() -> PostgresAdmissionStore {
    PostgresAdmissionStore::attach(client()).unwrap()
}

#[test]
#[ignore = "requires the disposable PostgreSQL Unix-socket harness"]
fn postgres_pure_queue_contract() {
    use queue_port_contract as shared;
    let mut control = client();
    let legacy = legacy_run(&mut control);
    control
        .batch_execute(include_str!("../src/postgres_admission/0002-leases.sql"))
        .unwrap();
    assert!(matches!(
        PostgresAdmissionStore::attach(client()),
        Err(Error::Storage(_))
    ));
    migrate(&mut control).unwrap();
    let migrated = open_port().run(legacy).unwrap();
    assert_eq!(migrated.state, "queued");
    assert_eq!(migrated.steps.len(), 2);
    assert!(migrated.replay_of.is_none());

    migrate_fresh_port_fixture();
    shared::restart_after_checkpoint_uses_pinned_revision_and_ordered_events(open_port);
    migrate_fresh_port_fixture();
    shared::concurrent_connections_issue_one_claim(open_port);
    migrate_fresh_port_fixture();
    shared::admission_backpressure_keeps_known_idempotency_keys_retrievable(open_port);
    migrate_fresh_port_fixture();
    shared::cancel_fences_leased_work_and_replay_preserves_source_revision(open_port);
    migrate_fresh_port_fixture();
    shared::concurrent_cancel_and_finish_commit_one_terminal_outcome(open_port);

    let mut store = open_port();
    let first = store.runs("demo", i64::MAX).unwrap()[0].id;
    let second = store
        .submit(shared::admission(Some("history")), 4)
        .unwrap()
        .run_id;
    let history = store.runs("demo", i64::MAX).unwrap();
    assert_eq!(
        history.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![second, first]
    );
    assert_eq!(store.runs("demo", second).unwrap()[0].id, first);
    assert!(store.runs("other", i64::MAX).unwrap().is_empty());
    let claim = store.claim("authority", i64::MAX).unwrap().unwrap();
    assert_eq!(claim.run_id, second);
    store
        .heartbeat_with_clock(&claim, &|| panic!("lease authority must be PostgreSQL"))
        .unwrap();
    assert_eq!(store.stats().unwrap().running, 1);
}

#[path = "durable/postgres_workers.rs"]
mod postgres_workers;

#[path = "durable/postgres_authority.rs"]
mod postgres_authority;

#[path = "durable/pure_queue_port_benchmark.rs"]
mod pure_queue_port_benchmark;

#[cfg(feature = "postgres-tls")]
#[path = "durable/postgres_tls.rs"]
mod postgres_tls;
