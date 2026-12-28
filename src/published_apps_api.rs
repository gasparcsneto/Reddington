//! HTTP admission for published workflow apps, OpenAI-compatible APIs, and runner pages.
use crate::identity::{self, Access};
use crate::token_streams::{self, RunToken};
use crate::{ApiResult, Store, db, now_ms};
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::answer_stream::{AnswerStream, Changed, answer_node};
use reddington::model::Error;
use reddington::openai_responses::{self as responses, ResponsesRequest};
use reddington::ops_guard::{self, Counter};
use reddington::ports::{ExecutionQueue, WorkflowStore};
use reddington::published_apps::{
    ChatCompletionsRequest, PublishDraft, PublishedApp, RunAppResponse, authorize_published_app,
    chat_payload, duration_ms, html_escape, normalize_run_payload, openai_chunk, openai_completion,
    openai_models, openai_usage, resolve_model_slug, run_output_text, run_output_value,
    terminal_state,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

const RUN_TIMEOUT: Duration = Duration::from_secs(20);

pub fn management_routes() -> Router<Store> {
    Router::new()
        .route("/api/published", get(list_published))
        .route(
            "/api/workflows/{id}/publish",
            get(read_publish)
                .post(publish_workflow)
                .delete(unpublish_workflow)
                .layer(DefaultBodyLimit::max(32 * 1024)),
        )
}

pub fn public_routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/run/{slug}",
            post(run_published).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/run/{slug}/with-files", post(run_with_files))
        .route(
            "/v1/chat/completions",
            post(chat_completions).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/responses",
            post(create_response).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/v1/models", get(list_models))
        .route("/app/{slug}", get(runner_page))
        .route(
            "/app-runner.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../web/app-runner.js"),
                )
            }),
        )
        .route(
            "/app-runner.css",
            get(|| async {
                (
                    [("content-type", "text/css; charset=utf-8")],
                    include_str!("../web/app-runner.css"),
                )
            }),
        )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() {
        return Err(Error::Forbidden);
    }
    let actor = access.actor();
    if !reddington::model::valid_id(actor) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn workspace_from_query(query: Option<&str>) -> Result<String, Error> {
    crate::studio_live_api::query_workspace(query)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"unauthorized","message":"Valid bearer token required"})),
    )
        .into_response()
}

fn authorization_header(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
}

async fn list_published(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<PublishedApp>>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.list_published_apps(&workspace_id)).await?,
    ))
}

async fn read_publish(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<PublishedApp>> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.published_app_for_workflow(&id, &workspace_id)
        })
        .await?,
    ))
}

async fn publish_workflow(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
    Json(mut draft): Json<PublishDraft>,
) -> ApiResult<(StatusCode, Json<PublishedApp>)> {
    operator(&access, &identity)?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = Some(workspace_from_query(query.as_deref())?);
    }
    let existed = {
        let workflow_id = id.clone();
        let workspace_id = draft
            .workspace_id
            .clone()
            .unwrap_or_else(|| "default".into());
        db(store.clone(), move |store| {
            Ok(store
                .published_app_for_workflow(&workflow_id, &workspace_id)
                .is_ok())
        })
        .await?
    };
    let app = db(store, move |store| {
        store.publish_workflow_app(&id, draft, now_ms())
    })
    .await?;
    let status = if existed {
        StatusCode::OK
    } else {
        StatusCode::CREATED
    };
    Ok((status, Json(app)))
}

