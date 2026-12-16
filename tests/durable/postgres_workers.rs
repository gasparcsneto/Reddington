//! Independent worker processes against a disposable socket-only PostgreSQL store.

use super::{client, fixture, open_port, request};
use reddington::model::LEASE_MS;
use reddington::ports::{ExecutionEvents, ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::postgres_admission::migrate;
use reddington::worker::{PureExecutor, tick};
use serde_json::{Value, json};
use std::env;
use std::fs;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

struct Worker(Child);

impl Worker {
    fn spawn(name: &str) -> Self {
        Self(
            Command::new(env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "postgres_workers::postgres_worker_child",
                ])
                .env("REDDINGTON_TEST_PG_WORKER", name)
                .spawn()
                .unwrap(),
        )
    }

    fn first_claim(&mut self, name: &str) -> Value {
        let path = marker(name);
        let stop = Instant::now() + Duration::from_secs(3);
        loop {
            assert!(
                self.0.try_wait().unwrap().is_none(),
                "{name} exited before its first claim"
            );
            if let Ok(receipt) = fs::read(&path) {
                return serde_json::from_slice(&receipt).unwrap();
            }
            assert!(
                Instant::now() < stop,
                "{name} did not report its first claim"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn marker(name: &str) -> PathBuf {
    let mut path = PathBuf::from(env::var("REDDINGTON_TEST_PG_SOCKET").unwrap());
    assert!(path.pop());
    path.join(format!("worker-{name}.claim.json"))
}

#[test]
#[ignore = "worker fixture subprocess only"]
fn postgres_worker_child() {
    let Ok(name) = env::var("REDDINGTON_TEST_PG_WORKER") else {
        return;
    };
    assert!(matches!(name.as_str(), "victim" | "survivor"));
    let mut store = open_port();
    let first = store.claim(&name, 0).unwrap().unwrap();
    let receipt = json!({"run":first.run_id,"epoch":first.epoch,"node":first.node.id,"pid":std::process::id()});
    let destination = marker(&name);
    let pending = destination.with_extension("tmp");
    fs::write(&pending, serde_json::to_vec(&receipt).unwrap()).unwrap();
    fs::rename(&pending, &destination).unwrap();
    if name == "victim" {
        thread::sleep(Duration::from_secs(15));
        panic!("fixture worker was not interrupted");
    }
    let output = PureExecutor
        .execute(&first.node, first.input.clone())
        .unwrap();
    store.finish(&first, &output, 0).unwrap();
    let stop = Instant::now() + Duration::from_secs(12);
    while store.stats().unwrap().succeeded < 2 {
        assert!(
            Instant::now() < stop,
            "worker could not finish recovered runs"
        );
        if !tick(&mut store, &PureExecutor, &name, || 0).unwrap() {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
#[ignore = "requires the disposable PostgreSQL Unix-socket harness"]
fn postgres_pure_workers_contract() {
    use reddington::model::Publication;

    let mut control = client();
    migrate(&mut control).unwrap();
    let mut store = open_port();
    store
        .publish(Publication {
            workflow: fixture(10),
            expected_revision: None,
        })
        .unwrap();
    let original = store
        .submit(request("pure", Some("recover-worker")), 0)
        .unwrap()
        .run_id;
    let independent = store
        .submit(request("pure", Some("parallel-worker")), 1)
        .unwrap()
        .run_id;

    let mut victim = Worker::spawn("victim");
    let victim_claim = victim.first_claim("victim");
    let mut survivor = Worker::spawn("survivor");
    let survivor_claim = survivor.first_claim("survivor");
    assert_ne!(victim_claim["pid"], survivor_claim["pid"]);
    assert_eq!(victim_claim["run"], original);
    assert_eq!(survivor_claim["run"], independent);
    assert_eq!(victim_claim["node"], "start");
    assert_eq!(survivor_claim["node"], "start");
    assert_eq!(victim_claim["epoch"], 1);
    assert_eq!(survivor_claim["epoch"], 1);

    let stopped_at = Instant::now();
    victim.0.kill().unwrap();
    assert_eq!(victim.0.wait().unwrap().signal(), Some(9));
    let stop = stopped_at + Duration::from_secs(8);
    let recovery = loop {
        let view = store.run(original).unwrap();
        if view.state == "succeeded" {
            break (stopped_at.elapsed(), view);
        }
        assert!(
            Instant::now() < stop,
            "run did not recover after process loss"
        );
        thread::sleep(Duration::from_millis(20));
    };

    let (recovered, view) = recovery;
    assert_eq!(view.output["result"]["result"], 10);
    let start = view
        .steps
        .iter()
        .find(|step| step.node_id == "start")
        .unwrap();
    assert_eq!(start.attempt, 2);
    let epoch: i64 = control
        .query_one(
            "SELECT epoch FROM reddington_pure.steps WHERE run_id=$1 AND node_id='start'",
            &[&original],
        )
        .unwrap()
        .get(0);
    assert_eq!(epoch, 2);
    let other = store.run(independent).unwrap();
    assert_eq!(other.state, "succeeded");
    assert_eq!(
        other
            .steps
            .iter()
            .find(|step| step.node_id == "start")
            .unwrap()
            .attempt,
        1
    );
    let events = store.events(original, 0, 30).unwrap();
    let owners = events
        .iter()
        .filter(|e| e.kind == "step.claimed" && e.node_id.as_deref() == Some("start"))
        .map(|e| e.worker.as_deref().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(owners, ["victim", "survivor"]);
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "step.lease_expired")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| e.kind == "step.succeeded" && e.node_id.as_deref() == Some("start"))
            .count(),
        1
    );
    assert_eq!(events.last().unwrap().kind, "run.succeeded");
    let stop = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(status) = survivor.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "survivor failed after finishing both runs"
            );
            break;
        }
        assert!(Instant::now() < stop, "survivor did not shut down");
        thread::sleep(Duration::from_millis(10));
    }
    println!(
        "RECOVERY_RESULT {}",
        json!({
            "configured_lease_ms": LEASE_MS,
            "interruption_to_durable_completion_ms": recovered.as_millis(),
            "workers":2,
            "recovered_attempt":start.attempt,
        "recovered_epoch":epoch,
            "completed_runs":2,
            "expired_leases":1,
        })
    );
}
