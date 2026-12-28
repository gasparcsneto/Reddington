//! In-process token fan-out and cancellation for streamed model calls.
//!
//! Chat and Arena streams register a cancel handle that `POST
//! /api/streams/{id}/cancel` (or a dropped client connection) trips. Workflow
//! `llm` nodes publish their tokens per run so `GET
//! /api/runs/{id}/tokens/stream` can relay them to the canvas. Tokens are
//! prompt output only and never carry credentials.
//!
//! A separate `reddington worker` process shares only the SQLite file with the
//! server, so its tokens travel through a short-lived relay table
//! (`run_token_relay`): the worker writes small batches (`start_relay`) and the
//! server republishes them here (`bridge`), which keeps every subscriber unchanged.

use crate::identity::{self, Access};
use crate::published_apps_api::Outlet;
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, State};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::{self, Stream};
use reddington::model::Error;
use reddington::ops_guard::{self, Counter};
use reddington::ports::ExecutionQueue;
use reddington::run_token_relay::{self as relay_store, Chunk};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, broadcast, mpsc, watch};

const MAX_BACKLOG_BYTES: usize = 32 * 1024;
const RUN_CHANNEL: usize = 512;
const RUN_POLL: Duration = Duration::from_millis(300);
/// How long a worker gathers text before writing one batch for the server.
const RELAY_FLUSH: Duration = Duration::from_millis(120);
/// Pauses before a failed relay write is tried again.
const RELAY_RETRIES: [Duration; 2] = [Duration::from_millis(100), Duration::from_millis(400)];
/// How often the server looks for relayed text while runs are active, and when idle.
const BRIDGE_POLL: Duration = Duration::from_millis(200);
const BRIDGE_IDLE_POLL: Duration = Duration::from_millis(1_000);
const BRIDGE_ACTIVE: Duration = Duration::from_secs(10);
const BRIDGE_BATCH: usize = 500;
/// Once an attempt has announced itself, how often the server looks for its
/// first text, and for how long, before it falls back to the normal pace.
const BRIDGE_FIRST_TEXT_POLL: Duration = Duration::from_millis(40);
const BRIDGE_FIRST_TEXT_WINDOW: Duration = Duration::from_millis(1_500);
/// How many attempts' first text the server waits for at the faster pace at once.
const BRIDGE_EXPECTING: usize = 256;
/// The longest a finished run's stream waits for an attempt that announced
/// itself and never said it was done, such as one whose worker was killed.
const RELAY_SETTLE: Duration = Duration::from_secs(2);

/// The newest relayed row the bridge has republished.
static BRIDGE_CURSOR: AtomicI64 = AtomicI64::new(0);

fn bridge_wake() -> &'static Notify {
    static WAKE: OnceLock<Notify> = OnceLock::new();
    WAKE.get_or_init(Notify::new)
}