async fn unpublish_workflow(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace_id = workspace_from_query(query.as_deref())?;
    db(store, move |store| {
        store.unpublish_workflow_app(&id, &workspace_id, now_ms())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn wait_for_run(store: Store, run_id: i64) -> Result<reddington::model::RunView, Error> {
    wait_for(store, run_id, RUN_TIMEOUT).await
}

async fn wait_for(
    store: Store,
    run_id: i64,
    patience: Duration,
) -> Result<reddington::model::RunView, Error> {
    let deadline = Instant::now() + patience;
    loop {
        let view = db(store.clone(), move |store| store.run(run_id))
            .await
            .map_err(|error| error.0)?;
        if terminal_state(&view.state) || Instant::now() >= deadline {
            return Ok(view);
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

/// Admits a run for a published app, under the caller's `Idempotency-Key`
/// if one was sent. Returns its id and when it was asked for. The last value
/// is true when the key named the run of an earlier request and nothing was
/// started.
async fn submit_keyed(
    store: Store,
    app: &PublishedApp,
    input: reddington::model::Payload,
    source: &'static str,
    key: Option<String>,
) -> Result<(i64, i64, bool), Error> {
    let started = now_ms();
    let app = app.clone();
    let admission = db(store, move |store| {
        store.submit_published_request(&app, input, started, source, key.as_deref())
    })
    .await
    .map_err(|error| error.0)?;
    Ok((admission.run_id, started, admission.reused))
}

/// Waits for an admitted run and counts the invocation.
async fn finish_app(
    store: Store,
    slug: String,
    run_id: i64,
) -> Result<(PublishedApp, reddington::model::RunView), Error> {
    let run = wait_for_run(store.clone(), run_id).await?;
    let updated = db(store, move |store| {
        store.record_published_invocation(&slug, now_ms())
    })
    .await
    .map_err(|error| error.0)?;
    Ok((updated, run))
}

async fn invoke_app(
    store: Store,
    app: PublishedApp,
    input: reddington::model::Payload,
    source: &'static str,
    key: Option<String>,
) -> Result<(PublishedApp, reddington::model::RunView, i64, bool), Error> {
    let (run_id, started, replayed) = submit_keyed(store.clone(), &app, input, source, key).await?;
    let (updated, run) = finish_app(store, app.slug.clone(), run_id).await?;
    Ok((updated, run, started, replayed))
}

/// The caller's `Idempotency-Key`, if one was sent. A header that is not
/// text is refused instead of being read as "no key": the caller asked for
/// a request that is safe to send again and would not get one.
fn idempotency_header(headers: &HeaderMap) -> Result<Option<String>, Error> {
    match headers.get(reddington::published_apps::IDEMPOTENCY_HEADER) {
        None => Ok(None),
        Some(value) => value
            .to_str()
            .map(|key| Some(key.to_owned()))
            .map_err(|_| Error::Invalid("Idempotency-Key must be visible ASCII text".into())),
    }
}

/// Admits the run of a request in one of OpenAI's shapes, under the caller's
/// `Idempotency-Key` if one was sent. A request sent again starts nothing:
/// it names the run of the first, and the time given back is when that run
/// was started, so the object the caller reads says `created` as the first
/// answer did. The last value is true for such a request.
async fn admit_openai(
    store: Store,
    app: &PublishedApp,
    payload: reddington::model::Payload,
    headers: &HeaderMap,
) -> Result<(i64, i64, bool), Error> {
    let key = idempotency_header(headers)?;
    let (run_id, started, replayed) = submit_keyed(store.clone(), app, payload, "api", key).await?;
    if !replayed {
        return Ok((run_id, started, false));
    }
    let first = db(store, move |store| store.run(run_id))
        .await
        .map_err(|error| error.0)?;
    Ok((run_id, first.created_ms, true))
}

/// Says on the answer that it is the answer of an earlier request's run.
fn mark_replayed(mut response: Response, replayed: bool) -> Response {
    if replayed {
        response.headers_mut().insert(
            reddington::published_apps::REPLAYED_HEADER,
            axum::http::HeaderValue::from_static("true"),
        );
    }
    response
}

/// What the run's model calls came to. A run whose record cannot be read counts as none.
async fn run_spend(store: Store, run_id: i64) -> reddington::run_limits::Spent {
    db(store, move |store| store.run_limits_view(run_id))
        .await
        .map(|view| view.spent)
        .unwrap_or_default()
}

/// Why a run gave no answer: a code and a sentence.
pub(crate) fn run_failure(run: &reddington::model::RunView) -> (&'static str, String) {
    if terminal_state(&run.state) {
        (
            "run_failed",
            format!("run {} ended in {}", run.id, run.state),
        )
    } else {
        (
            "run_unfinished",
            format!("run {} was still {} when the wait ended", run.id, run.state),
        )
    }
}

/// Why a run gave no completion, as an OpenAI error object.
fn completion_failure(run: &reddington::model::RunView) -> (StatusCode, Value) {
    let (kind, message) = run_failure(run);
    let status = if terminal_state(&run.state) {
        StatusCode::BAD_GATEWAY
    } else {
        StatusCode::GATEWAY_TIMEOUT
    };
    (
        status,
        json!({
            "error": { "message": message, "type": "server_error", "code": kind },
            "reddington_run_id": run.id,
        }),
    )
}

/// The answer to a caller whose run gave none. The run happened: asking
/// again starts another, with whatever the workflow does done twice. Clients
/// that retry a 5xx by themselves are told not to, in the header they read.
fn no_answer(run: &reddington::model::RunView) -> Response {
    let (status, body) = completion_failure(run);
    (status, [("x-should-retry", "false")], Json(body)).into_response()
}

/// One live event of a run, as text of the answer that may be sent now.
fn live_text(
    live: &mut AnswerStream,
    node: &str,
    token: Result<RunToken, RecvError>,
) -> Option<String> {
    match token {
        Ok(RunToken::Delta { node_id, delta }) if node_id == node => live.push(&delta),
        Ok(RunToken::Begin { node_id, .. }) if node_id == node => {
            live.restart();
            None
        }
        Ok(RunToken::Gap { node_id, .. }) if node_id == node => {
            live.lost();
            None
        }
        // This reader fell behind and events were dropped for it.
        Err(RecvError::Lagged(_)) => {
            live.lost();
            None
        }
        _ => None,
    }
}

/// The node of the run's workflow whose live text is the answer, if it has one.
async fn live_answer_node(store: Store, run_id: i64) -> Option<String> {
    db(store, move |store| {
        let run = store.run(run_id)?;
        let revision = store.revision(&run.workflow_id, Some(run.revision))?;
        Ok(answer_node(&revision.workflow).map(str::to_owned))
    })
    .await
    .ok()
    .flatten()
}

/// The answer to a client that asked for `stream: true`: server-sent
/// `chat.completion.chunk` frames ending in `[DONE]`. The opening frame goes
/// out as soon as the run is admitted. When the workflow ends in one model
/// node, that node's text is sent while it is written: whole words only,
/// redacted as the stored answer is. When the run ends the stored answer
/// decides: what is still missing is sent (all of it, for a workflow that
/// ends otherwise), and a stream whose sent text is not how the stored answer
/// begins ends with an error frame instead of a stop.
/// One server-sent event: its data and, where the form names events, its name.
pub(crate) struct Frame {
    event: Option<&'static str>,
    data: String,
}

impl Frame {
    /// An event with a name and a JSON body.
    pub(crate) fn named_json(event: &'static str, body: Value) -> Self {
        Self {
            event: Some(event),
            data: body.to_string(),
        }
    }
}

/// The form a live answer is sent in. What is sent when is the same for all.
enum Form {
    /// `chat.completion.chunk` frames ending in `[DONE]`.
    Chat,
    /// The typed events of a response.
    Response(Box<responses::Events>),
    /// The workflow's own endpoint: `run`, `text`, then `done` or `error`.
    Run,
}

struct Wire {
    app: PublishedApp,
    run_id: i64,
    started: i64,
    form: Form,
}

impl Wire {
    fn chunk(&self, delta: Value, finish: Option<&str>, usage: Option<Value>) -> Frame {
        Frame {
            event: None,
            data: openai_chunk(&self.app, self.run_id, self.started, delta, finish, usage)
                .to_string(),
        }
    }

    fn named((event, body): responses::Event) -> Frame {
        Frame {
            event: Some(event),
            data: body.to_string(),
        }
    }

    /// What opens the stream, before any text.
    fn open(&mut self) -> Vec<Frame> {
        match &mut self.form {
            Form::Response(events) => events.open().into_iter().map(Self::named).collect(),
            Form::Chat => {
                vec![self.chunk(json!({"role": "assistant", "content": ""}), None, None)]
            }
            Form::Run => vec![Frame::named_json(
                "run",
                json!({"run_id": self.run_id, "slug": self.app.slug}),
            )],
        }
    }

    /// More text of the answer.
    fn text(&mut self, text: &str) -> Frame {
        match &mut self.form {
            Form::Response(events) => Self::named(events.delta(text)),
            Form::Chat => self.chunk(json!({"content": text}), None, None),
            Form::Run => Frame::named_json("text", json!({"text": text})),
        }
    }

    /// The answer is whole. `rest` is what of it was not sent while it was
    /// written; `sent_live` says whether anything was.
    fn stop(
        &mut self,
        run: &reddington::model::RunView,
        rest: &str,
        sent_live: bool,
        spent: &reddington::run_limits::Spent,
    ) -> Vec<Frame> {
        match &mut self.form {
            Form::Response(events) => {
                let mut frames = Vec::new();
                if !rest.is_empty() {
                    frames.push(Self::named(events.delta(rest)));
                }
                frames.extend(events.completed(spent).into_iter().map(Self::named));
                frames
            }
            Form::Chat => {
                let mut frames = Vec::new();
                if !sent_live || !rest.is_empty() {
                    frames.push(self.chunk(json!({"content": rest}), None, None));
                }
                frames.push(self.chunk(json!({}), Some("stop"), Some(openai_usage(spent))));
                frames
            }
            // The text events together are the answer as text; `done` is what
            // a caller who did not ask for a stream reads.
            Form::Run => {
                let mut frames = Vec::new();
                if !rest.is_empty() {
                    frames.push(Frame::named_json("text", json!({"text": rest})));
                }
                let done = RunAppResponse {
                    ok: true,
                    slug: self.app.slug.clone(),
                    run_id: run.id,
                    status: run.state.clone(),
                    output: run_output_value(run),
                    duration_ms: duration_ms(run, self.started),
                };
                frames.push(Frame::named_json(
                    "done",
                    serde_json::to_value(done).unwrap_or(Value::Null),
                ));
                frames
            }
        }
    }

    /// No answer: the error, never a stand-in answer. Sent text cannot be
    /// taken back, and a stop would say it is the answer.
    fn failure(&mut self, code: &str, message: &str) -> Frame {
        match &mut self.form {
            Form::Response(events) => Self::named(events.failed(&format!("{message} ({code})"))),
            Form::Chat => Frame {
                event: None,
                data: json!({
                    "error": { "message": message, "type": "server_error", "code": code },
                    "reddington_run_id": self.run_id,
                })
                .to_string(),
            },
            Form::Run => Frame::named_json(
                "error",
                json!({
                    "error": { "code": code, "message": message },
                    "run_id": self.run_id,
                    "slug": self.app.slug,
                }),
            ),
        }
    }

    /// What closes the stream after its last event, if the form has a marker.
    fn end(&self) -> Option<Frame> {
        matches!(self.form, Form::Chat).then(|| Frame {
            event: None,
            data: "[DONE]".into(),
        })
    }
}

/// Events a stream may have written that its caller has not read yet.
const QUEUED_FRAMES: usize = 8;

/// Where a stream's events go: the queue the body of the response is read
/// from. A caller who stays connected and does not read fills it. The task
/// that writes the stream waits for room only so long, in all: after that
/// the stream is over for this caller, as it is for one who hung up, and the
/// run is followed to its end and recorded without them.
pub(crate) struct Outlet<T = Frame> {
    sender: Option<tokio::sync::mpsc::Sender<T>>,
    /// How much longer this stream may wait for its reader, in all.
    patience: Duration,
}

impl Outlet {
    /// A stream, and what the body of its response reads. `patience` is how
    /// long the stream waits, in all, for a reader that is not reading.
    pub(crate) fn open(patience: Duration) -> (Self, tokio::sync::mpsc::Receiver<Frame>) {
        Self::sized(QUEUED_FRAMES, patience)
    }

    /// With the wait the server is set to (`REDDINGTON_STREAM_READER_WAIT_SECS`).
    pub(crate) fn for_caller() -> (Self, tokio::sync::mpsc::Receiver<Frame>) {
        Self::open(Duration::from_millis(
            ops_guard::limits().stream_reader_wait_ms,
        ))
    }
}

impl<T> Outlet<T> {
    /// A stream of any kind of event, with room for `queued` of them.
    pub(crate) fn sized(
        queued: usize,
        patience: Duration,
    ) -> (Self, tokio::sync::mpsc::Receiver<T>) {
        let (sender, receiver) = tokio::sync::mpsc::channel(queued);
        let outlet = Self {
            sender: Some(sender),
            patience,
        };
        (outlet, receiver)
    }

    /// The same, with the wait the server is set to.
    pub(crate) fn for_reader(queued: usize) -> (Self, tokio::sync::mpsc::Receiver<T>) {
        Self::sized(
            queued,
            Duration::from_millis(ops_guard::limits().stream_reader_wait_ms),
        )
    }

    /// Returns when the reader is gone, or was given up on.
    pub(crate) async fn closed(&self) {
        if let Some(sender) = self.sender.as_ref() {
            sender.closed().await;
        }
    }

    /// Whether the caller can still be written to.
    pub(crate) fn is_open(&self) -> bool {
        self.sender
            .as_ref()
            .is_some_and(|sender| !sender.is_closed())
    }

    /// Hands one event over. False when it was not taken: the caller is
    /// gone, or did not read in time. Nothing is written after that, so a
    /// stream never goes on past a hole: what was queued can still be read,
    /// and then it ends without its last event.
    pub(crate) async fn send(&mut self, frame: T) -> bool {
        use tokio::sync::mpsc::error::{SendTimeoutError, TrySendError};
        let Some(sender) = self.sender.as_ref() else {
            return false;
        };
        let frame = match sender.try_send(frame) {
            Ok(()) => return true,
            Err(TrySendError::Closed(_)) => {
                self.sender = None;
                return false;
            }
            Err(TrySendError::Full(frame)) => frame,
        };
        let begun = Instant::now();
        let sent = sender.send_timeout(frame, self.patience).await;
        // The wait is spent, not renewed: a reader that takes one event
        // every so often cannot hold the stream's task for ever.
        self.patience = self.patience.saturating_sub(begun.elapsed());
        match sent {
            Ok(()) => true,
            Err(error) => {
                if matches!(error, SendTimeoutError::Timeout(_)) {
                    ops_guard::count(Counter::StreamsStalled, 1);
                }
                self.sender = None;
                false
            }
        }
    }
}

/// Follows an admitted run to its end. When its workflow ends in one model
/// node, that node's text is handed on, as `frame` shapes it, while it is
/// written. Returns how the run ended and what of its answer was sent.
/// A caller who does not take the text is not waited for past the outlet's
/// patience: the run is then followed as it is for a caller who hung up.
pub(crate) async fn follow_answer(
    store: Store,
    run_id: i64,
    outlet: &mut Outlet,
    frame: &mut (dyn FnMut(&str) -> Frame + Send),
    patience: Duration,
) -> (Result<reddington::model::RunView, Error>, AnswerStream) {
    let mut live = AnswerStream::default();
    let Some(node) = live_answer_node(store.clone(), run_id).await else {
        return (wait_for(store, run_id, patience).await, live);
    };
    let (backlog, mut tokens) = token_streams::subscribe_run(run_id);
    let mut waiting: Vec<String> = backlog
        .into_iter()
        .filter(|(id, _)| *id == node)
        .filter_map(|(_, text)| live.push(&text))
        .collect();
    // While the model writes, the wait does not run out.
    let mut deadline = Instant::now() + patience;
    let mut open = true;
    let mut caller_gone = false;
    let run = loop {
        for text in waiting.drain(..) {
            if !outlet.send(frame(&text)).await {
                caller_gone = true;
                break;
            }
        }
        if caller_gone {
            break None;
        }
        tokio::select! {
            token = tokens.recv(), if open => {
                open = !matches!(token, Err(RecvError::Closed));
                if matches!(&token, Ok(RunToken::Delta { node_id, .. }) if *node_id == node) {
                    deadline = Instant::now() + patience;
                }
                waiting.extend(live_text(&mut live, &node, token));
                continue;
            }
            _ = tokio::time::sleep(Duration::from_millis(40)) => {}
        }
        match db(store.clone(), move |store| store.run(run_id)).await {
            Ok(view) if terminal_state(&view.state) || Instant::now() >= deadline => {
                break Some(Ok(view));
            }
            Ok(_) => {}
            Err(error) => break Some(Err(error.0)),
        }
    };
    if run.is_some() {
        // Text still on its way, also from a separate worker process.
        token_streams::settle_relay(store.clone(), run_id).await;
        while let Ok(token) = tokens.try_recv() {
            if let Some(text) = live_text(&mut live, &node, Ok(token))
                && !outlet.send(frame(&text)).await
            {
                break;
            }
        }
    }
    drop(tokens);
    token_streams::release_run(run_id);
    let run = match run {
        Some(run) => run,
        // The caller hung up, or stayed and did not read. The run goes on
        // and is counted, as it is for a caller who hangs up while waiting
        // for the whole answer.
        None => wait_for(store, run_id, patience).await,
    };
    (run, live)
}

/// The frames a task writes, as the body of a server-sent-event response.
pub(crate) fn sse_response(receiver: tokio::sync::mpsc::Receiver<Frame>) -> Response {
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|frame| {
            // The name goes first: the fields are written in the order they are set.
            let event = match frame.event {
                Some(name) => SseEvent::default().event(name),
                None => SseEvent::default(),
            }
            .data(frame.data);
            (Ok::<_, std::convert::Infallible>(event), receiver)
        })
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

fn completion_stream(store: Store, wire: Wire) -> Response {
    let (outlet, receiver) = Outlet::for_caller();
    tokio::spawn(write_completion(store, wire, outlet));
    sse_response(receiver)
}

/// Writes a published answer as events. The call is counted when its run
/// has ended, before the last events are written and whether or not anyone
/// is still reading: what the caller does with the stream decides what they
/// are sent, never what is recorded.
async fn write_completion(store: Store, mut wire: Wire, mut outlet: Outlet) {
    let run_id = wire.run_id;
    for frame in wire.open() {
        if !outlet.send(frame).await {
            break;
        }
    }
    let (run, live) = follow_answer(
        store.clone(),
        run_id,
        &mut outlet,
        &mut |text| wire.text(text),
        RUN_TIMEOUT,
    )
    .await;
    let counted = {
        let slug = wire.app.slug.clone();
        db(store.clone(), move |store| {
            store.record_published_invocation(&slug, now_ms())
        })
        .await
    };
    if !outlet.is_open() {
        return;
    }
    let frames = match (run, counted) {
        (Ok(run), Ok(_)) if run.state == "succeeded" => {
            let spent = run_spend(store, run_id).await;
            let sent_live = !live.sent().is_empty();
            match live.finish(&run_output_text(&run)) {
                Ok(rest) => wire.stop(&run, &rest, sent_live, &spent),
                Err(Changed) => vec![wire.failure(
                    "answer_changed",
                    "the stored answer is not what was sent while it was written; read the run for it",
                )],
            }
        }
        (Ok(run), Ok(_)) => {
            let (code, message) = run_failure(&run);
            vec![wire.failure(code, &message)]
        }
        _ => vec![wire.failure("run_unreadable", "the run could not be read")],
    };
    for frame in frames {
        if !outlet.send(frame).await {
            return;
        }
    }
    if let Some(frame) = wire.end() {
        outlet.send(frame).await;
    }
}

/// Whether the caller asked for the answer as server-sent events.
fn wants_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get_all(header::ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|kind| {
            kind.split(';')
                .next()
                .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("text/event-stream"))
        })
}

async fn run_published(
    State(store): State<Store>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> Response {
    let app = match db(store.clone(), {
        let slug = slug.clone();
        move |store| store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(error) => return error.into_response(),
    };
    if authorize_published_app(&app, authorization_header(&headers)).is_err() {
        return unauthorized();
    }
    let payload = match normalize_run_payload(body.map(|Json(value)| value).unwrap_or(json!({}))) {
        Ok(payload) => payload,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    let source = if headers
        .get("x-reddington-source")
        .and_then(|value| value.to_str().ok())
        == Some("app")
    {
        "app"
    } else {
        "api"
    };
    let key = match idempotency_header(&headers) {
        Ok(key) => key,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    if wants_event_stream(&headers) {
        // A run that is not admitted is refused as JSON, as for every form.
        let (run_id, started, replayed) =
            match submit_keyed(store.clone(), &app, payload, source, key).await {
                Ok(admitted) => admitted,
                Err(error) => return crate::ApiError::from(error).into_response(),
            };
        let response = completion_stream(
            store,
            Wire {
                app,
                run_id,
                started,
                form: Form::Run,
            },
        );
        return mark_replayed(response, replayed);
    }
    match invoke_app(store, app, payload, source, key).await {
        Ok((updated, run, started, replayed)) => {
            // A run the wait gave up on is still going: say so, with its id,
            // and give no output, for there is none yet.
            let finished = terminal_state(&run.state);
            let body = Json(RunAppResponse {
                ok: run.state == "succeeded",
                slug: updated.slug,
                run_id: run.id,
                status: run.state.clone(),
                output: if finished {
                    run_output_value(&run)
                } else {
                    Value::Null
                },
                duration_ms: duration_ms(&run, started),
            });
            let response = if finished {
                body.into_response()
            } else {
                (StatusCode::ACCEPTED, body).into_response()
            };
            mark_replayed(response, replayed)
        }
        Err(error) => crate::ApiError::from(error).into_response(),
    }
}

/// A chat publication with a configured bearer is the only public caller
/// able to bring new files. Re-check the same publication under the store
/// lock after buffering, before any file is written.
async fn run_with_files(
    State(store): State<Store>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    use reddington::published_apps::{APP_FILE_BODY_BYTES, app_file_payload};
    use reddington::webhook_files::Room;
    let app = match db(store.clone(), {
        let slug = slug.clone();
        move |store| store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(error) => return error.into_response(),
    };
    let authorization = authorization_header(&headers).map(str::to_owned);
    if !app.auth_required || authorize_published_app(&app, authorization.as_deref()).is_err() {
        return unauthorized();
    }
    if app.mode != "chat" || headers.contains_key(reddington::published_apps::IDEMPOTENCY_HEADER) {
        return crate::ApiError::from(Error::Invalid(
            "attachments require a chat publication and do not support Idempotency-Key".into(),
        ))
        .into_response();
    }
    let Some(room) = Room::take(ops_guard::limits().webhook_files_at_once) else {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "1")],
            Json(json!({"error":"busy","message":"Too many calls with files; try again"})),
        )
            .into_response();
    };
    let bytes =
        match tokio::time::timeout(RUN_TIMEOUT, axum::body::to_bytes(body, APP_FILE_BODY_BYTES))
            .await
        {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(_)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
        };
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    let (mut payload, files) = match app_file_payload(content_type, &bytes) {
        Ok(parsed) => parsed,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    drop(bytes);
    let started = now_ms();
    let admitted = db(store.clone(), move |store| {
        let _room = room;
        let current = store.enabled_published_app_by_slug(&slug)?;
        if current.id != app.id
            || current.created_at != app.created_at
            || current.workflow_id != app.workflow_id
            || current.workspace_id != app.workspace_id
            || !current.auth_required
            || current.auth_env_var != app.auth_env_var
            || current.mode != "chat"
        {
            return Err(Error::Forbidden);
        }
        authorize_published_app(&current, authorization.as_deref())?;
        let _ = store.published_revision(&current)?;
        // The receipt's historical "webhook" tag means a file held for
        // incoming run input. This call does not change the trigger source.
        let (refs, kept) = store.keep_webhook_files(
            &current.workflow_id,
            &current.workspace_id,
            Default::default(),
            files,
        )?;
        if let Value::Object(refs) = refs {
            payload.extend(refs);
        }
        // On a submission error the receipts deliberately remain: the
        // source write can fail *after* the run was queued. Recovery checks
        // whether a run actually holds each file before deleting it.
        let admission = store.submit_published_request(&current, payload, now_ms(), "app", None)?;
        // If releasing fails, recovery will find the admitted run. Do not
        // report a failed admission after its effects are already queued.
        let _ = store.release_file_receipts(&kept.file_ids);
        Ok((current, admission.run_id))
    })
    .await;
    let (app, run_id) = match admitted {
        Ok(value) => value,
        Err(error) => return error.into_response(),
    };
    if wants_event_stream(&headers) {
        return completion_stream(
            store,
            Wire {
                app,
                run_id,
                started,
                form: Form::Run,
            },
        );
    }
    match finish_app(store, app.slug, run_id).await {
        Ok((updated, run)) => {
            let finished = terminal_state(&run.state);
            let body = Json(RunAppResponse {
                ok: run.state == "succeeded",
                slug: updated.slug,
                run_id: run.id,
                status: run.state.clone(),
                output: if finished {
                    run_output_value(&run)
                } else {
                    Value::Null
                },
                duration_ms: duration_ms(&run, started),
            });
            if finished {
                body.into_response()
            } else {
                (StatusCode::ACCEPTED, body).into_response()
            }
        }
        Err(error) => crate::ApiError::from(error).into_response(),
    }
}

async fn chat_completions(
    State(store): State<Store>,
    headers: HeaderMap,
    Json(request): Json<ChatCompletionsRequest>,
) -> Response {
    let slug = match resolve_model_slug(&request.model) {
        Ok(slug) => slug,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    let app = match db(store.clone(), {
        let slug = slug.clone();
        move |store| store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(error) => return error.into_response(),
    };
    if authorize_published_app(&app, authorization_header(&headers)).is_err() {
        return unauthorized();
    }
    let payload = match chat_payload(&request.messages) {
        Ok(payload) => payload,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    // A run that is not admitted is refused as JSON, whichever form was asked for.
    let (run_id, started, replayed) =
        match admit_openai(store.clone(), &app, payload, &headers).await {
            Ok(admitted) => admitted,
            Err(error) => return crate::ApiError::from(error).into_response(),
        };
    if request.stream == Some(true) {
        let response = completion_stream(
            store,
            Wire {
                app,
                run_id,
                started,
                form: Form::Chat,
            },
        );
        return mark_replayed(response, replayed);
    }
    let response = match finish_app(store.clone(), app.slug.clone(), run_id).await {
        Ok((updated, run)) => {
            if run.state == "succeeded" {
                let spent = run_spend(store, run_id).await;
                Json(openai_completion(&updated, &run, started, &spent)).into_response()
            } else {
                // Anything else is no completion: a client reading `choices`
                // would take whatever stood there for the model's answer.
                no_answer(&run)
            }
        }
        Err(error) => crate::ApiError::from(error).into_response(),
    };
    mark_replayed(response, replayed)
}

/// `POST /v1/responses`: the same run as a chat completion, asked for and
/// answered in the shape of the Responses API.
async fn create_response(
    State(store): State<Store>,
    headers: HeaderMap,
    Json(request): Json<ResponsesRequest>,
) -> Response {
    let slug = match resolve_model_slug(&request.model) {
        Ok(slug) => slug,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    let app = match db(store.clone(), {
        let slug = slug.clone();
        move |store| store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(error) => return error.into_response(),
    };
    if authorize_published_app(&app, authorization_header(&headers)).is_err() {
        return unauthorized();
    }
    let payload = match responses::messages(&request).and_then(|messages| chat_payload(&messages)) {
        Ok(payload) => payload,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    let (run_id, started, replayed) =
        match admit_openai(store.clone(), &app, payload, &headers).await {
            Ok(admitted) => admitted,
            Err(error) => return crate::ApiError::from(error).into_response(),
        };
    let instructions = request.instructions.filter(|text| !text.trim().is_empty());
    let shape = responses::Shape::new(&app, run_id, started, instructions);
    if request.stream == Some(true) {
        let response = completion_stream(
            store,
            Wire {
                app,
                run_id,
                started,
                form: Form::Response(Box::new(responses::Events::new(shape))),
            },
        );
        return mark_replayed(response, replayed);
    }
    let response = match finish_app(store.clone(), app.slug.clone(), run_id).await {
        Ok((_, run)) => {
            if run.state == "succeeded" {
                let spent = run_spend(store, run_id).await;
                Json(shape.completed(&run, &spent)).into_response()
            } else {
                // A response object with no output would read as an empty answer.
                no_answer(&run)
            }
        }
        Err(error) => crate::ApiError::from(error).into_response(),
    };
    mark_replayed(response, replayed)
}

async fn list_models(State(store): State<Store>) -> ApiResult<Json<Value>> {
    let apps = db(store, |store| store.list_enabled_published_apps()).await?;
    Ok(Json(openai_models(&apps)))
}

async fn runner_page(State(store): State<Store>, Path(slug): Path<String>) -> Response {
    let app = match db(store, move |store| {
        store.enabled_published_app_by_slug(&slug)
    })
    .await
    {
        Ok(app) => app,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Html("<!doctype html><title>Not found</title><p>Published app not found.</p>"),
            )
                .into_response();
        }
    };
    let schema = html_escape(&app.input_schema.to_string());
    let html = include_str!("../web/app-runner.html")
        .replace("{{SLUG}}", &html_escape(&app.slug))
        .replace("{{TITLE}}", &html_escape(&app.title))
        .replace("{{DESCRIPTION}}", &html_escape(&app.description))
        .replace("{{MODE}}", &html_escape(&app.mode))
        .replace("{{AUTH}}", if app.auth_required { "true" } else { "false" })
        .replace("{{SCHEMA}}", &schema);
    Html(html).into_response()
}

/// What the tests of an answer sent as events share: a store whose worker
/// and model are played by the test, so that no process, socket or model is
/// part of what is measured.
#[cfg(test)]
pub(crate) mod stream_fixture {
    use super::*;
    use reddington::model::{NodeKind, Payload, Publication, StartRun, Workflow};
    use reddington::sqlite::SqliteStore;
    use std::sync::{Arc, Mutex};

    /// The readers given up on are counted once for the whole program, and
    /// its tests run side by side. A test that makes a stream give up on
    /// its reader, or that says a reader was not counted, holds this for as
    /// long as it runs, so that the count it reads is its own.
    pub(crate) static STALLED_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    impl Frame {
        pub(crate) fn name(&self) -> Option<&'static str> {
            self.event
        }

        pub(crate) fn body(&self) -> Value {
            serde_json::from_str(&self.data).unwrap_or(Value::Null)
        }
    }

    pub(crate) fn store() -> Store {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let provider = json!({
            "id": "stand-in", "name": "Stand-in", "kind": "openai_compatible",
            "classification": "standard", "locality": "local", "model_id": "stand-in",
            "base_url": "http://127.0.0.1:9/v1", "enabled": true,
        });
        store
            .create_model_provider(serde_json::from_value(provider).unwrap(), "test", now_ms())
            .unwrap();
        Arc::new(Mutex::new(store))
    }

    /// A workflow that ends in one model node: its answer is sent while it is written.
    pub(crate) fn publish(store: &Store, id: &str, trigger: Value) -> Workflow {
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 30, "id": id, "name": id, "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": trigger},
                {"id": "ask", "kind": "llm",
                 "model": {"provider_id": "stand-in", "prompt": "{{input.prompt}}"}},
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
        }))
        .unwrap();
        store
            .lock()
            .unwrap()
            .publish(Publication {
                workflow: workflow.clone(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        workflow
    }

    /// Uses up run ids, so that the next run of this store is `next`. A
    /// run's live text is kept by run id for the whole process, and every
    /// test has a store of its own: each test takes a run id nobody else has.
    pub(crate) fn skip_to(store: &Store, workflow_id: &str, next: i64) {
        let mut store = store.lock().unwrap();
        for _ in 1..next {
            let run = store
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
            store.cancel(run, now_ms()).unwrap();
        }
    }

    pub(crate) fn prompt() -> Payload {
        json!({"prompt": "hi"}).as_object().cloned().unwrap()
    }

    pub(crate) fn words(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("word{n} ")).collect()
    }

    /// The worker and the model, by hand, once a reader is following the
    /// run: every step of the run is handed out and finished, and the model
    /// step writes `words` one at a time before it returns them as its
    /// reply. Answers with how many steps were handed out.
    pub(crate) async fn work(store: &Store, run_id: i64, words: Vec<String>) -> usize {
        let followed = tokio::time::timeout(Duration::from_secs(10), async {
            while token_streams::run_readers(run_id) != Some(1) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        followed.await.expect("nothing followed the run");
        let store = store.clone();
        let worker = tokio::task::spawn_blocking(move || {
            let mut steps = 0;
            loop {
                let claim = store.lock().unwrap().claim("by-hand", now_ms()).unwrap();
                let Some(claim) = claim else {
                    return steps;
                };
                assert_eq!(claim.run_id, run_id, "a step of another run was handed out");
                steps += 1;
                let output = if claim.node.kind == NodeKind::Llm {
                    token_streams::begin_run_node(run_id, &claim.node.id, claim.epoch);
                    for word in &words {
                        token_streams::publish_run(run_id, &claim.node.id, claim.epoch, word);
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    token_streams::finish_run_node(run_id, &claim.node.id, claim.epoch);
                    json!({"reply": words.concat().trim_end()})
                        .as_object()
                        .cloned()
                        .unwrap()
                } else {
                    claim.input.clone()
                };
                store
                    .lock()
                    .unwrap()
                    .finish(&claim, &output, now_ms())
                    .unwrap();
            }
        });
        worker.await.unwrap()
    }

    /// Everything a stream wrote, once its writer is done with it.
    pub(crate) async fn read_all(mut body: tokio::sync::mpsc::Receiver<Frame>) -> Vec<Frame> {
        let mut frames = Vec::new();
        while let Some(frame) = body.recv().await {
            frames.push(frame);
        }
        frames
    }
}

#[cfg(test)]
mod stream_tests {
    use super::stream_fixture::*;
    use super::*;
    use reddington::published_apps::PublishDraft;

    fn frame() -> Frame {
        Frame::named_json("text", json!({"text": "x"}))
    }

    /// One event handed over, by a test that fails if that is waited for without end.
    async fn send(outlet: &mut Outlet) -> bool {
        tokio::time::timeout(Duration::from_secs(10), outlet.send(frame()))
            .await
            .expect("a reader that does not read was waited for without end")
    }

    #[tokio::test]
    async fn a_reader_that_takes_nothing_is_waited_for_once_and_then_never_again() {
        let _turn = STALLED_TURN.lock().await;
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let (mut outlet, body) = Outlet::open(Duration::from_millis(200));
        let begun = Instant::now();
        for _ in 0..QUEUED_FRAMES {
            assert!(send(&mut outlet).await);
        }
        assert!(
            begun.elapsed() < Duration::from_millis(150),
            "a queue with room was waited for"
        );
        // The queue is full and nobody reads: this one waits, and is not taken.
        let begun = Instant::now();
        assert!(!send(&mut outlet).await);
        let waited = begun.elapsed();
        assert!(
            waited >= Duration::from_millis(190) && waited < Duration::from_secs(5),
            "{waited:?}"
        );
        assert!(ops_guard::counted(Counter::StreamsStalled) > stalled);
        // After that nothing is written, and nothing is waited for.
        let begun = Instant::now();
        assert!(!send(&mut outlet).await && !outlet.is_open());
        assert!(begun.elapsed() < Duration::from_millis(100));
        // What was queued can still be read; then the stream ends.
        assert_eq!(read_all(body).await.len(), QUEUED_FRAMES);
    }

    #[tokio::test]
    async fn the_wait_for_a_slow_reader_is_spent_not_renewed() {
        let _turn = STALLED_TURN.lock().await;
        let (mut outlet, mut body) = Outlet::open(Duration::from_millis(1_000));
        for _ in 0..QUEUED_FRAMES {
            assert!(send(&mut outlet).await);
        }
        let begun = Instant::now();
        // One event is taken after half the wait, and none after it.
        let reader = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            body.recv().await;
            body
        });
        assert!(
            send(&mut outlet).await,
            "a reader that took an event in time was cut off"
        );
        assert!(!send(&mut outlet).await);
        // Half the wait was left: a wait that started again would end at 1.5 s.
        let waited = begun.elapsed();
        assert!(
            waited >= Duration::from_millis(950) && waited < Duration::from_millis(1_300),
            "{waited:?}"
        );
        drop(reader.await.unwrap());
    }

    #[tokio::test]
    async fn a_caller_who_hung_up_is_not_waited_for() {
        let _turn = STALLED_TURN.lock().await;
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        let (mut outlet, body) = Outlet::open(Duration::from_secs(60));
        assert!(outlet.is_open());
        drop(body);
        assert!(!outlet.is_open());
        let begun = Instant::now();
        assert!(!send(&mut outlet).await);
        assert!(begun.elapsed() < Duration::from_millis(100));
        // Leaving is not being given up on: nothing is counted.
        assert_eq!(ops_guard::counted(Counter::StreamsStalled), stalled);
    }

    #[tokio::test]
    async fn a_caller_who_hangs_up_while_waited_for_is_let_go_and_not_counted() {
        let _turn = STALLED_TURN.lock().await;
        let stalled = ops_guard::counted(Counter::StreamsStalled);
        // A wait far longer than this test: what ends it is the leaving.
        let (mut outlet, body) = Outlet::open(Duration::from_secs(600));
        for _ in 0..QUEUED_FRAMES {
            assert!(send(&mut outlet).await);
        }
        // The queue is full: the next event waits for the reader.
        let waiting = tokio::spawn(async move {
            let begun = Instant::now();
            (outlet.send(frame()).await, begun.elapsed())
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!waiting.is_finished());
        drop(body);
        let (taken, waited) = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the writer was let go when its reader left")
            .unwrap();
        assert!(!taken);
        assert!(waited < Duration::from_secs(2), "{waited:?}");
        assert_eq!(ops_guard::counted(Counter::StreamsStalled), stalled);
    }

    fn app(store: &Store, slug: &str) -> PublishedApp {
        publish(store, slug, json!({"trigger_type": "manual"}));
        let draft = PublishDraft {
            workspace_id: None,
            slug: slug.into(),
            title: slug.into(),
            description: String::new(),
            mode: "chat".into(),
            input_schema: None,
            auth_env_var: None,
            enabled: true,
            require_tests: None,
        };
        store
            .lock()
            .unwrap()
            .publish_workflow_app(slug, draft, now_ms())
            .unwrap()
    }

    fn admit(store: &Store, app: &PublishedApp) -> Wire {
        let started = now_ms();
        let run_id = store
            .lock()
            .unwrap()
            .submit_published_request(app, prompt(), started, "api", None)
            .unwrap()
            .run_id;
        Wire {
            app: app.clone(),
            run_id,
            started,
            form: Form::Run,
        }
    }

    fn invocations(store: &Store, slug: &str) -> i64 {
        let store = store.lock().unwrap();
        store
            .enabled_published_app_by_slug(slug)
            .unwrap()
            .invocation_count
    }

    #[tokio::test]
    async fn a_published_call_is_counted_while_its_caller_stays_and_reads_nothing() {
        let _turn = STALLED_TURN.lock().await;
        let store = store();
        let app = app(&store, "stall-app");
        skip_to(&store, "stall-app", 11);
        let wire = admit(&store, &app);
        let run_id = wire.run_id;
        assert_eq!(run_id, 11);
        // The body of the response, held and never read: a caller who is
        // connected and takes nothing.
        let (outlet, body) = Outlet::open(Duration::from_millis(250));
        let writer = tokio::spawn(write_completion(store.clone(), wire, outlet));
        // The model writes more than the queue holds.
        let steps = work(&store, run_id, words(40)).await;
        tokio::time::timeout(Duration::from_secs(20), writer)
            .await
            .expect("a caller who does not read held the stream's task")
            .unwrap();
        // The run was not stopped, and nothing in it ran twice.
        let run = store.lock().unwrap().run(run_id).unwrap();
        assert_eq!((run.state.as_str(), steps), ("succeeded", 2));
        assert!(
            store
                .lock()
                .unwrap()
                .claim("by-hand", now_ms())
                .unwrap()
                .is_none()
        );
        assert_eq!(invocations(&store, "stall-app"), 1);
        // Nothing follows the run's live text any more, and it is not kept.
        assert_eq!(token_streams::run_readers(run_id), None);
        // What was queued can be read; the stream then ends without `done`.
        let frames = read_all(body).await;
        assert_eq!(frames.len(), QUEUED_FRAMES);
        assert_eq!(frames[0].name(), Some("run"));
        assert!(frames[1..].iter().all(|frame| frame.name() == Some("text")));
    }

    #[tokio::test]
    async fn a_published_caller_who_reads_gets_the_whole_answer_and_is_counted_once() {
        let _turn = STALLED_TURN.lock().await;
        let store = store();
        let app = app(&store, "read-app");
        skip_to(&store, "read-app", 12);
        let wire = admit(&store, &app);
        let run_id = wire.run_id;
        let (outlet, body) = Outlet::open(Duration::from_millis(250));
        let reader = tokio::spawn(read_all(body));
        let writer = tokio::spawn(write_completion(store.clone(), wire, outlet));
        assert_eq!(work(&store, run_id, words(40)).await, 2);
        writer.await.unwrap();
        let frames = reader.await.unwrap();
        let text: String = frames
            .iter()
            .filter(|frame| frame.name() == Some("text"))
            .map(|frame| frame.body()["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(text, words(40).concat().trim_end());
        assert_eq!(frames.first().unwrap().name(), Some("run"));
        assert_eq!(frames.last().unwrap().name(), Some("done"));
        assert!(
            frames.len() > QUEUED_FRAMES,
            "the answer came as {} events",
            frames.len()
        );
        assert_eq!(invocations(&store, "read-app"), 1);
        assert_eq!(token_streams::run_readers(run_id), None);
    }
}
