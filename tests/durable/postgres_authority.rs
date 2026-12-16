//! Real, separately authenticated PostgreSQL roles in the disposable authority fixture.

use super::{client, client_as, fixture, request};
use postgres::Client;
use reddington::model::{Error, Publication};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use reddington::postgres_admission::{LocalWorkerSession, PostgresAdmissionStore, migrate};
use std::env;
use std::path::Path;

const MIGRATION: &str = "rdd_migration";
const COORDINATOR: &str = "rdd_coordinator";
const WORKER: &str = "rdd_worker";

fn connect(role: &str) -> Client {
    let mut db = client_as(role);
    let row = db
        .query_one("SELECT session_user::text,current_user::text", &[])
        .unwrap();
    assert_eq!(row.get::<_, String>(0), role);
    assert_eq!(row.get::<_, String>(1), role);
    let path: String = db.query_one("SHOW search_path", &[]).unwrap().get(0);
    assert_eq!(path, "pg_catalog, reddington_pure");
    let inherits: bool = db
        .query_one(
            "SELECT rolinherit FROM pg_catalog.pg_roles WHERE rolname=session_user",
            &[],
        )
        .unwrap()
        .get(0);
    assert!(!inherits);
    db
}

fn permission_denied(db: &mut Client, sql: &str) {
    let error = db.batch_execute(sql).unwrap_err();
    assert_eq!(error.code().unwrap().code(), "42501");
}

fn adapter_access_denied(error: Error) {
    assert_eq!(
        error,
        Error::Storage("PostgreSQL queue operation failed (42501)".into())
    );
}

fn grant_fixture_roles(admin: &mut Client) {
    admin.batch_execute(
        "GRANT USAGE ON SCHEMA reddington_pure TO rdd_coordinator,rdd_worker,rdd_worker_second;
         GRANT SELECT ON ALL TABLES IN SCHEMA reddington_pure TO rdd_coordinator,rdd_worker,rdd_worker_second;
         GRANT UPDATE(singleton) ON reddington_pure.metadata TO rdd_coordinator;
         GRANT INSERT,UPDATE ON reddington_pure.workflows,reddington_pure.runs,reddington_pure.steps TO rdd_coordinator;
         GRANT INSERT ON reddington_pure.revisions,reddington_pure.events TO rdd_coordinator;
         GRANT USAGE ON ALL SEQUENCES IN SCHEMA reddington_pure TO rdd_coordinator;",
    ).unwrap();
}

