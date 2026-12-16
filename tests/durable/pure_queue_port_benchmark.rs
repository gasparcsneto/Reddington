//! A bounded, opt-in end-to-end workload for both durable Rust queue ports.

use super::{client, fixture};
use reddington::model::{MAX_OPEN_RUNS, Node, NodeKind, Payload, Publication, StartRun};
use reddington::ports::{ExecutionEvents, ExecutionQueue, Failure, NodeExecutor, WorkflowStore};
use reddington::postgres_admission::{PostgresAdmissionStore, migrate};
use reddington::sqlite::SqliteStore;
use reddington::worker::{PureExecutor, tick};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::Path;
use std::sync::Barrier;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct MeasuredExecutor {
    job: Cell<Option<usize>>,
}

impl NodeExecutor for MeasuredExecutor {
    fn execute(&self, node: &Node, input: Payload) -> Result<Payload, Failure> {
        if node.kind == NodeKind::Set {
            self.job.set(Some(input["job"].as_u64().unwrap() as usize));
        }
        PureExecutor.execute(node, input)
    }
}

fn resource_snapshot(pid: u32) -> Option<(u64, u64)> {
    let root = Path::new("/proc").join(pid.to_string());
    let stat = fs::read_to_string(root.join("stat")).ok()?;
    let status = fs::read_to_string(root.join("status")).ok()?;
    let fields = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .collect::<Vec<_>>();
    let cpu = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
    let rss = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    Some((cpu, rss))
}

fn process_resources(pids: impl IntoIterator<Item = u32>) -> Option<BTreeMap<u32, (u64, u64)>> {
    pids.into_iter()
        .map(|pid| Some((pid, resource_snapshot(pid)?)))
        .collect()
}

fn resource_delta(
    before: Option<BTreeMap<u32, (u64, u64)>>,
    after: Option<BTreeMap<u32, (u64, u64)>>,
) -> Option<Value> {
    let before = before?;
    let after = after?;
    if before.keys().ne(after.keys()) {
        return None;
    }
    let cpu = after.iter().try_fold(0, |total, (pid, (ticks, _))| {
        ticks.checked_sub(before[pid].0).map(|delta| total + delta)
    })?;
    Some(json!({
        "cpu_ticks":cpu,
        "rss_before_kib":before.values().map(|sample|sample.1).sum::<u64>(),
        "rss_after_kib":after.values().map(|sample|sample.1).sum::<u64>(),
        "processes":before.len(),
    }))
}

fn server_resources(observer: &mut postgres::Client) -> Option<BTreeMap<u32, (u64, u64)>> {
    let parent = Path::new(&env::var("REDDINGTON_TEST_PG_SOCKET").ok()?)
        .parent()?
        .join("data/postmaster.pid");
    let pid = fs::read_to_string(parent)
        .ok()?
        .lines()
        .next()?
        .parse::<u32>()
        .ok()?;
    let mut pids = observer
        .query(
            "SELECT pid FROM pg_stat_activity WHERE pid IS NOT NULL",
            &[],
        )
        .ok()?
        .into_iter()
        .map(|row| row.get::<_, i32>(0) as u32)
        .collect::<BTreeSet<_>>();
    pids.insert(pid);
    process_resources(pids)
}