/// Call when a run has just ended, before closing its token stream: waits for
/// text a worker process relayed for it. The wait is exact, not a guess: a
/// worker process stores an attempt's `begin` before the model is called, so
/// the store shows whether an attempt of this run is still due its `done`,
/// and whether the bridge has read everything written so far. A run whose
/// steps all ran in this process has nothing pending and returns at once.
pub(crate) async fn settle_relay(store: Store, run_id: i64) {
    let deadline = std::time::Instant::now() + RELAY_SETTLE;
    loop {
        let read = BRIDGE_CURSOR.load(Ordering::Acquire);
        let pending = db(store.clone(), move |s| {
            s.run_token_relay_pending(run_id, read)
        })
        .await
        .unwrap_or(false);
        if !pending || std::time::Instant::now() >= deadline {
            return;
        }
        bridge_wake().notify_one();
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// What a worker process holds on its way to the server. Bounded in events
/// and bytes: when it is full, new text is dropped and remembered as a gap,
/// so a slow store or a very fast model costs preview, never memory.
#[derive(Default)]
struct RelayQueue {
    chunks: VecDeque<Chunk>,
    bytes: usize,
    /// Bytes dropped per attempt since its last gap marker was sent.
    gaps: BTreeMap<(i64, String, i64), u64>,
}

struct Relay {
    queue: Mutex<RelayQueue>,
    wake: Notify,
}

/// Set only in a `reddington worker` process.
static RELAY: OnceLock<Relay> = OnceLock::new();

impl RelayQueue {
    /// Takes one event, or drops it when the queue is full. Only text is ever
    /// dropped, and what is dropped is remembered as a gap for its attempt.
    /// Markers are a few bytes each, at most three per attempt, and always fit.
    fn offer(
        &mut self,
        limits: &ops_guard::Limits,
        (run_id, node_id, epoch): (i64, &str, i64),
        kind: &'static str,
        text: &str,
    ) -> bool {
        if kind == relay_store::KIND_DELTA {
            let joins = self.chunks.back().is_some_and(|last| {
                last.kind == relay_store::KIND_DELTA
                    && last.run_id == run_id
                    && last.epoch == epoch
                    && last.node_id == node_id
                    && last.text.len() + text.len() <= relay_store::MAX_CHUNK_BYTES
            });
            if self.bytes + text.len() > limits.stream_queue_bytes
                || (!joins && self.chunks.len() >= limits.stream_queue_events)
            {
                *self
                    .gaps
                    .entry((run_id, node_id.to_owned(), epoch))
                    .or_default() += text.len() as u64;
                return false;
            }
            self.bytes += text.len();
            if joins {
                self.chunks.back_mut().unwrap().text.push_str(text);
                return true;
            }
        }
        self.chunks.push_back(Chunk {
            run_id,
            node_id: node_id.to_owned(),
            epoch,
            kind,
            text: text.to_owned(),
        });
        true
    }
}

fn relay(run_id: i64, node_id: &str, epoch: i64, kind: &'static str, text: &str) {
    let Some(relay) = RELAY.get() else { return };
    let kept = relay.queue.lock().unwrap().offer(
        ops_guard::limits(),
        (run_id, node_id, epoch),
        kind,
        text,
    );
    if kept {
        relay.wake.notify_one();
    } else {
        ops_guard::count(Counter::PreviewBytesDropped, text.len() as u64);
    }
}

/// Takes the next batch for one write: at most the row limit, followed by a
/// gap marker for every attempt that lost text since its last marker.
fn next_relay_batch(queue: &mut RelayQueue, rows: usize) -> Vec<Chunk> {
    let take = queue.chunks.len().min(rows);
    let mut batch: Vec<Chunk> = queue.chunks.drain(..take).collect();
    queue.bytes -= batch.iter().map(|chunk| chunk.text.len()).sum::<usize>();
    for ((run_id, node_id, epoch), dropped) in std::mem::take(&mut queue.gaps) {
        batch.push(Chunk {
            run_id,
            node_id,
            epoch,
            kind: relay_store::KIND_GAP,
            text: dropped.to_string(),
        });
    }
    batch
}

/// A batch that could not be written: its text becomes gaps and its markers
/// go back to the front, so the server still learns each attempt ended.
fn requeue_failed_batch(queue: &mut RelayQueue, batch: Vec<Chunk>) {
    for chunk in batch.into_iter().rev() {
        match chunk.kind {
            relay_store::KIND_DELTA => {
                ops_guard::count(Counter::PreviewBytesDropped, chunk.text.len() as u64);
                *queue
                    .gaps
                    .entry((chunk.run_id, chunk.node_id, chunk.epoch))
                    .or_default() += chunk.text.len() as u64;
            }
            relay_store::KIND_GAP => {
                *queue
                    .gaps
                    .entry((chunk.run_id, chunk.node_id, chunk.epoch))
                    .or_default() += chunk.text.parse::<u64>().unwrap_or(0);
            }
            _ => queue.chunks.push_front(chunk),
        }
    }
}

/// Makes this process hand its run tokens to the server through the store.
/// Text is gathered for a moment and written as one bounded batch, so a fast
/// model costs a few writes a second, not one per token.
pub(crate) fn start_relay(store: Store) -> tokio::task::JoinHandle<()> {
    let _ = RELAY.set(Relay {
        queue: Mutex::default(),
        wake: Notify::new(),
    });
    tokio::spawn(async move {
        let relay = RELAY.get().expect("relay was just set");
        loop {
            let empty = {
                let queue = relay.queue.lock().unwrap();
                queue.chunks.is_empty() && queue.gaps.is_empty()
            };
            if empty {
                relay.wake.notified().await;
                tokio::time::sleep(RELAY_FLUSH).await;
            }
            flush_relay_batch(&store, relay).await;
        }
    })
}

async fn flush_relay_batch(store: &Store, relay: &'static Relay) {
    let limits = ops_guard::limits();
    let batch = next_relay_batch(&mut relay.queue.lock().unwrap(), limits.stream_batch_rows);
    if batch.is_empty() {
        return;
    }
    let mut pauses = RELAY_RETRIES.iter();
    loop {
        let attempt = batch.clone();
        let written = db(store.clone(), move |s| {
            s.append_run_token_chunks(&attempt, limits.stream_relay_bytes, now_ms())
        })
        .await;
        match written {
            Ok(appended) => {
                ops_guard::count(Counter::StaleRelayRefused, appended.stale as u64);
                ops_guard::count(Counter::PreviewBytesDropped, appended.dropped_bytes as u64);
                return;
            }
            Err(_) => match pauses.next() {
                Some(pause) => tokio::time::sleep(*pause).await,
                None => {
                    // The store is not taking writes. Live preview is lost for this batch;
                    // the step's own result is written, and fails, on its own path.
                    ops_guard::count(Counter::RelayWriteFailures, 1);
                    requeue_failed_batch(&mut relay.queue.lock().unwrap(), batch);
                    tokio::time::sleep(RELAY_RETRIES[1]).await;
                    return;
                }
            },
        }
    }
}

/// Gives a stopping worker a moment to hand over what it still holds.
pub(crate) async fn drain_relay(store: &Store, patience: Duration) {
    let Some(relay) = RELAY.get() else { return };
    let deadline = std::time::Instant::now() + patience;
    loop {
        let empty = {
            let queue = relay.queue.lock().unwrap();
            queue.chunks.is_empty() && queue.gaps.is_empty()
        };
        if empty || std::time::Instant::now() >= deadline {
            return;
        }
        flush_relay_batch(store, relay).await;
    }
}

/// The live text of one attempt of a node. Dropping it before `finish` (a
/// cancelled run, a stopping worker) abandons that attempt, and only that one.
pub(crate) struct LiveAttempt {
    run_id: i64,
    node_id: String,
    epoch: i64,
    ended: bool,
}

impl LiveAttempt {
    /// Opens the live text of an attempt the worker has just claimed. In a
    /// worker process the claim itself stored the attempt's `begin`, in the
    /// same transaction, so the server already knows text is to come.
    pub(crate) fn open(run_id: i64, node_id: &str, epoch: i64) -> Self {
        hub_begin(run_id, node_id, epoch);
        Self {
            run_id,
            node_id: node_id.to_owned(),
            epoch,
            ended: false,
        }
    }

    /// A handle that publishes text of this attempt from another closure.
    pub(crate) fn publisher(&self) -> impl Fn(&str) + Send + Sync + 'static + use<> {
        let (run_id, node_id, epoch) = (self.run_id, self.node_id.clone(), self.epoch);
        move |delta| publish_run(run_id, &node_id, epoch, delta)
    }

    pub(crate) fn finish(mut self) {
        self.ended = true;
        finish_run_node(self.run_id, &self.node_id, self.epoch);
    }
}

impl Drop for LiveAttempt {
    fn drop(&mut self) {
        if !self.ended {
            abandon_run_node(self.run_id, &self.node_id, self.epoch);
        }
    }
}

/// Republishes what worker processes relayed, so canvas and chat subscribers
/// of this server see their tokens. Reads only rows written after it started.
pub(crate) async fn bridge(store: Store) {
    let mut cursor = loop {
        match db(store.clone(), |s| s.latest_run_token_chunk_id()).await {
            Ok(id) => break id,
            Err(_) => tokio::time::sleep(BRIDGE_IDLE_POLL).await,
        }
    };
    BRIDGE_CURSOR.store(cursor, Ordering::Release);
    let mut last_seen = std::time::Instant::now() - BRIDGE_ACTIVE;
    // A worker's claim stores the attempt's `begin` before the model is
    // called, so the server knows whose first text is due and looks more
    // often until it comes, for a short window per attempt.
    let mut expecting: HashMap<(i64, String, i64), std::time::Instant> = HashMap::new();
    loop {
        let rows = db(store.clone(), move |s| {
            s.run_token_chunks_after(cursor, BRIDGE_BATCH)
        })
        .await
        .unwrap_or_default();
        if rows.is_empty() {
            let active = last_seen.elapsed() < BRIDGE_ACTIVE || has_subscribers();
            let now = std::time::Instant::now();
            expecting.retain(|_, until| now < *until);
            let pause = if !expecting.is_empty() {
                BRIDGE_FIRST_TEXT_POLL
            } else if active {
                BRIDGE_POLL
            } else {
                BRIDGE_IDLE_POLL
            };
            tokio::select! {
                _ = tokio::time::sleep(pause) => {}
                _ = bridge_wake().notified() => {}
            }
            continue;
        }
        last_seen = std::time::Instant::now();
        for row in rows {
            cursor = row.id;
            // The hub fences by epoch again: a row that was valid when written
            // may have been overtaken by a newer attempt before it was read.
            match row.kind.as_str() {
                relay_store::KIND_BEGIN => {
                    if expecting.len() < BRIDGE_EXPECTING {
                        expecting.insert(
                            (row.run_id, row.node_id.clone(), row.epoch),
                            std::time::Instant::now() + BRIDGE_FIRST_TEXT_WINDOW,
                        );
                    }
                    hub_begin(row.run_id, &row.node_id, row.epoch);
                }
                relay_store::KIND_DELTA => {
                    if !expecting.is_empty() {
                        expecting.remove(&(row.run_id, row.node_id.clone(), row.epoch));
                    }
                    hub_publish(row.run_id, &row.node_id, row.epoch, &row.text);
                }
                relay_store::KIND_DONE => hub_finish(row.run_id, &row.node_id, row.epoch, true),
                relay_store::KIND_ABANDON => hub_finish(row.run_id, &row.node_id, row.epoch, false),
                relay_store::KIND_GAP => {
                    // Counted here too, so the server shows what its worker processes dropped.
                    let dropped = row.text.parse().unwrap_or(0);
                    ops_guard::count(Counter::PreviewBytesDropped, dropped);
                    hub_gap(row.run_id, &row.node_id, row.epoch, dropped);
                }
                _ => {}
            }
        }
        BRIDGE_CURSOR.store(cursor, Ordering::Release);
    }
}

fn has_subscribers() -> bool {
    hub()
        .runs
        .lock()
        .unwrap()
        .map
        .values()
        .any(|tokens| tokens.sender.receiver_count() > 0)
}

/// Runs for as long as the server does, whether or not anything else
/// happens: deletes relayed text past its keep time and cache entries past
/// their TTL, and forgets live text nobody is watching. The first pass runs
/// at once, which covers a restart.
pub(crate) async fn janitor(store: Store) {
    let limits = ops_guard::limits();
    loop {
        let purged = db(store.clone(), move |s| {
            s.purge_run_token_chunks(
                now_ms(),
                limits.stream_retain_ms,
                limits.stream_open_retain_ms,
            )
        })
        .await
        .unwrap_or(0);
        ops_guard::count(Counter::RelayRowsPurged, purged as u64);
        let expired = db(store.clone(), |s| {
            s.purge_expired_cache_everywhere(now_ms())
        })
        .await
        .unwrap_or(0);
        ops_guard::count(Counter::CacheRowsPurged, expired as u64);
        // History past its keep time, if the operator set one, and runs
        // past the keep time their own workflow asked for. Off by default.
        let policy = limits.history_policy();
        match db(store.clone(), move |s| {
            s.purge_history(now_ms(), &policy, ops_guard::HISTORY_BATCH_ROWS)
        })
        .await
        {
            Ok(purged) => ops_guard::count(Counter::HistoryRowsPurged, purged.total() as u64),
            Err(_) => ops_guard::count(Counter::JanitorFailures, 1),
        }
        // Files stored for a run that never took them: after a server that
        // stopped, a caller that hung up, or a file that could not be
        // deleted at the time.
        match db(store.clone(), |s| {
            s.recover_held_files(now_ms(), reddington::file_receipts::GRACE_MS)
        })
        .await
        {
            Ok(done) if done.removed + done.failed > 0 => eprintln!(
                "held files without a run: {} deleted, {} could not be deleted yet",
                done.removed, done.failed
            ),
            Ok(_) => {}
            Err(_) => ops_guard::count(Counter::JanitorFailures, 1),
        }
        // Emails whose attempt is no longer being run are marked as of
        // unknown outcome, and the receipts of runs that are gone are removed.
        if db(store.clone(), |s| s.tend_email_receipts(now_ms()))
            .await
            .is_err()
        {
            ops_guard::count(Counter::JanitorFailures, 1);
        }
        // Sandboxes of runs nobody touched for the idle time: folder, row and user id.
        crate::sandbox_api::sweep_idle(&store).await;
        // Sandboxes of chat threads that are gone, or unused for the harness idle time.
        crate::harness_api::sweep(&store).await;
        // Compute sessions past their time or idle allowance, and their jobs on the host.
        crate::compute_api::sweep(&store).await;
        crate::compute_rental_api::sweep(&store).await;
        sweep(std::time::Instant::now());
        ops_guard::count(Counter::JanitorPasses, 1);
        tokio::time::sleep(Duration::from_millis(limits.janitor_interval_ms)).await;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RunToken {
    /// A new attempt of the node started; text shown for an older one is void.
    Begin {
        node_id: String,
        epoch: i64,
    },
    Delta {
        node_id: String,
        delta: String,
    },
    NodeDone {
        node_id: String,
    },
    /// Some live text was dropped on the way; the stored output is unaffected.
    Gap {
        node_id: String,
        dropped_bytes: u64,
    },
}

/// The live text of the latest attempt of one node.
struct NodeTokens {
    epoch: i64,
    text: String,
    open: bool,
}

struct RunTokens {
    sender: broadcast::Sender<RunToken>,
    nodes: BTreeMap<String, NodeTokens>,
    touched: std::time::Instant,
}

impl RunTokens {
    fn open_nodes(&self) -> bool {
        self.nodes.values().any(|node| node.open)
    }

    fn bytes(&self) -> usize {
        self.nodes.values().map(|node| node.text.len()).sum()
    }
}

#[derive(Default)]
struct Runs {
    map: HashMap<i64, RunTokens>,
    /// Bytes of live text held across every run.
    bytes: usize,
}

impl Runs {
    fn forget(&mut self, run_id: i64) {
        if let Some(tokens) = self.map.remove(&run_id) {
            self.bytes -= tokens.bytes();
        }
    }
}

#[derive(Default)]
struct Hub {
    cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    runs: Mutex<Runs>,
}

fn hub() -> &'static Hub {
    static HUB: OnceLock<Hub> = OnceLock::new();
    HUB.get_or_init(Hub::default)
}

/// Cancel handle of one chat or arena stream; dropping it unregisters the id.
pub(crate) struct StreamHandle {
    pub id: String,
    receiver: watch::Receiver<bool>,
}

impl StreamHandle {
    /// Resolves once the stream was cancelled through the API.
    pub(crate) async fn cancelled(&mut self) {
        if self
            .receiver
            .wait_for(|cancelled| *cancelled)
            .await
            .is_err()
        {
            std::future::pending::<()>().await;
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        *self.receiver.borrow()
    }
}

impl Drop for StreamHandle {
    fn drop(&mut self) {
        hub().cancels.lock().unwrap().remove(&self.id);
    }
}

pub(crate) fn register() -> StreamHandle {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!(
        "stream-{}-{}",
        now_ms(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let (sender, receiver) = watch::channel(false);
    hub().cancels.lock().unwrap().insert(id.clone(), sender);
    StreamHandle { id, receiver }
}

pub(crate) fn cancel(id: &str) -> bool {
    hub()
        .cancels
        .lock()
        .unwrap()
        .get(id)
        .is_some_and(|sender| sender.send(true).is_ok())
}

fn entry(runs: &mut Runs, run_id: i64) -> &mut RunTokens {
    if !runs.map.contains_key(&run_id) {
        // A limit on how many runs hold live text at once: the one silent for
        // longest goes first, preferring one nobody is watching.
        while runs.map.len() >= ops_guard::limits().stream_runs {
            let Some(oldest) = runs
                .map
                .iter()
                .min_by_key(|(_, tokens)| (tokens.sender.receiver_count() > 0, tokens.touched))
                .map(|(id, _)| *id)
            else {
                break;
            };
            runs.forget(oldest);
            ops_guard::count(Counter::StreamRunsEvicted, 1);
        }
    }
    let tokens = runs.map.entry(run_id).or_insert_with(|| RunTokens {
        sender: broadcast::channel(RUN_CHANNEL).0,
        nodes: BTreeMap::new(),
        touched: std::time::Instant::now(),
    });
    tokens.touched = std::time::Instant::now();
    tokens
}

/// Fencing for live text. Returns whether `epoch` is the node's current
/// attempt, starting it if it is newer than the one known. Anything from an
/// older attempt is refused: a worker that lost its lease cannot write into
/// the attempt that replaced it.
fn admit(runs: &mut Runs, run_id: i64, node_id: &str, epoch: i64) -> bool {
    let known = runs
        .map
        .get(&run_id)
        .and_then(|tokens| tokens.nodes.get(node_id))
        .map(|node| node.epoch);
    match known {
        Some(current) if epoch < current => {
            ops_guard::count(Counter::StaleStreamDropped, 1);
            false
        }
        Some(current) if epoch == current => true,
        _ => {
            let freed = {
                let tokens = entry(runs, run_id);
                let freed = tokens.nodes.get(node_id).map_or(0, |node| node.text.len());
                tokens.nodes.insert(
                    node_id.to_owned(),
                    NodeTokens {
                        epoch,
                        text: String::new(),
                        open: true,
                    },
                );
                let _ = tokens.sender.send(RunToken::Begin {
                    node_id: node_id.to_owned(),
                    epoch,
                });
                freed
            };
            runs.bytes -= freed;
            true
        }
    }
}

fn hub_begin(run_id: i64, node_id: &str, epoch: i64) {
    let mut runs = hub().runs.lock().unwrap();
    admit(&mut runs, run_id, node_id, epoch);
}

fn hub_publish(run_id: i64, node_id: &str, epoch: i64, delta: &str) {
    let mut runs = hub().runs.lock().unwrap();
    if !admit(&mut runs, run_id, node_id, epoch) {
        return;
    }
    // Text kept for readers that join late is bounded per node and overall.
    // Past either bound the text still reaches whoever is watching now.
    let room = runs.bytes + delta.len() <= ops_guard::limits().stream_bytes;
    let tokens = entry(&mut runs, run_id);
    let node = tokens.nodes.get_mut(node_id).expect("admitted node");
    let kept = room && node.text.len() + delta.len() <= MAX_BACKLOG_BYTES;
    if kept {
        node.text.push_str(delta);
    }
    let _ = tokens.sender.send(RunToken::Delta {
        node_id: node_id.to_owned(),
        delta: delta.to_owned(),
    });
    if kept {
        runs.bytes += delta.len();
    }
}

/// Ends the node's current attempt. `completed` is false when the attempt
/// was dropped (cancelled run, stopped worker) and so has no result to show.
fn hub_finish(run_id: i64, node_id: &str, epoch: i64, completed: bool) {
    let mut runs = hub().runs.lock().unwrap();
    let Some(tokens) = runs.map.get_mut(&run_id) else {
        return;
    };
    match tokens.nodes.get_mut(node_id) {
        Some(node) if node.epoch == epoch => node.open = false,
        Some(_) => {
            ops_guard::count(Counter::StaleStreamDropped, 1);
            return;
        }
        None => return,
    }
    tokens.touched = std::time::Instant::now();
    if completed {
        let _ = tokens.sender.send(RunToken::NodeDone {
            node_id: node_id.to_owned(),
        });
    }
    if !tokens.open_nodes() && tokens.sender.receiver_count() == 0 {
        runs.forget(run_id);
    }
}

fn hub_gap(run_id: i64, node_id: &str, epoch: i64, dropped_bytes: u64) {
    let runs = hub().runs.lock().unwrap();
    let current = runs
        .map
        .get(&run_id)
        .and_then(|tokens| tokens.nodes.get(node_id))
        .is_some_and(|node| node.epoch == epoch);
    if current && let Some(tokens) = runs.map.get(&run_id) {
        let _ = tokens.sender.send(RunToken::Gap {
            node_id: node_id.to_owned(),
            dropped_bytes,
        });
    }
}

/// Starts the live text of one attempt (`epoch`) of a node.
#[cfg(test)]
pub(crate) fn begin_run_node(run_id: i64, node_id: &str, epoch: i64) {
    relay(run_id, node_id, epoch, relay_store::KIND_BEGIN, "");
    hub_begin(run_id, node_id, epoch);
}

pub(crate) fn publish_run(run_id: i64, node_id: &str, epoch: i64, delta: &str) {
    relay(run_id, node_id, epoch, relay_store::KIND_DELTA, delta);
    hub_publish(run_id, node_id, epoch, delta);
}

pub(crate) fn finish_run_node(run_id: i64, node_id: &str, epoch: i64) {
    relay(run_id, node_id, epoch, relay_store::KIND_DONE, "");
    hub_finish(run_id, node_id, epoch, true);
}

/// Ends an attempt whose step was dropped mid-stream. Only that attempt: a
/// worker that was overtaken cannot end the stream of the attempt after it.
pub(crate) fn abandon_run_node(run_id: i64, node_id: &str, epoch: i64) {
    relay(run_id, node_id, epoch, relay_store::KIND_ABANDON, "");
    hub_finish(run_id, node_id, epoch, false);
}

pub(crate) fn subscribe_run(run_id: i64) -> (Vec<(String, String)>, broadcast::Receiver<RunToken>) {
    let mut runs = hub().runs.lock().unwrap();
    let tokens = entry(&mut runs, run_id);
    let backlog = tokens
        .nodes
        .iter()
        .filter(|(_, node)| !node.text.is_empty())
        .map(|(id, node)| (id.clone(), node.text.clone()))
        .collect();
    (backlog, tokens.sender.subscribe())
}

/// How many readers a run's live text has in this process, if it is kept at all.
#[cfg(test)]
pub(crate) fn run_readers(run_id: i64) -> Option<usize> {
    let runs = hub().runs.lock().unwrap();
    runs.map
        .get(&run_id)
        .map(|tokens| tokens.sender.receiver_count())
}

pub(crate) fn release_run(run_id: i64) {
    let mut runs = hub().runs.lock().unwrap();
    if runs
        .map
        .get(&run_id)
        .is_some_and(|tokens| !tokens.open_nodes() && tokens.sender.receiver_count() == 0)
    {
        runs.forget(run_id);
    }
}

/// What this process holds in memory for live readers. Numbers only.
pub(crate) fn stats() -> Value {
    let runs = hub().runs.lock().unwrap();
    json!({
        "runs": runs.map.len(),
        "bytes": runs.bytes,
        "readers": runs.map.values().map(|tokens| tokens.sender.receiver_count()).sum::<usize>(),
        "cancellable_streams": hub().cancels.lock().unwrap().len(),
    })
}

/// Forgets live text nobody is watching: runs with no attempt in progress,
/// and runs silent past the idle limit, whose worker most likely died.
fn sweep(now: std::time::Instant) {
    let idle = Duration::from_millis(ops_guard::limits().stream_idle_ms as u64);
    let mut runs = hub().runs.lock().unwrap();
    let gone: Vec<(i64, bool)> = runs
        .map
        .iter()
        .filter(|(_, tokens)| tokens.sender.receiver_count() == 0)
        .filter_map(|(id, tokens)| {
            let silent = now.saturating_duration_since(tokens.touched) >= idle;
            (!tokens.open_nodes() || silent).then_some((*id, tokens.open_nodes()))
        })
        .collect();
    for (run_id, was_open) in gone {
        runs.forget(run_id);
        if was_open {
            ops_guard::count(Counter::StreamRunsEvicted, 1);
        }
    }
}

/// Resolves once the run is cancelled, so work still in flight for it can be
/// dropped. It polls the store, which also covers a cancel issued by another
/// process sharing the database.
pub(crate) async fn run_cancelled(store: Store, run_id: i64) {
    loop {
        tokio::time::sleep(RUN_POLL).await;
        // A run stopped at its time ceiling was ended from outside the step, as
        // a cancelled one was: the call in progress has nothing left to deliver.
        let cancelled = db(store.clone(), move |s| s.run(run_id))
            .await
            .is_ok_and(|view| {
                view.state == "cancelled"
                    || (view.state == "dead_letter"
                        && view.steps.iter().any(|step| {
                            step.failure.as_deref()
                                == Some(reddington::run_limits::LimitKind::Time.code())
                        }))
            });
        if cancelled {
            return;
        }
    }
}

pub(crate) fn event(name: &str, payload: Value) -> SseEvent {
    SseEvent::default().event(name).data(payload.to_string())
}

/// How often an open stream checks that its session is still valid.
const SESSION_POLL: Duration = Duration::from_millis(500);

/// An event stream that ends when its events do, or as soon as the session
/// that opened it is revoked (sign-out, a newer sign-in, removal or a role
/// change). Ending it drops the receiver, which stops the work feeding it.
pub(crate) fn sse(
    receiver: mpsc::Receiver<SseEvent>,
    access: Access,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    Sse::new(guarded(receiver, access)).keep_alive(KeepAlive::default())
}

fn guarded<T: Send + 'static>(
    receiver: mpsc::Receiver<T>,
    access: Access,
) -> impl Stream<Item = Result<T, Infallible>> {
    stream::unfold((receiver, access), |(mut receiver, access)| async move {
        loop {
            if !access.active() {
                ops_guard::count(Counter::StreamsRevoked, 1);
                return None;
            }
            tokio::select! {
                event = receiver.recv() => return event.map(|event| (Ok(event), (receiver, access))),
                _ = tokio::time::sleep(SESSION_POLL) => {}
            }
        }
    })
}

pub(crate) fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() || !reddington::model::valid_id(access.actor()) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/streams/{id}/cancel", post(cancel_stream))
        .route("/api/runs/{id}/tokens/stream", get(watch_run_tokens))
}

async fn cancel_stream(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    if !cancel(&id) {
        return Err(Error::NotFound.into());
    }
    Ok(Json(json!({"stream_id": id, "cancelled": true})))
}

pub(crate) fn token_event(token: RunToken) -> SseEvent {
    match token {
        RunToken::Begin { node_id, epoch } => {
            event("node_begin", json!({"node_id": node_id, "attempt": epoch}))
        }
        RunToken::Delta { node_id, delta } => {
            event("token", json!({"node_id": node_id, "delta": delta}))
        }
        RunToken::NodeDone { node_id } => event("node_done", json!({"node_id": node_id})),
        RunToken::Gap {
            node_id,
            dropped_bytes,
        } => event(
            "gap",
            json!({"node_id": node_id, "dropped_bytes": dropped_bytes}),
        ),
    }
}

async fn watch_run_tokens(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    operator(&access, &identity)?;
    db(store.clone(), move |s| s.run(id)).await?;
    let (backlog, tokens) = subscribe_run(id);
    // Someone is watching: have the bridge look for relayed text right away.
    bridge_wake().notify_one();
    let (outlet, receiver) = Outlet::for_reader(QUEUED_TOKEN_EVENTS);
    tokio::spawn(follow_run_tokens(store, id, backlog, tokens, outlet));
    Ok(sse(receiver, access))
}

/// How many events of a run's live text wait for their reader.
const QUEUED_TOKEN_EVENTS: usize = 64;

/// Writes a run's live text to one reader, until the run ends, the reader
/// leaves, or the reader stays and does not read for as long as a stream
/// waits for one. However it ends, this reader no longer holds the run's
/// live text.
async fn follow_run_tokens(
    store: Store,
    id: i64,
    backlog: Vec<(String, String)>,
    mut tokens: broadcast::Receiver<RunToken>,
    mut outlet: Outlet<SseEvent>,
) {
    for (node_id, text) in backlog {
        let snapshot = event("snapshot", json!({"node_id": node_id, "text": text}));
        if !outlet.send(snapshot).await {
            break;
        }
    }
    loop {
        let token = tokio::select! {
            _ = outlet.closed() => break,
            token = tokens.recv() => match token {
                Ok(token) => Some(token),
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    // This reader fell behind; others are unaffected. Say so and go on.
                    ops_guard::count(Counter::StreamReadersLagged, 1);
                    let gap = event("gap", json!({"skipped_events": skipped}));
                    if !outlet.send(gap).await {
                        break;
                    }
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            _ = tokio::time::sleep(RUN_POLL) => None,
        };
        if let Some(token) = token {
            if !outlet.send(token_event(token)).await {
                break;
            }
            continue;
        }
        let state = match db(store.clone(), move |s| s.run(id)).await {
            Ok(view) => view.state,
            Err(_) => break,
        };
        if !matches!(state.as_str(), "queued" | "running" | "waiting_human") {
            settle_relay(store.clone(), id).await;
            while let Ok(token) = tokens.try_recv() {
                if !outlet.send(token_event(token)).await {
                    break;
                }
            }
            // Not written after an event that was not taken: the outlet is
            // shut by then, and a stream with a hole does not say it ended.
            outlet
                .send(event("end", json!({"run_id": id, "state": state})))
                .await;
            break;
        }
    }
    drop(tokens);
    release_run(id);
}

/// Hands a stream its last event, after everything it stands for is
/// stored. The reader is waited for as long as a stream waits for one, and
/// no longer: a reader who is connected and not reading does not keep the
/// stream's task.
pub(crate) async fn send_last<T>(sender: &mpsc::Sender<T>, last: T) -> bool {
    let patience = Duration::from_millis(ops_guard::limits().stream_reader_wait_ms);
    send_last_within(sender, last, patience).await
}

async fn send_last_within<T>(sender: &mpsc::Sender<T>, last: T, patience: Duration) -> bool {
    match sender.send_timeout(last, patience).await {
        Ok(()) => true,
        Err(mpsc::error::SendTimeoutError::Timeout(_)) => {
            ops_guard::count(Counter::StreamsStalled, 1);
            false
        }
        Err(mpsc::error::SendTimeoutError::Closed(_)) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_trips_only_registered_streams() {
        let handle = register();
        assert!(!handle.is_cancelled());
        assert!(!cancel("stream-unknown"));
        assert!(cancel(&handle.id));
        assert!(handle.is_cancelled());
        let id = handle.id.clone();
        drop(handle);
        assert!(!cancel(&id));
    }

    fn delta(node: &str, text: &str) -> RunToken {
        RunToken::Delta {
            node_id: node.into(),
            delta: text.into(),
        }
    }

    fn drain(receiver: &mut broadcast::Receiver<RunToken>) -> Vec<RunToken> {
        std::iter::from_fn(|| receiver.try_recv().ok()).collect()
    }

    #[test]
    fn run_tokens_reach_subscribers_and_late_joiners_get_a_snapshot() {
        let run = -41;
        let (backlog, mut live) = subscribe_run(run);
        assert!(backlog.is_empty());
        begin_run_node(run, "ask", 1);
        publish_run(run, "ask", 1, "Hel");
        publish_run(run, "ask", 1, "lo");
        assert_eq!(
            drain(&mut live),
            vec![
                RunToken::Begin {
                    node_id: "ask".into(),
                    epoch: 1
                },
                delta("ask", "Hel"),
                delta("ask", "lo"),
            ]
        );
        let (late, late_live) = subscribe_run(run);
        assert_eq!(late, vec![("ask".to_owned(), "Hello".to_owned())]);
        finish_run_node(run, "ask", 1);
        assert!(hub().runs.lock().unwrap().map.contains_key(&run));
        drop((live, late_live));
        release_run(run);
        assert!(!hub().runs.lock().unwrap().map.contains_key(&run));
    }

    #[test]
    fn idle_run_entries_are_dropped_when_the_node_finishes() {
        let run = -42;
        begin_run_node(run, "ask", 1);
        publish_run(run, "ask", 1, "x");
        finish_run_node(run, "ask", 1);
        assert!(!hub().runs.lock().unwrap().map.contains_key(&run));
    }

    /// A worker that lost its lease keeps publishing after the step was taken
    /// over. Nothing it sends reaches the new attempt: not text, not the end
    /// of the stream, not a gap marker.
    #[test]
    fn an_overtaken_attempt_cannot_touch_the_attempt_that_replaced_it() {
        let run = -43;
        let (_, mut live) = subscribe_run(run);
        begin_run_node(run, "ask", 1);
        publish_run(run, "ask", 1, "old ");
        begin_run_node(run, "ask", 2);
        publish_run(run, "ask", 2, "new ");
        let refused = ops_guard::counted(Counter::StaleStreamDropped);
        publish_run(run, "ask", 1, "STALE ");
        begin_run_node(run, "ask", 1);
        finish_run_node(run, "ask", 1);
        abandon_run_node(run, "ask", 1);
        hub_gap(run, "ask", 1, 99);
        publish_run(run, "ask", 2, "text");
        assert!(ops_guard::counted(Counter::StaleStreamDropped) >= refused + 4);
        assert_eq!(
            drain(&mut live),
            vec![
                RunToken::Begin {
                    node_id: "ask".into(),
                    epoch: 1
                },
                delta("ask", "old "),
                RunToken::Begin {
                    node_id: "ask".into(),
                    epoch: 2
                },
                delta("ask", "new "),
                delta("ask", "text"),
            ]
        );
        // A late reader sees only the current attempt, still in progress.
        let (snapshot, late) = subscribe_run(run);
        assert_eq!(snapshot, vec![("ask".to_owned(), "new text".to_owned())]);
        finish_run_node(run, "ask", 2);
        assert_eq!(
            drain(&mut live),
            vec![RunToken::NodeDone {
                node_id: "ask".into()
            }]
        );
        drop((live, late));
        release_run(run);
    }

    /// Repeated or reordered events of the current attempt are harmless:
    /// a second `begin` does not erase text, and text before `begin` starts the attempt.
    #[test]
    fn duplicate_and_early_events_of_the_current_attempt_are_idempotent() {
        let run = -44;
        let (_, mut live) = subscribe_run(run);
        publish_run(run, "ask", 3, "a");
        begin_run_node(run, "ask", 3);
        publish_run(run, "ask", 3, "b");
        finish_run_node(run, "ask", 3);
        finish_run_node(run, "ask", 3);
        assert_eq!(
            drain(&mut live),
            vec![
                RunToken::Begin {
                    node_id: "ask".into(),
                    epoch: 3
                },
                delta("ask", "a"),
                delta("ask", "b"),
                RunToken::NodeDone {
                    node_id: "ask".into()
                },
                RunToken::NodeDone {
                    node_id: "ask".into()
                },
            ]
        );
        let (snapshot, late) = subscribe_run(run);
        assert_eq!(snapshot, vec![("ask".to_owned(), "ab".to_owned())]);
        drop((live, late));
        release_run(run);
    }

    /// Bytes this run holds, and whether the hub's total still equals the sum over all runs.
    fn held(run: i64) -> (usize, bool) {
        let runs = hub().runs.lock().unwrap();
        let total: usize = runs.map.values().map(RunTokens::bytes).sum();
        (
            runs.map.get(&run).map_or(0, RunTokens::bytes),
            total == runs.bytes,
        )
    }

    /// Text kept for late readers is bounded per node; a watcher still gets everything.
    #[test]
    fn kept_text_is_bounded_and_accounted_while_watchers_get_it_all() {
        let run = -45;
        let (_, mut live) = subscribe_run(run);
        let piece = "x".repeat(1024);
        for _ in 0..40 {
            publish_run(run, "ask", 1, &piece);
        }
        assert_eq!(drain(&mut live).len(), 41);
        let (snapshot, late) = subscribe_run(run);
        assert_eq!(snapshot[0].1.len(), MAX_BACKLOG_BYTES);
        assert_eq!(held(run), (MAX_BACKLOG_BYTES, true));
        // A new attempt frees what the old one held.
        begin_run_node(run, "ask", 2);
        assert_eq!(held(run), (0, true));
        publish_run(run, "ask", 2, "abc");
        assert_eq!(held(run), (3, true));
        finish_run_node(run, "ask", 2);
        drop((live, late));
        release_run(run);
        assert_eq!(held(run), (0, true));
    }

    /// The janitor forgets finished runs nobody watches, and runs whose
    /// attempt never ended once they have been silent past the idle limit.
    #[test]
    fn the_sweep_forgets_unwatched_runs_that_ended_or_went_silent() {
        let (ended, silent, watched) = (-46, -47, -48);
        begin_run_node(silent, "ask", 1);
        publish_run(silent, "ask", 1, "partial");
        let (_, watching) = subscribe_run(watched);
        begin_run_node(watched, "ask", 1);
        {
            // An ended run that still has an entry: its last reader left without releasing it.
            let (_, reader) = subscribe_run(ended);
            begin_run_node(ended, "ask", 1);
            finish_run_node(ended, "ask", 1);
            drop(reader);
        }
        let now = std::time::Instant::now();
        sweep(now);
        let known = |run: i64| hub().runs.lock().unwrap().map.contains_key(&run);
        assert!(!known(ended) && known(silent) && known(watched));
        let idle = Duration::from_millis(ops_guard::limits().stream_idle_ms as u64);
        let evicted = ops_guard::counted(Counter::StreamRunsEvicted);
        sweep(now + idle + Duration::from_secs(1));
        assert!(!known(silent), "a run silent past the limit kept its text");
        assert!(known(watched), "a run someone is watching was forgotten");
        assert!(ops_guard::counted(Counter::StreamRunsEvicted) > evicted);
        drop(watching);
        finish_run_node(watched, "ask", 1);
    }

    #[test]
    fn a_full_relay_queue_drops_text_as_gaps_and_keeps_every_marker() {
        let mut queue = RelayQueue::default();
        let chunk = |kind: &'static str, text: &str| Chunk {
            run_id: 9,
            node_id: "ask".into(),
            epoch: 4,
            kind,
            text: text.into(),
        };
        queue.chunks.extend([
            chunk(relay_store::KIND_BEGIN, ""),
            chunk(relay_store::KIND_DELTA, "kept"),
            chunk(relay_store::KIND_DELTA, "more"),
            chunk(relay_store::KIND_DONE, ""),
        ]);
        queue.bytes = 8;
        queue.gaps.insert((9, "ask".into(), 4), 120);
        // A batch never exceeds its row limit, and gap markers ride along.
        let first = next_relay_batch(&mut queue, 2);
        assert_eq!(
            first
                .iter()
                .map(|chunk| (chunk.kind, chunk.text.as_str()))
                .collect::<Vec<_>>(),
            vec![("begin", ""), ("delta", "kept"), ("gap", "120")]
        );
        assert_eq!(
            (queue.chunks.len(), queue.bytes, queue.gaps.len()),
            (2, 4, 0)
        );
        // The write fails: the text becomes a gap, the marker goes back in front.
        requeue_failed_batch(&mut queue, first);
        assert_eq!(queue.gaps[&(9, "ask".to_owned(), 4)], 124);
        assert_eq!(
            queue
                .chunks
                .iter()
                .map(|chunk| chunk.kind)
                .collect::<Vec<_>>(),
            vec!["begin", "delta", "done"]
        );
        assert_eq!(queue.bytes, 4);
    }

    /// Saturation: a model floods the queue while nothing drains it (the store
    /// is not taking writes). Memory held stays under the limits however much
    /// arrives, every dropped byte is accounted for, and markers still fit.
    #[test]
    fn a_flooded_relay_queue_stays_inside_its_limits() {
        let limits = ops_guard::Limits {
            stream_queue_events: 64,
            stream_queue_bytes: 256 * 1024,
            ..ops_guard::Limits::default()
        };
        let mut queue = RelayQueue::default();
        let piece = "0123456789abcdef".repeat(64);
        let (mut offered, mut kept) = (0usize, 0usize);
        // Sixteen attempts take turns, which defeats joining and fills the event limit too.
        for round in 0..4_000 {
            for attempt in 0..16 {
                offered += piece.len();
                if queue.offer(
                    &limits,
                    (attempt, "ask", 1),
                    relay_store::KIND_DELTA,
                    &piece,
                ) {
                    kept += piece.len();
                }
            }
            if round % 500 == 0 {
                assert!(queue.offer(&limits, (round, "ask", 1), relay_store::KIND_DONE, ""));
            }
        }
        assert_eq!(offered, 4_000 * 16 * 1_024);
        assert!(queue.bytes <= limits.stream_queue_bytes, "{}", queue.bytes);
        assert_eq!(queue.bytes, kept);
        let markers = queue
            .chunks
            .iter()
            .filter(|chunk| chunk.kind == relay_store::KIND_DONE)
            .count();
        assert_eq!(markers, 8);
        assert!(
            queue.chunks.len() <= limits.stream_queue_events + markers,
            "{}",
            queue.chunks.len()
        );
        assert_eq!(queue.gaps.values().sum::<u64>() as usize, offered - kept);
        assert_eq!(
            queue.gaps.len(),
            16,
            "one gap counter per attempt, not per dropped event"
        );
        // Draining returns everything in bounded batches and leaves the queue empty.
        let mut drained = 0;
        loop {
            let batch = next_relay_batch(&mut queue, 32);
            if batch.is_empty() {
                break;
            }
            assert!(batch.len() <= 32 + 16);
            drained += batch
                .iter()
                .filter(|chunk| chunk.kind == relay_store::KIND_DELTA)
                .map(|chunk| chunk.text.len())
                .sum::<usize>();
        }
        assert_eq!((drained, queue.bytes, queue.chunks.len()), (kept, 0, 0));
    }

    #[tokio::test]
    async fn a_stream_ends_as_soon_as_its_session_is_revoked() {
        use futures_util::StreamExt;
        let revoked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let access = Access::for_test(revoked.clone());
        let (sender, receiver) = mpsc::channel::<u8>(4);
        let mut stream = Box::pin(guarded(receiver, access));
        sender.send(1).await.unwrap();
        assert_eq!(stream.next().await, Some(Ok(1)));
        revoked.store(true, Ordering::Release);
        sender.send(2).await.unwrap();
        // The event queued after the revocation is never delivered.
        let ended = tokio::time::timeout(Duration::from_secs(3), stream.next()).await;
        assert_eq!(ended, Ok(None));
        // Ending the stream drops the receiver, which stops whatever feeds it.
        drop(stream);
        assert!(sender.is_closed());
    }

    #[tokio::test]
    async fn a_silent_stream_also_ends_when_its_session_is_revoked() {
        use futures_util::StreamExt;
        let revoked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (_sender, receiver) = mpsc::channel::<u8>(4);
        let mut stream = Box::pin(guarded(receiver, Access::for_test(revoked.clone())));
        let waiting = tokio::spawn(async move { stream.next().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        let before = ops_guard::counted(Counter::StreamsRevoked);
        revoked.store(true, Ordering::Release);
        let ended = tokio::time::timeout(SESSION_POLL * 4, waiting).await;
        assert_eq!(ended.unwrap().unwrap(), None);
        assert!(ops_guard::counted(Counter::StreamsRevoked) > before);
    }
}

/// The canvas's stream of a run's live text and a reader who does not read.
/// The body of the response is the receiver: held and never read, it is a
/// reader who is connected and takes nothing. The test plays the worker.
#[cfg(test)]
mod reader_wait_tests {
    use super::*;
    use crate::published_apps_api::stream_fixture as fixture;
    use reddington::model::{Payload, StartRun};

    fn queued_run(store: &Store, workflow_id: &str, run_id: i64) -> i64 {
        fixture::publish(store, workflow_id, json!({"trigger_type": "manual"}));
        fixture::skip_to(store, workflow_id, run_id);
        let run = store
            .lock()
            .unwrap()
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: workflow_id.into(),
                    input: Payload::new(),
                    idempotency_key: None,
                    revision: None,
                },
                now_ms(),
            )
            .unwrap()
            .run_id;
        assert_eq!(run, run_id);
        run
    }

    /// The name an event is sent under, read from how it is written.
    fn name(event: &SseEvent) -> String {
        let written = format!("{event:?}");
        let from = written.find("event: ").expect("a named event") + "event: ".len();
        written[from..]
            .chars()
            .take_while(|letter| letter.is_ascii_alphanumeric() || *letter == '_')
            .collect()
    }

    fn write_words(run: i64, words: usize) {
        begin_run_node(run, "ask", 1);
        for _ in 0..words {
            publish_run(run, "ask", 1, "word ");
        }
    }

    #[tokio::test]
    async fn a_reader_who_does_not_read_is_given_up_on_and_holds_the_run_no_longer() {
        let _turn = fixture::STALLED_TURN.lock().await;
        let store = fixture::store();
        let run = queued_run(&store, "tokens-stalled", 31);
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let (backlog, tokens) = subscribe_run(run);
        let (outlet, mut body) = Outlet::sized(2, Duration::from_millis(250));
        let stream = tokio::spawn(follow_run_tokens(
            store.clone(),
            run,
            backlog,
            tokens,
            outlet,
        ));
        write_words(run, 6);
        assert_eq!(run_readers(run), Some(1));

        // The run has not ended and the reader has not left: only the wait
        // for a reader who takes nothing ends this.
        tokio::time::timeout(Duration::from_secs(5), stream)
            .await
            .expect("the stream stopped waiting for its reader")
            .unwrap();
        assert!(ops_guard::counted(Counter::StreamsStalled) > stalled);
        // The run's text is kept (its node is still writing), with no reader.
        assert_eq!(run_readers(run), Some(0));
        assert_eq!(store.lock().unwrap().run(run).unwrap().state, "queued");

        // What was queued can still be read. Then the stream is over, and
        // it does not say that the run ended.
        let mut read = Vec::new();
        while let Some(event) = body.recv().await {
            read.push(name(&event));
        }
        assert_eq!(read, ["node_begin", "token"]);
    }

    #[tokio::test]
    async fn a_reader_who_reads_gets_every_word_and_the_end() {
        let _turn = fixture::STALLED_TURN.lock().await;
        let store = fixture::store();
        let run = queued_run(&store, "tokens-read", 32);
        let (backlog, tokens) = subscribe_run(run);
        // The same short wait and the same small queue: a reader who keeps
        // reading is never the one waited for.
        let (outlet, mut body) = Outlet::sized(2, Duration::from_millis(250));
        let stream = tokio::spawn(follow_run_tokens(
            store.clone(),
            run,
            backlog,
            tokens,
            outlet,
        ));
        let reader = tokio::spawn(async move {
            let mut read = Vec::new();
            while let Some(event) = body.recv().await {
                read.push(name(&event));
            }
            read
        });
        write_words(run, 40);
        finish_run_node(run, "ask", 1);
        store.lock().unwrap().cancel(run, now_ms()).unwrap();

        tokio::time::timeout(Duration::from_secs(10), stream)
            .await
            .expect("the stream ended with the run")
            .unwrap();
        let read = reader.await.unwrap();
        assert_eq!(read.first().map(String::as_str), Some("node_begin"));
        assert_eq!(read.iter().filter(|event| *event == "token").count(), 40);
        assert_eq!(read.last().map(String::as_str), Some("end"));
        assert_eq!(read.iter().filter(|event| *event == "end").count(), 1);
        // Ended and read by nobody: the run's text is not kept for this reader.
        assert_eq!(run_readers(run), None);
    }

    #[tokio::test]
    async fn a_reader_who_leaves_a_silent_run_is_let_go_at_once() {
        let _turn = fixture::STALLED_TURN.lock().await;
        let store = fixture::store();
        let run = queued_run(&store, "tokens-left", 34);
        let (backlog, tokens) = subscribe_run(run);
        // A wait far longer than this test: leaving is not waiting.
        let (outlet, body) = Outlet::sized(2, Duration::from_secs(600));
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let stream = tokio::spawn(follow_run_tokens(
            store.clone(),
            run,
            backlog,
            tokens,
            outlet,
        ));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(run_readers(run), Some(1));
        // Nothing is written and the run has not ended: only the reader's leaving ends this.
        let begun = std::time::Instant::now();
        drop(body);
        tokio::time::timeout(Duration::from_secs(5), stream)
            .await
            .expect("the stream noticed that its reader left")
            .unwrap();
        assert!(
            begun.elapsed() < Duration::from_secs(2),
            "{:?}",
            begun.elapsed()
        );
        assert_eq!(run_readers(run), None);
        assert_eq!(ops_guard::counted(Counter::StreamsStalled), stalled);
    }

    #[tokio::test]
    async fn a_reader_who_stops_reading_at_the_end_gets_no_end_after_a_hole() {
        let _turn = fixture::STALLED_TURN.lock().await;
        let store = fixture::store();
        let run = queued_run(&store, "tokens-late", 33);
        let (backlog, tokens) = subscribe_run(run);
        let (outlet, mut body) = Outlet::sized(2, Duration::from_millis(250));
        // The run is over before the stream looks, with more text than the
        // queue holds: the last words cannot all be handed over.
        write_words(run, 6);
        finish_run_node(run, "ask", 1);
        store.lock().unwrap().cancel(run, now_ms()).unwrap();
        let stream = tokio::spawn(follow_run_tokens(
            store.clone(),
            run,
            backlog,
            tokens,
            outlet,
        ));
        tokio::time::timeout(Duration::from_secs(5), stream)
            .await
            .expect("the stream stopped waiting for its reader")
            .unwrap();
        let mut read = Vec::new();
        while let Some(event) = body.recv().await {
            read.push(name(&event));
        }
        assert_eq!(read.len(), 2);
        assert!(!read.iter().any(|event| event == "end"), "{read:?}");
        assert_eq!(run_readers(run), None);
    }

    #[tokio::test]
    async fn the_last_event_of_a_stream_waits_for_its_reader_only_so_long() {
        let _turn = fixture::STALLED_TURN.lock().await;
        // Room in the queue: handed over at once.
        let (sender, mut body) = mpsc::channel::<u8>(1);
        assert!(send_last_within(&sender, 1, Duration::from_millis(250)).await);

        // The queue is full and nobody reads: given up on, and counted.
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let begun = std::time::Instant::now();
        let sent = tokio::time::timeout(
            Duration::from_secs(5),
            send_last_within(&sender, 2, Duration::from_millis(250)),
        )
        .await
        .expect("the last event stopped waiting for its reader");
        assert!(!sent);
        assert!(begun.elapsed() >= Duration::from_millis(250));
        assert!(ops_guard::counted(Counter::StreamsStalled) > stalled);

        // A reader who takes what is queued gets the next one.
        assert_eq!(body.recv().await, Some(1));
        assert!(send_last_within(&sender, 3, Duration::from_millis(250)).await);
        assert_eq!(body.recv().await, Some(3));

        // A reader who left is not waited for at all, and is not counted.
        drop(body);
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let begun = std::time::Instant::now();
        assert!(!send_last_within(&sender, 4, Duration::from_secs(30)).await);
        assert!(begun.elapsed() < Duration::from_secs(5));
        assert_eq!(ops_guard::counted(Counter::StreamsStalled), stalled);
    }
}
