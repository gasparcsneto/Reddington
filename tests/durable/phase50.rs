//! Adversarial tests of the worker-to-server token relay: fencing by attempt,
//! bounded storage, exact completion, retention and what a purge leaves behind.
use super::{Database, admission, publish};
use reddington::model::Claim;
use reddington::ports::{ExecutionQueue, Failure};
use reddington::run_token_relay::{
    Appended, Chunk, KIND_ABANDON, KIND_BEGIN, KIND_DELTA, KIND_DONE, KIND_GAP,
};
use reddington::sqlite::SqliteStore;

const ROOM: usize = 1 << 20;

fn chunk(claim: &Claim, kind: &'static str, text: &str) -> Chunk {
    Chunk {
        run_id: claim.run_id,
        node_id: claim.node.id.clone(),
        epoch: claim.epoch,
        kind,
        text: text.into(),
    }
}

fn relayed(store: &SqliteStore) -> Vec<(i64, String, String)> {
    store
        .run_token_chunks_after(0, 10_000)
        .unwrap()
        .into_iter()
        .map(|row| (row.epoch, row.kind, row.text))
        .collect()
}

/// A fresh database with one run whose first step is claimed by `w-old` at time 1000.
fn claimed() -> (Database, SqliteStore, Claim) {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 5, None);
    store.submit(admission(None), 1_000).unwrap();
    let claim = store.claim("w-old", 1_000).unwrap().unwrap();
    (path, store, claim)
}

/// The worker lost its lease and another took the step over. Nothing the old
/// worker sends afterwards is stored: not text, not a new `begin`, and not the
/// markers that would end or flag the attempt that replaced it.
#[test]
fn a_worker_that_was_overtaken_cannot_write_into_the_new_attempt() {
    let (path, mut old, stale) = claimed();
    let mut new = path.open();
    old.append_run_token_chunks(
        &[
            chunk(&stale, KIND_BEGIN, ""),
            chunk(&stale, KIND_DELTA, "before "),
        ],
        ROOM,
        1_001,
    )
    .unwrap();
    let current = new.claim("w-new", stale.deadline_ms).unwrap().unwrap();
    assert!(current.epoch > stale.epoch);
    let now = stale.deadline_ms + 1;
    new.append_run_token_chunks(
        &[
            chunk(&current, KIND_BEGIN, ""),
            chunk(&current, KIND_DELTA, "fresh "),
        ],
        ROOM,
        now,
    )
    .unwrap();
    let refused = old
        .append_run_token_chunks(
            &[
                chunk(&stale, KIND_DELTA, "STALE TEXT "),
                chunk(&stale, KIND_BEGIN, ""),
                chunk(&stale, KIND_GAP, "10"),
                chunk(&stale, KIND_DONE, ""),
                chunk(&stale, KIND_ABANDON, ""),
            ],
            ROOM,
            now + 1,
        )
        .unwrap();
    assert_eq!(
        refused,
        Appended {
            stored: 0,
            stale: 5,
            dropped_bytes: 0
        }
    );
    new.append_run_token_chunks(
        &[
            chunk(&current, KIND_DELTA, "text"),
            chunk(&current, KIND_DONE, ""),
        ],
        ROOM,
        now + 2,
    )
    .unwrap();
    assert_eq!(
        relayed(&new),
        vec![
            (stale.epoch, "begin".into(), String::new()),
            (stale.epoch, "delta".into(), "before ".into()),
            (current.epoch, "begin".into(), String::new()),
            (current.epoch, "delta".into(), "fresh ".into()),
            (current.epoch, "delta".into(), "text".into()),
            (current.epoch, "done".into(), String::new()),
        ]
    );
}

/// A lease that expired is no longer an authorization, even before anyone
/// takes the step over. The attempt may still say that it ended.
#[test]
fn an_expired_lease_stops_text_but_not_the_end_marker() {
    let (_path, mut store, claim) = claimed();
    let live = store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_BEGIN, ""),
                chunk(&claim, KIND_DELTA, "in time"),
            ],
            ROOM,
            claim.deadline_ms - 1,
        )
        .unwrap();
    assert_eq!((live.stored, live.stale), (2, 0));
    let late = store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_DELTA, "too late"),
                chunk(&claim, KIND_ABANDON, ""),
            ],
            ROOM,
            claim.deadline_ms,
        )
        .unwrap();
    assert_eq!((late.stored, late.stale), (1, 1));
    let kinds: Vec<_> = relayed(&store)
        .into_iter()
        .map(|row| (row.1, row.2))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("begin".into(), String::new()),
            ("delta".into(), "in time".into()),
            ("abandon".into(), String::new())
        ]
    );
}

