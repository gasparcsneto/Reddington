#![cfg(all(feature = "postgres-experimental", unix))]

use postgres::config::SslMode;
use postgres::{Client, Config, NoTls};
use reddington::model::{Error, MAX_OPEN_RUNS, Publication, StartRun, Workflow};
use reddington::ports::{ExecutionEvents, WorkflowStore};
use reddington::postgres_admission::{PostgresAdmissionStore, migrate};
use serde_json::json;
use std::env;
use std::path::Path;
use std::sync::Barrier;
use std::time::Duration;

fn client() -> Client {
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
    let mut client = Config::new()
        .host_path(socket)
        .port(
            env::var("REDDINGTON_TEST_PG_PORT")
                .unwrap()
                .parse()
                .unwrap(),
        )
        .user(&env::var("REDDINGTON_TEST_PG_ROLE").unwrap())
        .dbname(&env::var("REDDINGTON_TEST_PG_DATABASE").unwrap())
        .ssl_mode(SslMode::Disable)
        .connect_timeout(Duration::from_secs(3))
        .options("-c statement_timeout=5000 -c lock_timeout=2500")
        .connect(NoTls)
        .unwrap();
    let listeners: String = client
        .query_one("SHOW listen_addresses", &[])
        .unwrap()
        .get(0);
    let data: String = client.query_one("SHOW data_directory", &[]).unwrap().get(0);
    assert!(listeners.is_empty());
    assert_eq!(Path::new(&data), root.join("data"));
    client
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
