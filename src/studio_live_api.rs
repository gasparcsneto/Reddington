//! Studio HTTP admission for live SSE events, the approvals inbox, and workspaces.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use futures_util::stream::{self, Stream};
use reddington::approvals_inbox::{ApprovalDecision, ApprovalInboxItem, ApprovalQuery};
use reddington::model::Error;
use reddington::ports::ExecutionQueue;
use reddington::run_events::LiveRunEvent;
use reddington::studio_workspaces::{
    WorkspaceDraft, WorkspaceUpdate, WorkspaceView, resolve_workspace_id,
};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::time::Duration;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workspaces",
            get(list_workspaces)
                .post(create_workspace)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/workspaces/{id}",
            get(read_workspace)
                .put(update_workspace)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/approvals", get(list_approvals))
        .route(
            "/api/approvals/{run}/{node}/approve",
            post(approve_gate).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            "/api/approvals/{run}/{node}/deny",
            post(deny_gate).layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/events/stream", get(watch_workspace_events))
        .route("/api/runs/{id}/events/stream", get(watch_run_live_events))
}

pub fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    let raw = raw?;
    for pair in raw.split('&') {
        if let Some((key, value)) = pair.split_once('=')
            && key == name
        {
            return Some(value.replace('+', " "));
        }
    }
    None
}

pub fn query_workspace(raw: Option<&str>) -> Result<String, Error> {
    resolve_workspace_id(query_value(raw, "workspace_id").as_deref())
}

pub(crate) fn explicit_workspace(raw: Option<&str>) -> Result<Option<String>, Error> {
    query_value(raw, "workspace_id")
        .map(|value| resolve_workspace_id(Some(&value)))
        .transpose()
}

pub(crate) fn optional_query_i64(raw: Option<&str>, name: &str) -> Result<Option<i64>, Error> {
    query_value(raw, name)
        .map(|value| {
            value
                .parse::<i64>()
                .ok()
                .filter(|value| *value >= 0)
                .ok_or_else(|| Error::Invalid(format!("expected numeric {name} query parameter")))
        })
        .transpose()
}

pub fn wants_sse(headers: &HeaderMap) -> bool {
    headers
        .get(axum::http::header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.contains("text/event-stream"))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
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
    Ok(actor.to_owned())
}

fn query_i64(raw: Option<&str>, name: &str) -> Result<i64, Error> {
    Ok(optional_query_i64(raw, name)?.unwrap_or(0))
}

async fn list_workspaces(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Vec<WorkspaceView>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, |store| store.list_studio_workspaces()).await?,
    ))
}

async fn create_workspace(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<WorkspaceDraft>,
) -> ApiResult<(StatusCode, Json<WorkspaceView>)> {
    operator(&access, &identity)?;
    let created = db(store, move |store| {
        store.create_studio_workspace(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn read_workspace(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.studio_workspace(&id)).await?,
    ))
}

async fn update_workspace(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<WorkspaceUpdate>,
) -> ApiResult<Json<WorkspaceView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_studio_workspace(&id, update)
        })
        .await?,
    ))
}

async fn list_approvals(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<ApprovalInboxItem>>> {
    operator(&access, &identity)?;
    let workspace_id = query_workspace(query.as_deref())?;
    let state = query_value(query.as_deref(), "state");
    Ok(Json(
        db(store, move |store| {
            store.list_approvals(&ApprovalQuery {
                state,
                workspace_id: Some(workspace_id),
                limit: Some(100),
            })
        })
        .await?,
    ))
}

async fn approve_gate(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((run, node)): Path<(i64, String)>,
    Json(decision): Json<ApprovalDecision>,
) -> ApiResult<Json<ApprovalInboxItem>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.approve_inbox_gate(run, &node, &actor, decision.note, now_ms())
        })
        .await?,
    ))
}

async fn deny_gate(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((run, node)): Path<(i64, String)>,
    Json(decision): Json<ApprovalDecision>,
) -> ApiResult<Json<ApprovalInboxItem>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.deny_permission_gate(run, &node, &actor, decision.note, now_ms())
        })
        .await?,
    ))
}