/// A cancelled run takes no more text; a resumed or retried step is a new
/// attempt, and the old one cannot follow it there.
#[test]
fn cancel_and_retry_close_the_attempt_to_text() {
    // Cancelled.
    let (_path, mut store, claim) = claimed();
    store.cancel(claim.run_id, 1_010).unwrap();
    let after_cancel = store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_DELTA, "after cancel"),
                chunk(&claim, KIND_ABANDON, ""),
            ],
            ROOM,
            1_011,
        )
        .unwrap();
    assert_eq!((after_cancel.stored, after_cancel.stale), (1, 1));
    assert_eq!(relayed(&store).len(), 1);

    // Failed and waiting for its retry, then retried by another worker.
    let (path, mut first, attempt) = claimed();
    first.fail(&attempt, Failure::Transient, 1_010).unwrap();
    let waiting = first
        .append_run_token_chunks(
            &[chunk(&attempt, KIND_DELTA, "between attempts")],
            ROOM,
            1_011,
        )
        .unwrap();
    assert_eq!((waiting.stored, waiting.stale), (0, 1));
    let mut second = path.open();
    let retry = (1_011..120_000)
        .step_by(500)
        .find_map(|now| second.claim("w-new", now).unwrap())
        .expect("the retry becomes claimable");
    assert_eq!((retry.attempt, retry.epoch > attempt.epoch), (2, true));
    let old = first
        .append_run_token_chunks(
            &[
                chunk(&attempt, KIND_DELTA, "old attempt"),
                chunk(&attempt, KIND_DONE, ""),
            ],
            ROOM,
            1_012,
        )
        .unwrap();
    assert_eq!((old.stored, old.stale), (0, 2));
    let now = retry.deadline_ms - 1;
    assert_eq!(
        second
            .append_run_token_chunks(
                &[
                    chunk(&retry, KIND_BEGIN, ""),
                    chunk(&retry, KIND_DELTA, "second try")
                ],
                ROOM,
                now
            )
            .unwrap()
            .stored,
        2
    );
    assert!(relayed(&second).iter().all(|row| row.0 == retry.epoch));
}

/// Text written a moment after the step's result is stored still belongs to
/// that attempt: a worker flushes its last batch after it finishes the step.
#[test]
fn the_last_batch_after_a_finished_step_is_accepted() {
    let (_path, mut store, claim) = claimed();
    store.finish(&claim, &claim.input, 1_010).unwrap();
    let tail = store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_DELTA, "last words"),
                chunk(&claim, KIND_DONE, ""),
            ],
            ROOM,
            1_200,
        )
        .unwrap();
    assert_eq!(
        tail,
        Appended {
            stored: 2,
            stale: 0,
            dropped_bytes: 0
        }
    );
}

/// Rows for a step that does not exist, or with an epoch from the future, are refused.
#[test]
fn rows_for_unknown_steps_or_forged_epochs_are_refused() {
    let (_path, mut store, claim) = claimed();
    let mut forged = chunk(&claim, KIND_DELTA, "forged epoch");
    forged.epoch += 1;
    let mut elsewhere = chunk(&claim, KIND_DONE, "");
    elsewhere.run_id += 999;
    let mut other_node = chunk(&claim, KIND_DELTA, "wrong node");
    other_node.node_id = "no-such-node".into();
    let outcome = store
        .append_run_token_chunks(&[forged, elsewhere, other_node], ROOM, 1_001)
        .unwrap();
    assert_eq!(
        outcome,
        Appended {
            stored: 0,
            stale: 3,
            dropped_bytes: 0
        }
    );
    assert!(relayed(&store).is_empty());
}