fn measure<S>(
    mut observer: S,
    stores: Vec<S>,
    jobs: usize,
    mut server_metrics: impl FnMut() -> Option<BTreeMap<u32, (u64, u64)>>,
) -> Value
where
    S: WorkflowStore + ExecutionQueue + ExecutionEvents + Send,
{
    observer
        .publish(Publication {
            workflow: fixture(20),
            expected_revision: None,
        })
        .unwrap();
    let workers = stores.len();
    let client_before = process_resources([std::process::id()]);
    let server_before = server_metrics();

    let mut admitted = Vec::with_capacity(jobs);
    for job in 0..jobs {
        let input = serde_json::from_value(json!({"job":job, "payload":"x".repeat(128)})).unwrap();
        let request = StartRun {
            workflow_id: "pure".into(),
            input,
            idempotency_key: None,
            revision: None,
        };
        let before = Instant::now();
        let receipt = observer.submit(request, now_ms()).unwrap();
        admitted.push((receipt.run_id, before, before.elapsed().as_secs_f64()));
    }

    let barrier = Barrier::new(workers + 1);
    let (drained, finished) = std::thread::scope(|scope| {
        let mut threads = Vec::with_capacity(workers);
        for (index, mut store) in stores.into_iter().enumerate() {
            let barrier = &barrier;
            threads.push(scope.spawn(move || {
                let executor = MeasuredExecutor {
                    job: Cell::new(None),
                };
                let worker = format!("bench-{index}");
                let mut completions = Vec::new();
                barrier.wait();
                while tick(&mut store, &executor, &worker, now_ms).unwrap() {
                    if let Some(job) = executor.job.take() {
                        completions.push((job, Instant::now()));
                    }
                }
                (store, completions)
            }));
        }
        let starts = Instant::now();
        barrier.wait();
        let drained = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        (drained, starts.elapsed().as_secs_f64())
    });
    let client_resources = resource_delta(client_before, process_resources([std::process::id()]));
    let server_resources = resource_delta(server_before, server_metrics());

    let completed = drained
        .iter()
        .flat_map(|(_, rows)| rows.iter().copied())
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        drained.iter().map(|(_, rows)| rows.len()).sum::<usize>(),
        jobs
    );
    assert_eq!(completed.len(), jobs);
    let mut admission = Vec::with_capacity(jobs);
    let mut total_latency = Vec::with_capacity(jobs);
    for (job, (run, start, duration)) in admitted.into_iter().enumerate() {
        let run_view = observer.run(run).unwrap();
        assert_eq!(run_view.state, "succeeded");
        assert_eq!(run_view.output["result"]["job"], job);
        assert_eq!(run_view.output["result"]["result"], 20);
        assert_eq!(
            run_view
                .steps
                .iter()
                .map(|step| step.attempt)
                .collect::<Vec<_>>(),
            [1, 1]
        );
        let events = observer.events(run, 0, 20).unwrap();
        assert_eq!(events.len(), 7);
        assert_eq!(events.first().unwrap().kind, "run.queued");
        assert_eq!(events.last().unwrap().kind, "run.succeeded");
        admission.push(duration);
        total_latency.push(completed[&job].duration_since(start).as_secs_f64());
    }
    json!({
        "jobs":jobs, "workers":workers, "verified_events":jobs*7,
        "admission_seconds":admission,
        "submission_to_terminal_seconds":total_latency,
        "jobs_per_second":jobs as f64/finished,
        "client_resources":client_resources,
        "postgresql_resources":server_resources,
    })
}

#[test]
#[ignore = "bounded benchmark only; use the pure port benchmark harness"]
fn pure_queue_port_runtime_benchmark() {
    let jobs = env::var("REDDINGTON_BENCH_JOBS")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let workers = env::var("REDDINGTON_BENCH_WORKERS")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!((2..=MAX_OPEN_RUNS as usize).contains(&jobs) && (1..=4).contains(&workers));
    let result = match env::var("REDDINGTON_BENCH_BACKEND").unwrap().as_str() {
        "sqlite" => {
            let scratch = env::var("REDDINGTON_BENCH_SQLITE_DIR").unwrap();
            let path = Path::new(&scratch).join("pure.sqlite");
            assert!(Path::new(&scratch).is_absolute());
            let observer = SqliteStore::open(&path).unwrap();
            let stores = (0..workers)
                .map(|_| SqliteStore::open(&path).unwrap())
                .collect();
            measure(observer, stores, jobs, || None)
        }
        "postgres" => {
            let mut control = client();
            migrate(&mut control).unwrap();
            let observer = PostgresAdmissionStore::attach(client()).unwrap();
            let stores = (0..workers)
                .map(|_| PostgresAdmissionStore::attach(client()).unwrap())
                .collect();
            measure(observer, stores, jobs, || server_resources(&mut control))
        }
        backend => panic!("unsupported synthetic benchmark backend {backend}"),
    };
    println!("QUEUE_PORT_RESULT {result}");
}
