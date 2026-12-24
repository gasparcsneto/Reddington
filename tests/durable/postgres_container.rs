//! Disposable hosted container lab. The controlling harness owns the private network.

use super::{fixture, postgres_authority::grant_fixture_roles, request};
use postgres::{Config, NoTls};
use reddington::model::{Claim, Error, Publication};
use reddington::ports::{ExecutionEvents, ExecutionQueue, WorkflowStore};
use reddington::postgres_admission::{
    ClientCertificate, LocalWorkerSession, PostgresAdmissionStore, TcpTlsEndpoint, migrate,
};
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

const COORDINATOR: &str = "rdd_coordinator";
const ROOT: &str = "/tmp/rdd-lab";
const TCP_NAME: &str = "db.reddington.test";

fn env_value(name: &str) -> String {
    env::var(format!("REDDINGTON_LAB_{name}")).unwrap()
}

fn marker(name: &str, value: &Value) {
    fs::write(Path::new(ROOT).join(name), value.to_string()).unwrap();
}

fn await_marker(name: &str) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !Path::new(ROOT).join(name).is_file() {
        assert!(Instant::now() < deadline, "fixture barrier timed out");
        sleep(Duration::from_millis(25));
    }
}

fn emit(value: Value) {
    println!("LAB {value}");
}

fn claim_view(claim: &Claim) -> Value {
    json!({"run":claim.run_id,"epoch":claim.epoch,"attempt":claim.attempt,
        "worker":claim.worker,"node":claim.node.id,"deadline_ms":claim.deadline_ms})
}

fn original_claim() -> Claim {
    let claim: Value = serde_json::from_str(&env_value("CLAIM")).unwrap();
    let node = fixture(88)
        .node(claim["node"].as_str().unwrap())
        .unwrap()
        .clone();
    Claim {
        run_id: claim["run"].as_i64().unwrap(),
        node,
        input: request("pure", None).input,
        worker: claim["worker"].as_str().unwrap().into(),
        epoch: claim["epoch"].as_i64().unwrap(),
        attempt: claim["attempt"].as_u64().unwrap().try_into().unwrap(),
        deadline_ms: claim["deadline_ms"].as_i64().unwrap(),
    }
}

fn provision() {
    let connect = |role: &str| {
        Config::new()
            .host_path(Path::new("/var/run/postgresql"))
            .user(role)
            .dbname("postgres")
            .connect_timeout(Duration::from_secs(3))
            .connect(NoTls)
            .unwrap()
    };
    let mut admin = connect("postgres");
    let database_path: String = admin.query_one("SHOW data_directory", &[]).unwrap().get(0);
    assert_eq!(database_path, "/var/lib/postgresql/data");
    migrate(&mut connect("rdd_migration")).unwrap();
    grant_fixture_roles(&mut admin);
}