/// Many writers race a takeover. However the writes interleave, no row of the
/// old attempt is stored after the first row of the new one.
#[test]
fn racing_writers_never_store_old_text_after_a_takeover() {
    for round in 0..6 {
        let (path, mut old, stale) = claimed();
        old.append_run_token_chunks(&[chunk(&stale, KIND_BEGIN, "")], ROOM, 1_001)
            .unwrap();
        let start = std::sync::Barrier::new(4);
        let current = std::thread::scope(|scope| {
            let writers: Vec<_> = (0..3)
                .map(|writer| {
                    let (path, stale, start) = (&path, &stale, &start);
                    scope.spawn(move || {
                        let mut store = path.open();
                        start.wait();
                        let mut refused = 0;
                        for index in 0..60 {
                            let text = format!("old-{writer}-{index} ");
                            // Time stands still inside the lease: only the takeover can fence these.
                            let outcome = store
                                .append_run_token_chunks(
                                    &[chunk(stale, KIND_DELTA, &text)],
                                    ROOM,
                                    1_002,
                                )
                                .unwrap();
                            refused += outcome.stale;
                        }
                        refused
                    })
                })
                .collect();
            let mut taker = path.open();
            start.wait();
            std::thread::sleep(std::time::Duration::from_millis(2 + round));
            let current = taker.claim("w-new", stale.deadline_ms).unwrap().unwrap();
            taker
                .append_run_token_chunks(
                    &[
                        chunk(&current, KIND_BEGIN, ""),
                        chunk(&current, KIND_DELTA, "new"),
                    ],
                    ROOM,
                    stale.deadline_ms + 1,
                )
                .unwrap();
            let refused: usize = writers
                .into_iter()
                .map(|writer| writer.join().unwrap())
                .sum();
            (current, refused)
        });
        let (current, refused) = current;
        let rows = relayed(&old);
        let takeover = rows.iter().position(|row| row.0 == current.epoch).unwrap();
        assert!(
            rows[takeover..].iter().all(|row| row.0 == current.epoch),
            "old text after the takeover: {rows:?}"
        );
        let stored_old = rows[..takeover]
            .iter()
            .filter(|row| row.1 == "delta")
            .count();
        assert_eq!(
            stored_old + refused,
            180,
            "every old row was either stored before or refused after"
        );
    }
}

/// The relay holds a bounded amount of text. Past it, text is dropped and
/// counted; markers, a few bytes each, still get through so streams can end.
#[test]
fn a_full_relay_drops_text_and_keeps_markers() {
    let (_path, mut store, claim) = claimed();
    let piece = "x".repeat(400);
    let batch: Vec<_> = std::iter::once(chunk(&claim, KIND_BEGIN, ""))
        .chain((0..10).map(|_| chunk(&claim, KIND_DELTA, &piece)))
        .chain([
            chunk(&claim, KIND_GAP, "1600"),
            chunk(&claim, KIND_DONE, ""),
        ])
        .collect();
    let outcome = store.append_run_token_chunks(&batch, 2_400, 1_001).unwrap();
    assert_eq!(
        outcome,
        Appended {
            stored: 9,
            stale: 0,
            dropped_bytes: 1_600
        }
    );
    let (rows, bytes) = store.run_token_relay_size().unwrap();
    assert_eq!(rows, 9);
    assert!(bytes <= 2_400 + 4, "{bytes}");
    let kinds: Vec<_> = relayed(&store).into_iter().map(|row| row.1).collect();
    assert_eq!(kinds.last().map(String::as_str), Some("done"));
    assert_eq!(kinds.iter().filter(|kind| *kind == "gap").count(), 1);
}

/// Whether text of a run is still on its way is read from the store, not guessed.
#[test]
fn pending_relay_is_exact_per_attempt() {
    let (path, mut store, claim) = claimed();
    let run = claim.run_id;
    assert!(
        !store.run_token_relay_pending(run, 0).unwrap(),
        "a run that relayed nothing is not waited for"
    );
    store
        .append_run_token_chunks(&[chunk(&claim, KIND_BEGIN, "")], ROOM, 1_001)
        .unwrap();
    let read = store.latest_run_token_chunk_id().unwrap();
    assert!(
        store.run_token_relay_pending(run, read).unwrap(),
        "an attempt that began and did not end is pending"
    );
    store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_DELTA, "text"),
                chunk(&claim, KIND_DONE, ""),
            ],
            ROOM,
            1_002,
        )
        .unwrap();
    assert!(
        store.run_token_relay_pending(run, read).unwrap(),
        "rows the reader has not read are pending"
    );
    let read = store.latest_run_token_chunk_id().unwrap();
    assert!(!store.run_token_relay_pending(run, read).unwrap());
    assert!(
        !store.run_token_relay_pending(run + 1, 0).unwrap(),
        "another run's rows are not this run's"
    );

    // An attempt that began, died without a word and was taken over is not waited for.
    let (path2, mut dead, lost) = claimed();
    dead.append_run_token_chunks(&[chunk(&lost, KIND_BEGIN, "")], ROOM, 1_001)
        .unwrap();
    let mut taker = path2.open();
    let current = taker.claim("w-new", lost.deadline_ms).unwrap().unwrap();
    let read = taker.latest_run_token_chunk_id().unwrap();
    assert!(!taker.run_token_relay_pending(current.run_id, read).unwrap());
    drop(path);
}

