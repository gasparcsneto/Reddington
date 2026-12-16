use super::SqliteStore;
use crate::model::{Error, Payload, Publication, StartRun};
use crate::ports::{ExecutionEvents, ExecutionQueue, Failure, WorkflowStore};
use rusqlite::params;
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WAIT: Duration = Duration::from_secs(3);

thread_local! {
    static LOCK_WAIT: Cell<Option<(Sender<()>, Receiver<()>)>> = const { Cell::new(None) };
}

fn wait_for_writer(_: i32) -> bool {
    LOCK_WAIT.with(|handoff| {
        handoff.take().is_some_and(|(waiting, unlocked)| {
            waiting.send(()).is_ok() && unlocked.recv_timeout(WAIT).is_ok()
        })
    })
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "reddington-lease-clock-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn open(&self) -> SqliteStore {
        SqliteStore::open(self.0.join("store.sqlite")).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug)]
enum Operation {
    Heartbeat,
    Finish,
    Fail,
}

#[test]
fn lease_mutations_check_expiry_after_a_contended_writer_lock() {
    let fixture = Fixture::new();
    let mut owner = fixture.open();
    let workflow = serde_json::from_value(serde_json::json!({
        "schema_version": 1, "id": "lease-clock", "name": "Lease clock",
        "nodes": [{"id": "start", "kind": "manual"}], "edges": []
    }))
    .unwrap();
    owner
        .publish(Publication {
            workflow,
            expected_revision: None,
        })
        .unwrap();
    let run = owner
        .submit(
            StartRun {
                workflow_id: "lease-clock".into(),
                input: Payload::new(),
                idempotency_key: None,
                revision: None,
            },
            10,
        )
        .unwrap()
        .run_id;
    let claim = owner.claim("owner", 10).unwrap().unwrap();
    let output = serde_json::from_value(serde_json::json!({"stale": true})).unwrap();
    let view = serde_json::to_value(owner.run(run).unwrap()).unwrap();
    let events = serde_json::to_value(owner.events(run, 0, 50).unwrap()).unwrap();

    for operation in [Operation::Heartbeat, Operation::Finish, Operation::Fail] {
        let mut contender = fixture.open();
        contender
            .connection
            .busy_handler(Some(wait_for_writer))
            .unwrap();
        let lock = owner.write().unwrap();
        let clock = AtomicI64::new(claim.deadline_ms - 1);
        let (waiting, blocked) = channel();
        let (unlocked, resume) = channel();
        let result = std::thread::scope(|scope| {
            let (claim, output, clock) = (&claim, &output, &clock);
            let attempt = scope.spawn(move || {
                LOCK_WAIT.with(|handoff| handoff.set(Some((waiting, resume))));
                let authority = || clock.load(Ordering::SeqCst);
                match operation {
                    Operation::Heartbeat => contender
                        .heartbeat_with_clock(claim, &authority)
                        .map(|_| ()),
                    Operation::Finish => contender.finish_with_clock(claim, output, &authority),
                    Operation::Fail => {
                        contender.fail_with_clock(claim, Failure::InvalidOutput, &authority)
                    }
                }
            });
            blocked
                .recv_timeout(WAIT)
                .expect("the contender must reach the SQLite writer lock");
            clock.store(claim.deadline_ms, Ordering::SeqCst);
            lock.commit().unwrap();
            unlocked.send(()).unwrap();
            attempt.join().unwrap()
        });
        assert_eq!(result, Err(Error::StaleLease), "{operation:?}");
        assert_eq!(serde_json::to_value(owner.run(run).unwrap()).unwrap(), view);
        assert_eq!(
            serde_json::to_value(owner.events(run, 0, 50).unwrap()).unwrap(),
            events
        );
        let deadline: i64 = owner
            .connection
            .query_row(
                "SELECT deadline_ms FROM steps WHERE run_id=?1 AND node_id=?2",
                params![run, claim.node.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(deadline, claim.deadline_ms);
    }

    let reclaimed = owner.claim("next", claim.deadline_ms).unwrap().unwrap();
    assert!(reclaimed.epoch > claim.epoch);
    assert_eq!(reclaimed.attempt, 2);
}
