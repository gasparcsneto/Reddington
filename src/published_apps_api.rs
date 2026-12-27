//! HTTP admission for published workflow apps, OpenAI-compatible APIs, and runner pages.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::published_apps::{
    ChatCompletionsRequest, PublishDraft, PublishedApp, RunAppResponse, authorize_published_app,
    chat_payload, duration_ms, html_escape, normalize_run_payload, openai_completion,
    openai_models, resolve_model_slug, run_output_value, terminal_state,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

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

async fn invoke_app(
    store: Store,
    app: PublishedApp,
    input: reddington::model::Payload,
    source: &'static str,
) -> Result<(PublishedApp, reddington::model::RunView, i64), Error> {
    let started = now_ms();
    let slug = app.slug.clone();
    let admission = {
        let app = app.clone();
        db(store.clone(), move |store| {
            store.submit_published_run_from(&app, input, started, source)
        })
        .await
        .map_err(|error| error.0)?
    };
    let run = wait_for_run(store.clone(), admission.run_id).await?;
    let updated = db(store, move |store| {
        store.record_published_invocation(&slug, now_ms())
    })
    .await
    .map_err(|error| error.0)?;
    Ok((updated, run, started))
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
    match invoke_app(store, app, payload, "api").await {
        Ok((updated, run, started)) => {
            if run.state == "succeeded" {
                return Json(openai_completion(&updated, &run, started)).into_response();
            }
            // Anything else is no completion: a client reading `choices`
            // would take whatever stood there for the model's answer.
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
                Json(json!({
                    "error": { "message": message, "type": "server_error", "code": kind },
                    "reddington_run_id": run.id,
                })),
            )
                .into_response()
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