pub(super) fn files_contain(path: &Database, needle: &str) -> bool {
    std::fs::read_dir(&path.0).unwrap().any(|entry| {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap_or_default();
        bytes
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    })
}

/// Retention needs no activity: one purge call, as the janitor makes on its
/// timer, removes relayed text of finished runs past their keep time, keeps
/// text of runs still going, and removes anything past the hard limit.
#[test]
fn purge_follows_the_retention_policy_without_any_other_activity() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 5, None);
    let finished = store.submit(admission(None), 1_000).unwrap();
    let first = store.claim("w1", 1_000).unwrap().unwrap();
    store
        .append_run_token_chunks(
            &[
                chunk(&first, KIND_BEGIN, ""),
                chunk(&first, KIND_DELTA, "finished run text"),
            ],
            ROOM,
            1_001,
        )
        .unwrap();
    store.cancel(finished.run_id, 1_002).unwrap();
    let open = store.submit(admission(None), 1_003).unwrap();
    let second = store.claim("w1", 1_003).unwrap().unwrap();
    assert_eq!(second.run_id, open.run_id);
    store
        .append_run_token_chunks(
            &[
                chunk(&second, KIND_BEGIN, ""),
                chunk(&second, KIND_DELTA, "open run text"),
            ],
            ROOM,
            1_004,
        )
        .unwrap();

    assert_eq!(
        store.purge_run_token_chunks(1_500, 1_000, 100_000).unwrap(),
        0,
        "nothing is past its keep time yet"
    );
    assert_eq!(
        store.purge_run_token_chunks(3_000, 1_000, 100_000).unwrap(),
        2
    );
    let kept: Vec<_> = relayed(&store).into_iter().map(|row| row.2).collect();
    assert_eq!(kept, vec![String::new(), "open run text".to_owned()]);
    // A run that never ends does not keep its text forever.
    assert_eq!(
        store
            .purge_run_token_chunks(200_000, 1_000, 100_000)
            .unwrap(),
        2
    );
    assert_eq!(store.run_token_relay_size().unwrap(), (0, 0));
    assert_eq!(
        store
            .purge_run_token_chunks(900_000, 1_000, 100_000)
            .unwrap(),
        0
    );
}

/// What a purge leaves in the live database files. The text is findable in
/// them before the purge and is not after it. This is evidence about these
/// files only: not about earlier copies, snapshots or the storage device.
#[test]
fn purged_text_is_no_longer_in_the_live_database_files() {
    let (path, mut store, claim) = claimed();
    let marker = "RELAYED-SECRET-LOOKING-TEXT-7f3a91c2";
    let text = format!("{marker} {}", "filler ".repeat(600));
    store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_BEGIN, ""),
                chunk(&claim, KIND_DELTA, &text),
            ],
            ROOM,
            1_001,
        )
        .unwrap();
    assert!(
        files_contain(&path, marker),
        "the text is on disk while it is retained"
    );
    store.cancel(claim.run_id, 1_002).unwrap();
    assert_eq!(
        store
            .purge_run_token_chunks(10_000, 1_000, 100_000)
            .unwrap(),
        2
    );
    assert!(
        !files_contain(&path, marker),
        "purged text was still readable in the database files"
    );
    // The purge leaves the step's durable record alone.
    assert_eq!(store.run(claim.run_id).unwrap().state, "cancelled");
}

