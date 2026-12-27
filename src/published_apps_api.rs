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
    let deadline = Instant::now() + RUN_TIMEOUT;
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

/// Admits a run for a published app. Returns its id and when it was asked for.
async fn submit_app(
    store: Store,
    app: &PublishedApp,
    input: reddington::model::Payload,
    source: &'static str,
) -> Result<(i64, i64), Error> {
    let started = now_ms();
    let app = app.clone();
    let admission = db(store, move |store| {
        store.submit_published_run_from(&app, input, started, source)
    })
    .await
    .map_err(|error| error.0)?;
    Ok((admission.run_id, started))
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
) -> Result<(PublishedApp, reddington::model::RunView, i64), Error> {
    let (run_id, started) = submit_app(store.clone(), &app, input, source).await?;
    let (updated, run) = finish_app(store, app.slug.clone(), run_id).await?;
    Ok((updated, run, started))
}

/// What the run's model calls came to. A run whose record cannot be read counts as none.
async fn run_spend(store: Store, run_id: i64) -> reddington::run_limits::Spent {
    db(store, move |store| store.run_limits_view(run_id))
        .await
        .map(|view| view.spent)
        .unwrap_or_default()
}

/// Why a run gave no completion, as an OpenAI error object.
fn completion_failure(run: &reddington::model::RunView) -> (StatusCode, Value) {
    let (status, kind, message) = if terminal_state(&run.state) {
        (
            StatusCode::BAD_GATEWAY,
            "run_failed",
            format!("run {} ended in {}", run.id, run.state),
        )
    } else {
        (
            StatusCode::GATEWAY_TIMEOUT,
            "run_unfinished",
            format!("run {} was still {} when the wait ended", run.id, run.state),
        )
    };
    (
        status,
        json!({
            "error": { "message": message, "type": "server_error", "code": kind },
            "reddington_run_id": run.id,
        }),
    )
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
fn completion_stream(store: Store, app: PublishedApp, run_id: i64, started: i64) -> Response {
    let (sender, receiver) = tokio::sync::mpsc::channel::<String>(8);
    tokio::spawn(async move {
        let frame = |delta: Value, finish: Option<&str>, usage: Option<Value>| {
            openai_chunk(&app, run_id, started, delta, finish, usage).to_string()
        };
        if sender
            .send(frame(
                json!({"role": "assistant", "content": ""}),
                None,
                None,
            ))
            .await
            .is_err()
        {
            return;
        }
        let mut live = AnswerStream::default();
        let run = match live_answer_node(store.clone(), run_id).await {
            None => wait_for_run(store.clone(), run_id).await,
            Some(node) => {
                let (backlog, mut tokens) = token_streams::subscribe_run(run_id);
                let mut waiting: Vec<String> = backlog
                    .into_iter()
                    .filter(|(id, _)| *id == node)
                    .filter_map(|(_, text)| live.push(&text))
                    .collect();
                // While the model writes, the wait does not run out.
                let mut deadline = Instant::now() + RUN_TIMEOUT;
                let mut open = true;
                let mut caller_gone = false;
                let run = loop {
                    for text in waiting.drain(..) {
                        caller_gone |= sender
                            .send(frame(json!({"content": text}), None, None))
                            .await
                            .is_err();
                    }
                    if caller_gone {
                        break None;
                    }
                    tokio::select! {
                        token = tokens.recv(), if open => {
                            open = !matches!(token, Err(RecvError::Closed));
                            if matches!(&token, Ok(RunToken::Delta { node_id, .. }) if *node_id == node) {
                                deadline = Instant::now() + RUN_TIMEOUT;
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
                            let _ = sender
                                .send(frame(json!({"content": text}), None, None))
                                .await;
                        }
                    }
                }
                drop(tokens);
                token_streams::release_run(run_id);
                match run {
                    Some(run) => run,
                    // The caller hung up. The run goes on and is counted, as it
                    // is for a caller who hangs up while waiting for the whole answer.
                    None => wait_for_run(store.clone(), run_id).await,
                }
            }
        };
        let counted = {
            let slug = app.slug.clone();
            db(store.clone(), move |store| {
                store.record_published_invocation(&slug, now_ms())
            })
            .await
        };
        let frames = match (run, counted) {
            (Ok(run), Ok(_)) if run.state == "succeeded" => {
                let usage = openai_usage(&run_spend(store, run_id).await);
                let sent_live = !live.sent().is_empty();
                match live.finish(&run_output_text(&run)) {
                    Ok(rest) => {
                        let mut frames = Vec::new();
                        if !sent_live || !rest.is_empty() {
                            frames.push(frame(json!({"content": rest}), None, None));
                        }
                        frames.push(frame(json!({}), Some("stop"), Some(usage)));
                        frames
                    }
                    // Sent text cannot be taken back, and a stop would say it is the answer.
                    Err(Changed) => vec![
                        json!({"error": {
                            "message": "the stored answer is not what was sent while it was written; read the run for it",
                            "type": "server_error",
                            "code": "answer_changed",
                        }, "reddington_run_id": run_id})
                        .to_string(),
                    ],
                }
            }
            // No completion: the client gets an error frame, never a stand-in answer.
            (Ok(run), Ok(_)) => vec![completion_failure(&run).1.to_string()],
            _ => vec![
                json!({"error": {
                    "message": "the run could not be read",
                    "type": "server_error",
                    "code": "run_unreadable",
                }, "reddington_run_id": run_id})
                .to_string(),
            ],
        };
        for frame in frames {
            if sender.send(frame).await.is_err() {
                return;
            }
        }
        let _ = sender.send("[DONE]".into()).await;
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|data| {
            (
                Ok::<_, std::convert::Infallible>(SseEvent::default().data(data)),
                receiver,
            )
        })
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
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
    match invoke_app(store, app, payload, source).await {
        Ok((updated, run, started)) => {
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
    let (run_id, started) = match submit_app(store.clone(), &app, payload, "api").await {
        Ok(admitted) => admitted,
        Err(error) => return crate::ApiError::from(error).into_response(),
    };
    if request.stream == Some(true) {
        return completion_stream(store, app, run_id, started);
    }
    match finish_app(store.clone(), app.slug.clone(), run_id).await {
        Ok((updated, run)) => {
            if run.state == "succeeded" {
                let spent = run_spend(store, run_id).await;
                return Json(openai_completion(&updated, &run, started, &spent)).into_response();
            }
            // Anything else is no completion: a client reading `choices`
            // would take whatever stood there for the model's answer.
            let (status, body) = completion_failure(&run);
            (status, Json(body)).into_response()
        }
        Err(error) => crate::ApiError::from(error).into_response(),
    }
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
