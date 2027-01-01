//! Disposable hosted container lab. The controlling harness owns the private network.

use super::{fixture, postgres_authority::grant_fixture_roles, request};
use postgres::{Config, NoTls};
use reddington::model::{Claim, Error, MAX_OPEN_RUNS, Publication};
use reddington::ports::{ExecutionEvents, ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::postgres_admission::{
    ClientCertificate, LocalWorkerSession, PostgresAdmissionStore, TcpTlsEndpoint, migrate,
};
use reddington::worker::PureExecutor;
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const COORDINATOR: &str = "rdd_coordinator";
const ROOT: &str = "/tmp/rdd-lab";
const TCP_NAME: &str = "db.reddington.test";

fn env_value(name: &str) -> String {
    env::var(format!("REDDINGTON_LAB_{name}")).unwrap()
}

fn lab_root() -> PathBuf {
    env::var_os("REDDINGTON_LAB_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(ROOT))
}

fn marker(name: &str, value: &Value) {
    let destination = lab_root().join(name);
    let pending = destination.with_extension("tmp");
    fs::write(&pending, value.to_string()).unwrap();
    fs::rename(pending, destination).unwrap();
}

fn await_marker(name: &str) {
    let path = lab_root().join(name);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !path.is_file() {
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
    let root = lab_root();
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
    let submit = |queue: &mut PostgresAdmissionStore, key: &str| {
        queue.submit(request("pure", Some(key)), 10)
    };

    match mode.as_str() {
        "publish" => {
            assert_eq!(open().unwrap().publish(publication()).unwrap().revision, 1);
        }
        "h1-seed" => {
            let profile: usize = env_value("ROUND").parse().unwrap();
            let count = [2, 4, 8][profile];
            let mut queue = open().unwrap();
            let mut admissions = Vec::with_capacity(count);
            let started = Instant::now();
            for index in 0..count {
                let now = Instant::now();
                let admitted_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_millis();
                let receipt = queue
                    .submit(
                        request("pure", Some(&format!("h1-{profile}-{index}"))),
                        i64::try_from(admitted_ms).unwrap(),
                    )
                    .unwrap();
                assert!(!receipt.reused);
                admissions
                    .push(json!({"run":receipt.run_id,"elapsed_us":now.elapsed().as_micros()}));
            }
            emit(json!({"admissions":admissions,"seed_us":started.elapsed().as_micros()}));
        }
        "h1-audit" => {
            let queue = open().unwrap();
            let runs: Vec<i64> = serde_json::from_str(&env_value("RUNS")).unwrap();
            assert!([2, 4, 8].contains(&runs.len()));
            let mut completion_ms = Vec::with_capacity(runs.len());
            for run in &runs {
                let view = queue.run(*run).unwrap();
                assert_eq!(view.state, "succeeded");
                let elapsed_ms = view.finished_ms.unwrap() - view.created_ms;
                assert!(elapsed_ms >= 0);
                completion_ms.push(elapsed_ms);
                let events = queue.events(*run, 0, 100).unwrap();
                let of = |kind| events.iter().filter(|event| event.kind == kind).count();
                assert_eq!(of("run.queued"), 1);
                assert_eq!(of("run.started"), 1);
                assert_eq!(of("step.lease_expired"), 0);
                assert_eq!(of("step.succeeded"), 2);
                assert_eq!(of("run.succeeded"), 1);
            }
            emit(
                json!({"completed_runs":runs.len(),"completed_steps":runs.len()*2,
                        "completion_ms":completion_ms}),
            );
        }
        "case-submit" | "case-hold" | "case-replay" => {
            let key = env_value("KEY");
            let receipt = submit(&mut open().unwrap(), &key).unwrap();
            assert_eq!(receipt.reused, mode == "case-replay");
            let report = json!({"run":receipt.run_id,"reused":receipt.reused});
            if mode == "case-hold" {
                marker("case-ready", &report);
                await_marker("case-go");
            } else {
                emit(report);
            }
        }
        "case-audit" | "case-snapshot" => {
            let queue = open().unwrap();
            let run = env_value("RUN").parse::<i64>().unwrap();
            let view = queue.run(run).unwrap();
            let events = queue.events(run, 0, 100).unwrap();
            if mode == "case-snapshot" {
                emit(json!({"run":view,"events":events}));
                return;
            }
            let expired = env_value("EXPIRED").parse::<usize>().unwrap();
            let of = |kind| events.iter().filter(|event| event.kind == kind).count();
            assert_eq!(view.state, "succeeded");
            assert_eq!(of("run.queued"), 1);
            assert_eq!(of("run.started"), 1);
            assert_eq!(of("step.lease_expired"), expired);
            assert_eq!(of("step.succeeded"), 2);
            assert_eq!(of("run.succeeded"), 1);
            emit(json!({"events":events.len(),"leases_expired":expired,"steps_committed":2}));
        }
        "case-unavailable" => {
            let started = Instant::now();
            assert!(matches!(open(), Err(Error::Storage(_))));
            let elapsed = started.elapsed();
            assert!(elapsed < Duration::from_secs(12));
            emit(json!({"connection_refused_ms":elapsed.as_millis()}));
        }
        "case-stats" => {
            let counts = open().unwrap().stats().unwrap();
            emit(
                json!({"queued":counts.queued,"running":counts.running,"succeeded":counts.succeeded}),
            );
        }
        "case-fill" => {
            let prefix = env_value("KEY");
            let mut queue = open().unwrap();
            assert_eq!(queue.stats().unwrap().queued, 0);
            for index in 0..MAX_OPEN_RUNS {
                let receipt = submit(&mut queue, &format!("{prefix}-{index}")).unwrap();
                assert!(!receipt.reused);
            }
            assert_eq!(queue.stats().unwrap().queued, MAX_OPEN_RUNS);
            emit(json!({"capacity":MAX_OPEN_RUNS}));
        }
        "case-capacity" => {
            let prefix = env_value("KEY");
            let mut queue = open().unwrap();
            assert!(matches!(
                submit(&mut queue, &format!("{prefix}-overflow")),
                Err(Error::Capacity)
            ));
            assert!(submit(&mut queue, &format!("{prefix}-0")).unwrap().reused);
            assert_eq!(queue.stats().unwrap().queued, MAX_OPEN_RUNS);
            emit(json!({"capacity_rejected":true,"replay_reused":true}));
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
        "privileges" | "claim" | "foreign" | "takeover" | "stale" | "h1-worker" | "case-claim"
        | "case-route" | "case-drain" | "case-free-slot" | "case-revoked" => {
            let role = env_value("ROLE");
            let (chain, key) = identity(&env_value("ID"));
            let worker = ClientCertificate {
                chain: &chain,
                private_key: &key,
            };
            if mode == "case-revoked" {
                assert!(matches!(
                    PostgresAdmissionStore::connect_tcp_tls(&endpoint, &role, Some(&worker)),
                    Err(Error::Storage(_))
                ));
                emit(json!({"revoked_identity_refused":true}));
                return;
            }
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
                "h1-worker" => {
                    let mut claim = broker
                        .claim()
                        .unwrap()
                        .expect("load must offer both hosts work");
                    assert_eq!(claim.worker, role);
                    assert_eq!(claim.epoch, 1);
                    marker("h1-claimed", &claim_view(&claim));
                    await_marker("h1-go");
                    let mut completed = 0;
                    loop {
                        let output = PureExecutor
                            .execute(&claim.node, claim.input.clone())
                            .unwrap();
                        broker.finish(&claim, &output).unwrap();
                        completed += 1;
                        assert!(completed <= 16);
                        let Some(next) = broker.claim().unwrap() else {
                            break;
                        };
                        assert_eq!(next.epoch, 1);
                        claim = next;
                    }
                    emit(json!({"completed_steps":completed}));
                }
                "case-claim" | "case-route" => {
                    let claim = broker
                        .claim()
                        .unwrap()
                        .expect("expected active worker lease");
                    assert_eq!(claim.run_id, env_value("RUN").parse::<i64>().unwrap());
                    marker("case-ready", &claim_view(&claim));
                    await_marker("case-go");
                    if mode == "case-route" {
                        let started = Instant::now();
                        assert!(matches!(broker.heartbeat(&claim), Err(Error::Storage(_))));
                        let elapsed = started.elapsed();
                        assert!(elapsed < Duration::from_secs(12));
                        emit(
                            json!({"claim":claim_view(&claim),"route_error_ms":elapsed.as_millis()}),
                        );
                    } else {
                        broker.finish(&claim, &claim.input).unwrap();
                        emit(json!({"steps_committed":1}));
                    }
                }
                "case-drain" | "case-free-slot" => {
                    let (limit, queue_probe) = if mode == "case-free-slot" {
                        let queue = open().unwrap();
                        let counts = queue.stats().unwrap();
                        assert_eq!(counts.queued + counts.running, MAX_OPEN_RUNS);
                        (MAX_OPEN_RUNS * 2, Some(queue))
                    } else {
                        let limit = env_value("LIMIT").parse::<u32>().unwrap();
                        assert!((1..=MAX_OPEN_RUNS * 2).contains(&limit));
                        (limit, None)
                    };
                    let mut completed = 0;
                    while completed < limit {
                        let Some(claim) = broker.claim().unwrap() else {
                            break;
                        };
                        let output = PureExecutor
                            .execute(&claim.node, claim.input.clone())
                            .unwrap();
                        broker.finish(&claim, &output).unwrap();
                        completed += 1;
                        if let Some(queue) = &queue_probe {
                            let counts = queue.stats().unwrap();
                            if counts.queued + counts.running < MAX_OPEN_RUNS {
                                assert_eq!(counts.queued + counts.running, MAX_OPEN_RUNS - 1);
                                emit(json!({"completed_steps":completed}));
                                return;
                            }
                        }
                    }
                    assert!(queue_probe.is_none(), "no run freed a capacity slot");
                    assert_eq!(completed, limit);
                    emit(json!({"completed_steps":completed}));
                }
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
                    emit(json!({"stale_lease_refused":true}));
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