#[test]
#[ignore = "run via the private Docker network fixture"]
fn postgres_multi_container_contract() {
    let root = Path::new(ROOT);
    assert!(root.join("fixture").is_file());
    let mode = env_value("MODE");
    if mode == "provision" {
        provision();
        return;
    }

    let ca = root.join("ca.pem");
    let endpoint = TcpTlsEndpoint {
        address: env_value("ADDRESS").parse::<SocketAddr>().unwrap(),
        server_name: TCP_NAME,
        database: "postgres",
        ca_bundle: &ca,
    };
    let identity = |name: &str| -> (PathBuf, PathBuf) {
        (
            root.join(format!("{name}.pem")),
            root.join(format!("{name}.key")),
        )
    };
    let (chain, key) = identity("coordinator");
    let coordinator = ClientCertificate {
        chain: &chain,
        private_key: &key,
    };
    let open =
        || PostgresAdmissionStore::connect_tcp_tls(&endpoint, COORDINATOR, Some(&coordinator));
    let publication = || Publication {
        workflow: fixture(88),
        expected_revision: None,
    };
    let submit =
        |queue: &mut PostgresAdmissionStore, key| queue.submit(request("pure", Some(key)), 10);

    match mode.as_str() {
        "publish" => {
            assert_eq!(open().unwrap().publish(publication()).unwrap().revision, 1);
        }
        "submit" => {
            let mut queue = open().unwrap();
            marker("submit-ready", &json!(true));
            await_marker("submit-go");
            let receipt = submit(&mut queue, "same-key").unwrap();
            emit(json!({"run":receipt.run_id,"reused":receipt.reused}));
        }
        "audit" => {
            let queue = open().unwrap();
            let run = env_value("RUN").parse().unwrap();
            let events = queue.events(run, 0, 100).unwrap();
            let of = |kind| events.iter().filter(|event| event.kind == kind).count();
            assert_eq!(of("run.queued"), 1);
            assert_eq!(of("run.started"), 1);
            assert_eq!(of("step.lease_expired"), 1);
            assert_eq!(of("step.succeeded"), 2);
            assert_eq!(of("run.succeeded"), 1);
            assert_eq!(queue.stats().unwrap().succeeded, 1);
            emit(json!({"run":run,"expired":1,"completed_steps":2,"completed_runs":1}));
        }
        "interrupt" => {
            let mut queue = open().unwrap();
            let submitted = submit(&mut queue, "partition-key").unwrap();
            marker("partition-ready", &json!(true));
            await_marker("partition-cut");
            let started = Instant::now();
            assert!(matches!(
                submit(&mut queue, "partition-key"),
                Err(Error::Storage(_))
            ));
            let elapsed = started.elapsed();
            assert!(elapsed < Duration::from_secs(12));
            drop(queue);
            marker("partition-observed", &json!(true));
            await_marker("partition-restored");
            let mut reconnected = open().unwrap();
            let recovered = submit(&mut reconnected, "partition-key").unwrap();
            assert!(recovered.reused);
            assert_eq!(submitted.run_id, recovered.run_id);
            assert_eq!(
                reconnected.events(recovered.run_id, 0, 100).unwrap().len(),
                1
            );
            assert_eq!(reconnected.stats().unwrap().queued, 1);
            emit(json!({"route_lost":true,"reused":true,"elapsed_ms":elapsed.as_millis()}));
        }
        "database-recovered" => {
            let mut queue = open().unwrap();
            let completed = submit(&mut queue, "same-key").unwrap();
            let partitioned = submit(&mut queue, "partition-key").unwrap();
            let run = env_value("RUN").parse::<i64>().unwrap();
            assert_eq!(completed.run_id, run);
            assert!(completed.reused && partitioned.reused);
            let events = queue.events(run, 0, 100).unwrap();
            assert_eq!(
                events
                    .iter()
                    .filter(|event| event.kind == "run.succeeded")
                    .count(),
                1
            );
            assert_eq!(queue.events(partitioned.run_id, 0, 100).unwrap().len(), 1);
            let stats = queue.stats().unwrap();
            assert_eq!((stats.succeeded, stats.queued), (1, 1));
            emit(json!({"same_volume":true,"receipts_reused":2}));
        }
        "privileges" | "claim" | "foreign" | "takeover" | "stale" => {
            let role = env_value("ROLE");
            let (chain, key) = identity(&env_value("ID"));
            let worker = ClientCertificate {
                chain: &chain,
                private_key: &key,
            };
            if mode == "privileges" {
                assert!(matches!(
                    PostgresAdmissionStore::connect_tcp_tls(&endpoint, COORDINATOR, Some(&worker)),
                    Err(Error::Storage(_))
                ));
                assert!(matches!(
                    PostgresAdmissionStore::connect_tcp_tls(&endpoint, &role, None),
                    Err(Error::Storage(_))
                ));
                let mut worker_store =
                    PostgresAdmissionStore::connect_tcp_tls(&endpoint, &role, Some(&worker))
                        .unwrap();
                assert!(matches!(
                    submit(&mut worker_store, "worker-write"),
                    Err(Error::Storage(message)) if message.contains("42501")
                ));
                emit(
                    json!({"identity_mismatch":"rejected","missing_certificate":"rejected","direct_worker_write":"42501"}),
                );
                return;
            }
            let mut broker = LocalWorkerSession::connect_tcp_tls(
                &endpoint,
                (COORDINATOR, &coordinator),
                (&role, &worker),
            )
            .unwrap();
            match mode.as_str() {
                "claim" => {
                    marker("claim-ready", &json!(true));
                    await_marker("claim-go");
                    let claim = broker.claim().unwrap();
                    marker(
                        "claim-result",
                        &claim.as_ref().map(claim_view).unwrap_or(Value::Null),
                    );
                    if claim.is_some() {
                        sleep(Duration::from_secs(20));
                    }
                }
                "foreign" | "stale" => {
                    assert!(matches!(
                        broker.heartbeat(&original_claim()),
                        Err(Error::StaleLease)
                    ));
                }
                "takeover" => {
                    let original = original_claim();
                    let deadline = Instant::now() + Duration::from_secs(8);
                    let replacement = loop {
                        if let Some(replacement) = broker.claim().unwrap() {
                            break replacement;
                        }
                        assert!(Instant::now() < deadline, "lease did not recover");
                        sleep(Duration::from_millis(50));
                    };
                    assert_eq!(replacement.run_id, original.run_id);
                    assert_eq!(replacement.node.id, original.node.id);
                    assert_eq!(replacement.epoch, original.epoch + 1);
                    assert_eq!(replacement.attempt, original.attempt + 1);
                    assert_eq!(replacement.worker, role);
                    broker.heartbeat(&replacement).unwrap();
                    broker.finish(&replacement, &replacement.input).unwrap();
                    let successor = broker.claim().unwrap().unwrap();
                    assert_eq!(successor.run_id, original.run_id);
                    assert_ne!(successor.node.id, original.node.id);
                    broker.finish(&successor, &successor.input).unwrap();
                    emit(claim_view(&replacement));
                }
                _ => unreachable!(),
            }
        }
        _ => panic!("unknown container fixture operation"),
    }
}
