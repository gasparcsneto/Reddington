//! HTTP admission for published workflow apps, OpenAI-compatible APIs, and runner pages.
use crate::identity::{self, Access};
use crate::token_streams::{self, RunToken};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::answer_stream::{AnswerStream, Changed, answer_node};
use reddington::model::Error;
use reddington::openai_responses::{self as responses, ResponsesRequest};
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

/// Follows an admitted run to its end. When its workflow ends in one model
/// node, that node's text is handed on, as `frame` shapes it, while it is
/// written. Returns how the run ended and what of its answer was sent.
pub(crate) async fn follow_answer(
    store: Store,
    run_id: i64,
    sender: &tokio::sync::mpsc::Sender<Frame>,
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
            caller_gone |= sender.send(frame(&text)).await.is_err();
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
            if let Some(text) = live_text(&mut live, &node, Ok(token)) {
                let _ = sender.send(frame(&text)).await;
            }
        }
    }
    drop(tokens);
    token_streams::release_run(run_id);
    let run = match run {
        Some(run) => run,
        // The caller hung up. The run goes on and is counted, as it is for a
        // caller who hangs up while waiting for the whole answer.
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

fn completion_stream(store: Store, mut wire: Wire) -> Response {
    let (sender, receiver) = tokio::sync::mpsc::channel::<Frame>(8);
    let run_id = wire.run_id;
    tokio::spawn(async move {
        for frame in wire.open() {
            if sender.send(frame).await.is_err() {
                return;
            }
        }
        let (run, live) = follow_answer(
            store.clone(),
            run_id,
            &sender,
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
            if sender.send(frame).await.is_err() {
                return;
            }
        }
        if let Some(frame) = wire.end() {
            let _ = sender.send(frame).await;
        }
    });
    sse_response(receiver)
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