/// A backup never carries relayed text, whether or not a purge has run.
#[test]
fn a_backup_never_contains_relayed_text() {
    let (path, mut store, claim) = claimed();
    let marker = "RELAYED-TEXT-NOT-FOR-BACKUP-51d0";
    store
        .append_run_token_chunks(
            &[
                chunk(&claim, KIND_BEGIN, ""),
                chunk(&claim, KIND_DELTA, marker),
            ],
            ROOM,
            1_001,
        )
        .unwrap();
    drop(store);
    let copy = Database::new();
    let destination = copy.0.join("backup.sqlite");
    reddington::backup::create(&path.0.join("ledger.sqlite"), &destination).unwrap();
    let bytes = std::fs::read(&destination).unwrap();
    assert!(
        !bytes
            .windows(marker.len())
            .any(|window| window == marker.as_bytes())
    );
    let restored = rusqlite::Connection::open(&destination).unwrap();
    let rows: i64 = restored
        .query_row("SELECT COUNT(*) FROM run_token_chunks", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 0);
    reddington::backup::verify(&destination).unwrap();
}

/// A database written by the release before fencing (version 59) is upgraded
/// in place: the relay table is rebuilt with its attempt column, losing only
/// the seconds of live preview it held.
#[test]
fn a_version_59_database_is_upgraded_and_its_relay_rebuilt() {
    let (path, store, claim) = claimed();
    drop(store);
    let file = path.0.join("ledger.sqlite");
    let raw = rusqlite::Connection::open(&file).unwrap();
    raw.execute_batch(
        "DROP TABLE run_token_chunks;
         CREATE TABLE run_token_chunks (
            id INTEGER PRIMARY KEY AUTOINCREMENT, run_id INTEGER NOT NULL, node_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('begin','delta','done','abandon')),
            text TEXT NOT NULL, created_ms INTEGER NOT NULL) STRICT;
         CREATE INDEX run_token_chunks_created ON run_token_chunks(created_ms);
         INSERT INTO run_token_chunks(run_id, node_id, kind, text, created_ms) VALUES (1, 'set', 'delta', 'unfenced', 1);
         PRAGMA user_version=59;",
    )
    .unwrap();
    drop(raw);
    let mut upgraded = path.open();
    assert_eq!(upgraded.run_token_relay_size().unwrap(), (0, 0));
    assert_eq!(
        upgraded
            .append_run_token_chunks(&[chunk(&claim, KIND_BEGIN, "")], ROOM, 1_001)
            .unwrap()
            .stored,
        1
    );
    drop(upgraded);
    let version: i64 = rusqlite::Connection::open(&file)
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
}

/// Workflow-mode chat answers with what a node produced, not with the user's
/// own prompt, whatever the nodes are called. Steps are listed by node id, and
/// every step's output carries the run input along.
#[test]
fn a_chat_reply_is_the_nodes_answer_whatever_the_nodes_are_named() {
    let path = Database::new();
    let store = path.open();
    let view = |model_node: &str| -> reddington::model::RunView {
        let mut steps = vec![
            serde_json::json!({"node_id": model_node, "state": "succeeded", "attempt": 1, "failure": null,
                "output": {"prompt": "go", "chat": true, "reply": "the model's answer"}}),
            serde_json::json!({"node_id": "start", "state": "succeeded", "attempt": 1, "failure": null,
                "output": {"prompt": "go", "chat": true}}),
        ];
        steps.sort_by(|a, b| a["node_id"].as_str().cmp(&b["node_id"].as_str()));
        serde_json::from_value(serde_json::json!({
            "id": 1, "workflow_id": "demo", "revision": 1, "state": "succeeded", "created_ms": 1,
            "finished_ms": 2, "replay_of": null, "input": {}, "output": {}, "steps": steps
        }))
        .unwrap()
    };
    // `ask` sorts before `start`; `write` after it. Both must give the answer.
    assert_eq!(
        store.chat_reply_from_run(&view("ask")),
        "the model's answer"
    );
    assert_eq!(
        store.chat_reply_from_run(&view("write")),
        "the model's answer"
    );
}

