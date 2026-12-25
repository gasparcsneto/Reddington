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
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, State};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::{self, Stream};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::run_token_relay::{self as relay_store, Chunk};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::{Notify, broadcast, mpsc, watch};

const MAX_BACKLOG_BYTES: usize = 32 * 1024;
const RUN_CHANNEL: usize = 512;
const RUN_POLL: Duration = Duration::from_millis(300);
/// How long a worker gathers text before writing one batch for the server.
const RELAY_FLUSH: Duration = Duration::from_millis(120);
/// How often the server looks for relayed text while runs are active, and when idle.
const BRIDGE_POLL: Duration = Duration::from_millis(200);
const BRIDGE_IDLE_POLL: Duration = Duration::from_millis(1_000);
const BRIDGE_ACTIVE: Duration = Duration::from_secs(10);
const BRIDGE_BATCH: usize = 500;
/// After a run ends, how long its last relayed text may still be on its way.
const RELAY_MARGIN: Duration = Duration::from_millis(80);
const RELAY_SETTLE: Duration = Duration::from_secs(2);

/// The newest relayed row the bridge has republished.
static BRIDGE_CURSOR: AtomicI64 = AtomicI64::new(0);
/// Whether any worker process has relayed text to this server.
static RELAY_SEEN: AtomicBool = AtomicBool::new(false);

fn bridge_wake() -> &'static Notify {
    static WAKE: OnceLock<Notify> = OnceLock::new();
    WAKE.get_or_init(Notify::new)
}