struct LiveCursor {
    store: Store,
    access: identity::Access,
    run: Option<i64>,
    workspace_id: String,
    scoped_run: bool,
    cursor_gap: bool,
    after: i64,
    buffered: VecDeque<LiveRunEvent>,
    complete: bool,
}

async fn sse_from_cursor(
    cursor: LiveCursor,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let stream = stream::unfold(cursor, |mut c| async move {
        loop {
            if !c.access.active() {
                return None;
            }
            if std::mem::take(&mut c.cursor_gap) {
                return Some((
                    Ok(SseEvent::default()
                        .event("cursor_gap")
                        .data(r#"{"reason":"cursor_unavailable","resume_from":0}"#)),
                    c,
                ));
            }
            if let Some(event) = c.buffered.pop_front() {
                c.after = event.sequence;
                let payload =
                    serde_json::to_string(&event).expect("live event serialization is infallible");
                return Some((
                    Ok(SseEvent::default()
                        .id(c.after.to_string())
                        .event(event.event_type.clone())
                        .data(payload)),
                    c,
                ));
            }
            if c.complete {
                return None;
            }
            let (run, after, workspace_id) = (c.run, c.after, c.workspace_id.clone());
            let scoped_run = c.scoped_run;
            let batch = db(c.store.clone(), move |store| {
                if let Some(run) = run {
                    if scoped_run {
                        store.require_run_diagnostics_scope(run, &workspace_id)?;
                    }
                    let state = store.run_event_state(run)?;
                    let terminal =
                        !matches!(state.as_str(), "queued" | "running" | "waiting_human");
                    let events = store.live_run_events(run, after, 200)?;
                    Ok((terminal, events))
                } else {
                    let events = store.live_workspace_events(Some(&workspace_id), after, 200)?;
                    Ok((false, events))
                }
            })
            .await;
            match batch {
                Ok((terminal, events)) => {
                    c.complete = terminal && events.len() < 200;
                    c.buffered = events.into();
                    if c.buffered.is_empty() && !c.complete {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                }
                Err(_) => {
                    c.complete = true;
                    return Some((
                        Ok(SseEvent::default()
                            .event("store_error")
                            .data("stream unavailable")),
                        c,
                    ));
                }
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn resume_after(headers: &HeaderMap, query: Option<&str>) -> Result<i64, Error> {
    let resume = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    Ok(resume.max(query_i64(query, "after")?))
}

pub async fn watch_run_live_events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    let workspace_id = query_workspace(query.as_deref())?;
    let scoped_run = query_value(query.as_deref(), "workspace_id").is_some();
    if scoped_run
        && headers.get("last-event-id").is_some_and(|value| {
            value
                .to_str()
                .ok()
                .and_then(|raw| raw.parse::<i64>().ok())
                .is_none_or(|cursor| cursor < 0)
        })
    {
        return Err(Error::Invalid("expected a non-negative Last-Event-ID".into()).into());
    }
    let requested = resume_after(&headers, query.as_deref())?;
    let workspace = workspace_id.clone();
    let cursor_gap = db(store.clone(), move |store| {
        if !scoped_run {
            store.run(id)?;
            return Ok(false);
        }
        store.require_run_diagnostics_scope(id, &workspace)?;
        Ok(requested != 0 && !store.has_run_event_cursor(id, requested)?)
    })
    .await?;
    let cursor = LiveCursor {
        store,
        access,
        run: Some(id),
        workspace_id,
        scoped_run,
        cursor_gap,
        after: if cursor_gap { 0 } else { requested },
        buffered: VecDeque::new(),
        complete: false,
    };
    Ok(sse_from_cursor(cursor).await.into_response())
}

async fn watch_workspace_events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> ApiResult<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>> {
    operator(&access, &identity)?;
    let workspace_id = query_workspace(query.as_deref())?;
    db(store.clone(), {
        let workspace_id = workspace_id.clone();
        move |store| store.require_workspace(&workspace_id)
    })
    .await?;
    let cursor = LiveCursor {
        store,
        access,
        run: None,
        workspace_id,
        scoped_run: false,
        cursor_gap: false,
        after: resume_after(&headers, query.as_deref())?,
        buffered: VecDeque::new(),
        complete: false,
    };
    Ok(sse_from_cursor(cursor).await)
}