/// Cache entries past their TTL leave on the janitor's timer. Before, they
/// stayed until that workspace's cache was next used, however long that took.
#[test]
fn expired_cache_entries_leave_without_any_cache_access() {
    let path = Database::new();
    let mut store = path.open();
    let raw = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    for (id, ttl, expires) in [
        ("old", 60, Some(5_000_i64)),
        ("live", 60, Some(90_000)),
        ("forever", 0, None),
    ] {
        raw.execute(
            "INSERT INTO workspace_cache(id, workspace_id, namespace, cache_key, key_hash, value_json, ttl_seconds, expires_at, created_at, updated_at)
             VALUES (?1, 'default', 'answers', ?1, ?1, '{\"reply\":\"cached model output\"}', ?2, ?3, 1, 1)",
            rusqlite::params![id, ttl, expires],
        )
        .unwrap();
    }
    assert_eq!(store.purge_expired_cache_everywhere(10_000).unwrap(), 1);
    let left: Vec<String> = raw
        .prepare("SELECT id FROM workspace_cache ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(left, ["forever", "live"]);
    assert_eq!(store.purge_expired_cache_everywhere(10_000).unwrap(), 0);
}

/// A worker process announces a streaming attempt in the claim itself: the
/// `begin` row is committed with the lease, carries its epoch, and is written
/// for nodes that stream and for no others. A store that was not asked to
/// announce (a server running its own workers) writes nothing to the relay.
#[test]
fn a_worker_claim_announces_a_streaming_attempt_atomically() {
    use reddington::model::{Publication, StartRun};
    use reddington::ports::WorkflowStore;
    let path = Database::new();
    let mut server = path.open();
    server
        .create_model_provider(
            reddington::model_providers::ProviderDraft {
                id: "ollama".into(),
                name: "Local Ollama".into(),
                kind: reddington::model_providers::ProviderKind::OpenaiCompatible,
                classification: reddington::model_providers::Classification::Standard,
                locality: reddington::model_providers::Locality::Local,
                model_id: "llama3.2".into(),
                base_url: Some("http://127.0.0.1:11434/v1".into()),
                context_window: Some(8192),
                api_key_env: None,
                enabled: true,
                harness: None,
                input_cost_per_1m: 0.0,
                output_cost_per_1m: 0.0,
            },
            "local-operator",
            1,
        )
        .unwrap();
    let workflow = serde_json::json!({
        "schema_version": 7, "id": "ask-model", "name": "Ask a model",
        "nodes": [
            {"id": "start", "kind": "manual"},
            {"id": "ask", "kind": "llm", "model": {"provider_id": "ollama", "prompt": "Hi", "output_field": "reply"}}
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]
    });
    server
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let start_run = || StartRun {
        stop_after: None,
        workflow_id: "ask-model".into(),
        revision: None,
        idempotency_key: None,
        input: serde_json::Map::new(),
    };

    // A server that runs its own workers: nothing reaches the relay.
    server.submit(start_run(), 10).unwrap();
    let start = server.claim("local", 10).unwrap().unwrap();
    server.finish(&start, &start.input, 10).unwrap();
    let ask = server.claim("local", 11).unwrap().unwrap();
    assert_eq!(ask.node.kind, reddington::model::NodeKind::Llm);
    assert!(relayed(&server).is_empty());
    server.finish(&ask, &ask.input, 12).unwrap();

    // A worker process: the claim of the model node carries its announcement.
    let mut worker = path.open();
    worker.announce_streams();
    let run = server.submit(start_run(), 20).unwrap();
    let start = worker.claim("w-1", 20).unwrap().unwrap();
    assert!(relayed(&server).is_empty(), "`manual` does not stream");
    worker.finish(&start, &start.input, 20).unwrap();
    let ask = worker.claim("w-1", 21).unwrap().unwrap();
    assert_eq!(
        relayed(&server),
        vec![(ask.epoch, KIND_BEGIN.to_owned(), String::new())]
    );
    assert!(
        server
            .run_token_relay_pending(run.run_id, i64::MAX)
            .unwrap()
    );

    // Taken over: the new claim announces the new attempt, and the old one is no longer waited for.
    let mut other = path.open();
    other.announce_streams();
    let again = other.claim("w-2", ask.deadline_ms).unwrap().unwrap();
    assert!(again.epoch > ask.epoch);
    assert_eq!(
        relayed(&server)
            .into_iter()
            .map(|row| (row.0, row.1))
            .collect::<Vec<_>>(),
        vec![
            (ask.epoch, KIND_BEGIN.to_owned()),
            (again.epoch, KIND_BEGIN.to_owned())
        ]
    );
    other
        .append_run_token_chunks(&[chunk(&again, KIND_DONE, "")], ROOM, ask.deadline_ms + 1)
        .unwrap();
    assert!(
        !server
            .run_token_relay_pending(run.run_id, i64::MAX)
            .unwrap()
    );
}