/// Call when a run has just ended, before closing its token stream: waits
/// briefly for text a worker process relayed for it. A worker writes its last
/// batch a moment after the step result, and the bridge reads it a moment
/// later still. Returns at once when this server does all the work itself.
pub(crate) async fn settle_relay(store: Store) {
    if reddington::queue_workers::configured() > 0 && !RELAY_SEEN.load(Ordering::Relaxed) {
        return;
    }
    tokio::time::sleep(RELAY_FLUSH + RELAY_MARGIN).await;
    let Ok(latest) = db(store, |s| s.latest_run_token_chunk_id()).await else {
        return;
    };
    let deadline = std::time::Instant::now() + RELAY_SETTLE;
    while BRIDGE_CURSOR.load(Ordering::Acquire) < latest && std::time::Instant::now() < deadline {
        bridge_wake().notify_one();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Set only in a `reddington worker` process: where run tokens go on their way to the server.
static RELAY: OnceLock<mpsc::UnboundedSender<Chunk>> = OnceLock::new();

fn relay(run_id: i64, node_id: &str, kind: &'static str, text: &str) {
    if let Some(sender) = RELAY.get() {
        let _ = sender.send(Chunk {
            run_id,
            node_id: node_id.to_owned(),
            kind,
            text: text.to_owned(),
        });
    }
}

/// Makes this process hand its run tokens to the server through the store.
/// Text is gathered for a moment and written as one batch, so a fast model
/// costs a few writes a second, not one per token.
pub(crate) fn start_relay(store: Store) -> tokio::task::JoinHandle<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel();
    let _ = RELAY.set(sender);
    tokio::spawn(async move {
        while let Some(first) = receiver.recv().await {
            let mut batch = vec![first];
            tokio::time::sleep(RELAY_FLUSH).await;
            while let Ok(next) = receiver.try_recv() {
                batch.push(next);
            }
            let batch = relay_store::coalesce(batch);
            // Losing a batch only costs live preview: the step's output is stored on its own.
            let _ = db(store.clone(), move |s| {
                s.append_run_token_chunks(&batch, now_ms())
            })
            .await;
        }
    })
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
    loop {
        let rows = db(store.clone(), move |s| {
            s.run_token_chunks_after(cursor, BRIDGE_BATCH)
        })
        .await
        .unwrap_or_default();
        if rows.is_empty() {
            let active = last_seen.elapsed() < BRIDGE_ACTIVE || has_subscribers();
            let pause = if active {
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
        RELAY_SEEN.store(true, Ordering::Relaxed);
        for row in rows {
            cursor = row.id;
            match row.kind.as_str() {
                relay_store::KIND_BEGIN => begin_run_node(row.run_id, &row.node_id),
                relay_store::KIND_DELTA => publish_run(row.run_id, &row.node_id, &row.text),
                relay_store::KIND_DONE => finish_run_node(row.run_id, &row.node_id),
                relay_store::KIND_ABANDON => abandon_run(row.run_id),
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
        .values()
        .any(|tokens| tokens.sender.receiver_count() > 0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RunToken {
    Delta { node_id: String, delta: String },
    NodeDone { node_id: String },
}

struct RunTokens {
    sender: broadcast::Sender<RunToken>,
    backlog: BTreeMap<String, String>,
    streaming: usize,
}

#[derive(Default)]
struct Hub {
    cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
    runs: Mutex<HashMap<i64, RunTokens>>,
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

    #[cfg(test)]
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

fn entry(runs: &mut HashMap<i64, RunTokens>, run_id: i64) -> &mut RunTokens {
    runs.entry(run_id).or_insert_with(|| RunTokens {
        sender: broadcast::channel(RUN_CHANNEL).0,
        backlog: BTreeMap::new(),
        streaming: 0,
    })
}

pub(crate) fn begin_run_node(run_id: i64, node_id: &str) {
    relay(run_id, node_id, relay_store::KIND_BEGIN, "");
    let mut runs = hub().runs.lock().unwrap();
    let tokens = entry(&mut runs, run_id);
    tokens.streaming += 1;
    tokens.backlog.remove(node_id);
}

pub(crate) fn publish_run(run_id: i64, node_id: &str, delta: &str) {
    relay(run_id, node_id, relay_store::KIND_DELTA, delta);
    let mut runs = hub().runs.lock().unwrap();
    let tokens = entry(&mut runs, run_id);
    let text = tokens.backlog.entry(node_id.to_owned()).or_default();
    if text.len() + delta.len() <= MAX_BACKLOG_BYTES {
        text.push_str(delta);
    }
    let _ = tokens.sender.send(RunToken::Delta {
        node_id: node_id.to_owned(),
        delta: delta.to_owned(),
    });
}

pub(crate) fn finish_run_node(run_id: i64, node_id: &str) {
    relay(run_id, node_id, relay_store::KIND_DONE, "");
    let mut runs = hub().runs.lock().unwrap();
    let Some(tokens) = runs.get_mut(&run_id) else {
        return;
    };
    tokens.streaming = tokens.streaming.saturating_sub(1);
    let _ = tokens.sender.send(RunToken::NodeDone {
        node_id: node_id.to_owned(),
    });
    if tokens.streaming == 0 && tokens.sender.receiver_count() == 0 {
        runs.remove(&run_id);
    }
}

pub(crate) fn subscribe_run(run_id: i64) -> (Vec<(String, String)>, broadcast::Receiver<RunToken>) {
    let mut runs = hub().runs.lock().unwrap();
    let tokens = entry(&mut runs, run_id);
    let backlog = tokens
        .backlog
        .iter()
        .map(|(node, text)| (node.clone(), text.clone()))
        .collect();
    (backlog, tokens.sender.subscribe())
}

pub(crate) fn release_run(run_id: i64) {
    let mut runs = hub().runs.lock().unwrap();
    if runs
        .get(&run_id)
        .is_some_and(|tokens| tokens.streaming == 0 && tokens.sender.receiver_count() == 0)
    {
        runs.remove(&run_id);
    }
}

/// Resolves once the run is cancelled, so work still in flight for it can be
/// dropped. It polls the store, which also covers a cancel issued by another
/// process sharing the database.
pub(crate) async fn run_cancelled(store: Store, run_id: i64) {
    loop {
        tokio::time::sleep(RUN_POLL).await;
        let cancelled = db(store.clone(), move |s| s.run(run_id))
            .await
            .is_ok_and(|view| view.state == "cancelled");
        if cancelled {
            return;
        }
    }
}

/// Forgets the nodes of a run whose step was dropped mid-stream.
pub(crate) fn abandon_run(run_id: i64) {
    relay(run_id, "", relay_store::KIND_ABANDON, "");
    let mut runs = hub().runs.lock().unwrap();
    if let Some(tokens) = runs.get_mut(&run_id) {
        tokens.streaming = 0;
        if tokens.sender.receiver_count() == 0 {
            runs.remove(&run_id);
        }
    }
}

pub(crate) fn event(name: &str, payload: Value) -> SseEvent {
    SseEvent::default().event(name).data(payload.to_string())
}

pub(crate) fn sse(
    receiver: mpsc::Receiver<SseEvent>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let stream = stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|event| (Ok(event), receiver))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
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

fn token_event(token: RunToken) -> SseEvent {
    match token {
        RunToken::Delta { node_id, delta } => {
            event("token", json!({"node_id": node_id, "delta": delta}))
        }
        RunToken::NodeDone { node_id } => event("node_done", json!({"node_id": node_id})),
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
    let (backlog, mut tokens) = subscribe_run(id);
    // Someone is watching: have the bridge look for relayed text right away.
    bridge_wake().notify_one();
    let (sender, receiver) = mpsc::channel(64);
    tokio::spawn(async move {
        for (node_id, text) in backlog {
            let snapshot = event("snapshot", json!({"node_id": node_id, "text": text}));
            if sender.send(snapshot).await.is_err() {
                break;
            }
        }
        loop {
            let token = tokio::select! {
                _ = sender.closed() => break,
                token = tokens.recv() => match token {
                    Ok(token) => Some(token),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                _ = tokio::time::sleep(RUN_POLL) => None,
            };
            if let Some(token) = token {
                if sender.send(token_event(token)).await.is_err() {
                    break;
                }
                continue;
            }
            let state = match db(store.clone(), move |s| s.run(id)).await {
                Ok(view) => view.state,
                Err(_) => break,
            };
            if !matches!(state.as_str(), "queued" | "running" | "waiting_human") {
                settle_relay(store.clone()).await;
                while let Ok(token) = tokens.try_recv() {
                    let _ = sender.send(token_event(token)).await;
                }
                let _ = sender
                    .send(event("end", json!({"run_id": id, "state": state})))
                    .await;
                break;
            }
        }
        drop(tokens);
        release_run(id);
    });
    Ok(sse(receiver))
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

    #[test]
    fn run_tokens_reach_subscribers_and_late_joiners_get_a_snapshot() {
        let run = -41;
        begin_run_node(run, "ask");
        let (backlog, mut live) = subscribe_run(run);
        assert!(backlog.is_empty());
        publish_run(run, "ask", "Hel");
        publish_run(run, "ask", "lo");
        assert_eq!(
            live.try_recv().unwrap(),
            RunToken::Delta {
                node_id: "ask".into(),
                delta: "Hel".into()
            }
        );
        let (late, late_live) = subscribe_run(run);
        assert_eq!(late, vec![("ask".to_owned(), "Hello".to_owned())]);
        finish_run_node(run, "ask");
        assert!(hub().runs.lock().unwrap().contains_key(&run));
        drop((live, late_live));
        release_run(run);
        assert!(!hub().runs.lock().unwrap().contains_key(&run));
    }

    #[test]
    fn idle_run_entries_are_dropped_when_the_node_finishes() {
        let run = -42;
        begin_run_node(run, "ask");
        publish_run(run, "ask", "x");
        finish_run_node(run, "ask");
        assert!(!hub().runs.lock().unwrap().contains_key(&run));
    }
}