#[test]
#[ignore = "requires the authorization profile of the disposable PostgreSQL socket harness"]
fn postgres_pure_authority_contract() {
    let mut admin = client();
    let host = env::var("REDDINGTON_TEST_PG_SOCKET").unwrap();
    let host = Path::new(&host);
    let port = env::var("REDDINGTON_TEST_PG_PORT")
        .unwrap()
        .parse()
        .unwrap();

    let mut migration = connect(MIGRATION);
    migrate(&mut migration).unwrap();
    let owner: String = admin.query_one(
        "SELECT pg_catalog.pg_get_userbyid(nspowner) FROM pg_catalog.pg_namespace WHERE nspname='reddington_pure'",
        &[],
    ).unwrap().get(0);
    assert_eq!(owner, MIGRATION);
    grant_fixture_roles(&mut admin);

    let count: i64 = admin
        .query_one(
            "SELECT count(*) FROM pg_catalog.pg_namespace n,
         LATERAL pg_catalog.aclexplode(COALESCE(n.nspacl,pg_catalog.acldefault('n',n.nspowner))) a
         WHERE n.nspname IN ('public','reddington_pure') AND a.grantee=0",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 0);
    let mut coordinator = connect(COORDINATOR);
    let mut worker = connect(WORKER);
    for db in [&mut coordinator, &mut worker] {
        permission_denied(db, "CREATE TABLE reddington_pure.rejected(x int)");
        permission_denied(db, "SET ROLE rdd_migration");
        permission_denied(db, "CREATE TEMPORARY TABLE denied_temp(x int)");
        permission_denied(db, "SELECT * FROM rdd_private.hidden");
        permission_denied(db, "UPDATE reddington_pure.metadata SET version=999");
        let inherited: bool = db.query_one(
            "SELECT pg_catalog.pg_has_role(session_user,'rdd_migration','MEMBER') OR
                    pg_catalog.pg_has_role(session_user,'rdd_coordinator','USAGE') AND session_user='rdd_worker'",
            &[],
        ).unwrap().get(0);
        assert!(!inherited);
    }
    permission_denied(&mut worker, "SET ROLE rdd_coordinator");
    permission_denied(&mut worker, "SET SESSION AUTHORIZATION rdd_coordinator");
    permission_denied(
        &mut worker,
        "ALTER SCHEMA reddington_pure RENAME TO forbidden",
    );

    coordinator
        .batch_execute(
            "CREATE TABLE rdd_shadow.runs(dummy int);
         INSERT INTO rdd_shadow.runs VALUES(17);
         SET search_path=rdd_shadow,pg_catalog;",
        )
        .unwrap();
    let mut coordinator = PostgresAdmissionStore::attach(coordinator).unwrap();
    let mut worker = PostgresAdmissionStore::attach(worker).unwrap();
    let publication = Publication {
        workflow: fixture(20),
        expected_revision: None,
    };
    adapter_access_denied(worker.publish(publication.clone()).unwrap_err());
    coordinator.publish(publication).unwrap();
    let admitted = coordinator
        .submit(request("pure", Some("authority")), 0)
        .unwrap();
    assert_eq!(coordinator.stats().unwrap().queued, 1);
    assert_eq!(worker.run(admitted.run_id).unwrap().state, "queued");
    adapter_access_denied(worker.cancel(admitted.run_id, 1).unwrap_err());
    adapter_access_denied(worker.claim(WORKER, 1).unwrap_err());
    let claim = coordinator.claim(COORDINATOR, 1).unwrap().unwrap();
    adapter_access_denied(worker.finish(&claim, &claim.input, 1).unwrap_err());
    assert_eq!(worker.run(admitted.run_id).unwrap().state, "running");
    assert_eq!(
        coordinator.cancel(admitted.run_id, 2).unwrap().state,
        "cancelled"
    );
    assert_eq!(worker.stats().unwrap().cancelled, 1);

    let startup = PostgresAdmissionStore::connect_unix(host, port, "postgres", WORKER).unwrap();
    assert_eq!(startup.stats().unwrap().cancelled, 1);
    let invalid = PostgresAdmissionStore::connect_unix(
        &host.join("missing"),
        port,
        "postgres",
        "synthetic-startup-secret",
    );
    let Err(error) = invalid else {
        panic!("explicit invalid PostgreSQL configuration started")
    };
    assert_eq!(
        error,
        Error::Storage("PostgreSQL queue operation failed".into())
    );
    assert!(!error.to_string().contains("synthetic-startup-secret"));
}

#[test]
#[ignore = "requires the authorization profile of the disposable PostgreSQL socket harness"]
fn postgres_pure_identity_contract() {
    let mut admin = client();
    migrate(&mut connect(MIGRATION)).unwrap();
    grant_fixture_roles(&mut admin);
    drop(admin);
    let host = env::var("REDDINGTON_TEST_PG_SOCKET").unwrap();
    let host = Path::new(&host);
    let port = env::var("REDDINGTON_TEST_PG_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let open = |worker| LocalWorkerSession::connect(host, port, "postgres", COORDINATOR, worker);
    assert!(matches!(open(COORDINATOR), Err(Error::Forbidden)));
    let mut first = open(WORKER).unwrap();
    let mut second = open("rdd_worker_second").unwrap();
    let mut queue = PostgresAdmissionStore::attach(connect(COORDINATOR)).unwrap();
    let mut admin = client();
    queue
        .publish(Publication {
            workflow: fixture(10),
            expected_revision: None,
        })
        .unwrap();
    let left = queue
        .submit(request("pure", Some("first-principal")), 0)
        .unwrap();
    let right = queue
        .submit(request("pure", Some("second-principal")), 1)
        .unwrap();

    let claimed = first.claim().unwrap().unwrap();
    let second_claim = second.claim().unwrap().unwrap();
    assert_eq!(claimed.run_id, left.run_id);
    assert_eq!(second_claim.run_id, right.run_id);
    let before = queue.events(left.run_id, 0, 20).unwrap().len();
    let mut label = claimed.clone();
    label.worker = second_claim.worker.clone();
    assert_eq!(second.heartbeat(&label), Err(Error::StaleLease));
    assert_eq!(second.finish(&label, &label.input), Err(Error::StaleLease));
    assert_eq!(
        second.fail(&label, Failure::Transient),
        Err(Error::StaleLease)
    );
    assert_eq!(queue.heartbeat(&claimed, 0), Err(Error::StaleLease));
    assert_eq!(queue.events(left.run_id, 0, 20).unwrap().len(), before);
    let slot = admin.query_one(
        "SELECT worker_principal,deadline_ms,output FROM reddington_pure.steps WHERE run_id=$1 AND node_id='start'",
        &[&left.run_id],
    ).unwrap();
    assert_eq!(slot.get::<_, String>(0), WORKER);
    assert_eq!(slot.get::<_, i64>(1), claimed.deadline_ms);
    assert_eq!(slot.get::<_, Option<String>>(2), None);

    assert!(first.heartbeat(&label).unwrap() >= claimed.deadline_ms);
    first.finish(&label, &label.input).unwrap();
    let successor = first.claim().unwrap().unwrap();
    first.finish(&successor, &successor.input).unwrap();
    assert_eq!(queue.run(left.run_id).unwrap().state, "succeeded");
    second.fail(&second_claim, Failure::InvalidOutput).unwrap();
    assert_eq!(queue.run(right.run_id).unwrap().state, "dead_letter");
    assert_eq!(
        first.finish(&claimed, &claimed.input),
        Err(Error::StaleLease)
    );

    admin
        .batch_execute("REVOKE rdd_worker_lease FROM rdd_worker")
        .unwrap();
    assert!(matches!(first.claim(), Err(Error::Forbidden)));
}
