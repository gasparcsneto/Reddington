//! HTTP surface for compute hosts and their sessions. A person registers a
//! host and opens, denies or stops a session; no agent tool reaches these.
use crate::identity::{self, Access};
use crate::studio_live_api::query_workspace;
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use reddington::compute::{self, HostDraft, Session};
use reddington::model::Error;
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/compute", get(overview))
        .route("/api/compute/hosts", post(save_host))
        .route("/api/compute/hosts/{id}", delete(delete_host))
        .route("/api/compute/hosts/{id}/scan", post(scan_host))
        .route("/api/compute/hosts/{id}/test", post(test_host))
        .route("/api/compute/sessions", post(grant))
        .route("/api/compute/sessions/{id}/deny", post(deny))
        .route("/api/compute/sessions/{id}/stop", post(stop))
        .route("/api/compute/sessions/{id}/run", post(run))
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

/// Hosts whose session a request of this process is ending right now. The
/// janitor leaves them alone: it would stop the same jobs, and destroy the
/// same rented machine, at the same time.
static FINISHING: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<(String, String)>>,
> = std::sync::LazyLock::new(Default::default);

struct Finishing((String, String));

impl Finishing {
    fn hold(workspace: &str, host: &str) -> Self {
        let key = (workspace.to_owned(), host.to_owned());
        if let Ok(mut set) = FINISHING.lock() {
            set.insert(key.clone());
        }
        Self(key)
    }
}

impl Drop for Finishing {
    fn drop(&mut self) {
        if let Ok(mut set) = FINISHING.lock() {
            set.remove(&self.0);
        }
    }
}

pub(crate) fn finishing(workspace: &str, host: &str) -> bool {
    FINISHING
        .lock()
        .is_ok_and(|set| set.contains(&(workspace.to_owned(), host.to_owned())))
}

/// A provider's host is filled in and cleared by its rentals alone.
async fn not_rented(store: &Store, workspace: &str, id: &str) -> Result<(), Error> {
    let (workspace, id) = (workspace.to_owned(), id.to_owned());
    let rented = db(store.clone(), move |store| {
        store.is_compute_provider(&workspace, &id)
    })
    .await
    .map_err(|error| error.0)?;
    if rented {
        return Err(Error::Conflict(
            "this host belongs to a rental provider: change the provider, or approve a rental to open a session".into(),
        ));
    }
    Ok(())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn audit(
    store: &Store,
    workspace: String,
    session: &Session,
    action: &'static str,
    summary: String,
) {
    let (store, id, host) = (
        store.clone(),
        session.id.to_string(),
        session.host_id.clone(),
    );
    crate::spawn_as_caller(async move {
        let _ = db(store, move |store| {
            // The audit table knows no compute entity: it is recorded on its workspace.
            store.record_audit(
                reddington::studio_audit::AuditDraft {
                    workspace_id: &workspace,
                    entity_type: "workspace",
                    entity_id: &id,
                    entity_name: &host,
                    action,
                    summary: &summary,
                    metadata: json!({ "kind": "compute_session" }),
                },
                now_ms(),
            )
        })
        .await;
    });
}

async fn overview(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let (hosts, sessions) = db(store, move |store| {
        Ok((
            store.compute_hosts(&workspace)?,
            store.compute_sessions(&workspace, 30)?,
        ))
    })
    .await?;
    Ok(Json(json!({ "hosts": hosts, "sessions": sessions })))
}

async fn save_host(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<HostDraft>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    not_rented(&store, &workspace, &draft.id).await?;
    let host = db(store, move |store| {
        store.save_compute_host(&workspace, draft, now_ms())
    })
    .await?;
    Ok(Json(json!(host)))
}

async fn delete_host(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    not_rented(&store, &workspace, &id).await?;
    let removed = db(store, move |store| {
        store.delete_compute_host(&workspace, &id)
    })
    .await?;
    if !removed {
        return Err(Error::NotFound.into());
    }
    Ok(Json(json!({ "removed": true })))
}

/// Asks the host for its public keys. Nothing is stored: a person compares a
/// fingerprint with the machine's own and saves the host with that key.
async fn scan_host(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let host = db(store, move |store| store.compute_host(&workspace, &id)).await?;
    let keys = compute::scan(&host.host, host.port).await?;
    Ok(Json(
        json!({ "keys": keys, "pinned": host.host_key_fingerprint }),
    ))
}

/// Connects with the pinned key and reports what the machine is.
async fn test_host(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    let host = db(store, move |store| store.compute_host(&workspace, &id)).await?;
    let info = compute::probe(&compute::target(&host)?).await?;
    Ok(Json(json!({ "ok": true, "info": info })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    host_id: String,
    #[serde(default)]
    minutes: Option<u32>,
}

async fn grant(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Grant>,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    let workspace = query_workspace(query.as_deref())?;
    not_rented(&store, &workspace, &body.host_id).await?;
    // The machine is reached before the session opens: a host that does not
    // answer, or answers with another key, gets no session.
    let (lookup, host_id) = (workspace.clone(), body.host_id.clone());
    let host = db(store.clone(), move |store| {
        store.compute_host(&lookup, &host_id)
    })
    .await?;
    if host.host_key.is_none() {
        return Err(Error::Invalid(
            "pin the host's public key first: scan it, compare the fingerprint with the machine's, then save it".into(),
        )
        .into());
    }
    let info = compute::probe(&compute::target(&host)?).await?;
    let (scope, by, stored_info) = (workspace.clone(), actor.clone(), info.clone());
    let session = db(store.clone(), move |store| {
        let session =
            store.grant_compute_session(&scope, &body.host_id, body.minutes, &by, now_ms())?;
        store.set_compute_session_info(session.id, &stored_info)?;
        store.compute_session(session.id)
    })
    .await?;
    audit(
        &store,
        workspace,
        &session,
        "create",
        format!("Compute session opened for {} min", session.minutes),
    );
    Ok(Json(json!(session)))
}

/// A session is reached only inside the workspace it belongs to.
async fn owned(store: &Store, query: Option<&str>, id: i64) -> Result<Session, Error> {
    let workspace = query_workspace(query)?;
    let session = db(store.clone(), move |store| store.compute_session(id))
        .await
        .map_err(|error| error.0)?;
    if session.workspace_id != workspace {
        return Err(Error::NotFound);
    }
    Ok(session)
}

async fn deny(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    owned(&store, query.as_deref(), id).await?;
    let session = db(store.clone(), move |store| {
        store.deny_compute_session(id, &actor, now_ms())
    })
    .await?;
    audit(
        &store,
        session.workspace_id.clone(),
        &session,
        "dismiss",
        "Compute session request denied".into(),
    );
    Ok(Json(json!(session)))
}

/// Ends a session and stops what it left running on the host. The session
/// ends even when the host cannot be reached; the answer then says so.
pub(crate) async fn finish(
    store: &Store,
    id: i64,
    reason: &'static str,
) -> Result<Option<Value>, Error> {
    let ended = db(store.clone(), move |store| {
        let session = store.compute_session(id)?;
        // Held from before the session ends until its machine is dealt with.
        let held = Finishing::hold(&session.workspace_id, &session.host_id);
        let Some(session) = store.end_compute_session(id, reason, now_ms())? else {
            return Ok(None);
        };
        let host = store
            .compute_host(&session.workspace_id, &session.host_id)
            .ok();
        Ok(Some((session, host, held)))
    })
    .await
    .map_err(|error| error.0)?;
    let Some((session, host, _held)) = ended else {
        return Ok(None);
    };
    let stopped = match host.as_ref().map(compute::target) {
        Some(Ok(target)) => compute::stop_jobs(&target, session.id).await,
        Some(Err(error)) => Err(error),
        None => Err(Error::NotFound),
    };
    let (jobs_stopped, cleanup) = match stopped {
        Ok(count) => {
            let id = session.id;
            let _ = db(store.clone(), move |store| {
                store.mark_compute_session_cleaned(id, now_ms())
            })
            .await;
            (Some(count), "done".to_owned())
        }
        // The janitor keeps trying for an hour; after that it is a person's to do.
        Err(_) => (
            None,
            "the host did not confirm: it is retried for an hour; check the machine if it stays unreachable".to_owned(),
        ),
    };
    audit(
        store,
        session.workspace_id.clone(),
        &session,
        "delete",
        format!("Compute session ended ({reason})"),
    );
    // A rented machine is destroyed with its session.
    let rental =
        crate::compute_rental_api::after_session(store, &session.workspace_id, &session.host_id)
            .await;
    Ok(Some(json!({
        "session": session,
        "jobs_stopped": jobs_stopped,
        "cleanup": cleanup,
        "rental": rental,
    })))
}

async fn stop(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    owned(&store, query.as_deref(), id).await?;
    match finish(&store, id, "stopped").await? {
        Some(ended) => Ok(Json(ended)),
        None => Err(Error::Conflict("this session is not active".into()).into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    command: String,
    #[serde(default)]
    timeout_s: Option<u64>,
}

/// A person runs one command in an active session, from the Studio.
async fn run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    Json(body): Json<Command>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    if body.command.trim().is_empty() || body.command.len() > 8_000 {
        return Err(Error::Invalid("command must have 1 to 8000 characters".into()).into());
    }
    let session = owned(&store, query.as_deref(), id).await?;
    let (session, host) = db(store.clone(), move |store| {
        let (live, host) =
            store.use_compute_session(&session.workspace_id, &session.host_id, now_ms())?;
        if live.id != id {
            return Err(Error::Conflict("this session is not active".into()));
        }
        Ok((live, host))
    })
    .await?;
    let target = compute::target(&host)?;
    let running = compute::run(
        &target,
        session.id,
        &body.command,
        body.timeout_s.unwrap_or(30),
    );
    tokio::pin!(running);
    // A command still running is use, not idleness: the session is marked as
    // used while it runs. Marked only at the start, a command longer than the
    // host's idle allowance had its session ended, and itself stopped, midway.
    let mut beat = tokio::time::interval(std::time::Duration::from_secs(20));
    beat.tick().await;
    let output = loop {
        tokio::select! {
            output = &mut running => break output,
            _ = beat.tick() => {
                let _ = db(store.clone(), move |store| {
                    store.touch_compute_session(session.id, now_ms())
                })
                .await;
            }
        }
    };
    // A command that ran for a while is use, not idleness.
    let _ = db(store, move |store| {
        store.touch_compute_session(session.id, now_ms())
    })
    .await;
    Ok(Json(output?))
}

/// One janitor pass: ends sessions past their time or idle allowance.
pub(crate) async fn sweep(store: &Store) -> usize {
    let due = db(store.clone(), move |store| {
        store.due_compute_sessions(now_ms())
    })
    .await
    .unwrap_or_default();
    // Sessions that ended without the host's confirmation: the server went
    // down mid-cleanup, or the host could not be reached then.
    let owed = db(store.clone(), move |store| {
        store.uncleaned_compute_sessions(now_ms())
    })
    .await
    .unwrap_or_default();
    for (session, host) in owed {
        if finishing(&session.workspace_id, &session.host_id) {
            continue;
        }
        let Ok(target) = compute::target(&host) else {
            continue;
        };
        if compute::stop_jobs(&target, session.id).await.is_ok() {
            let _ = db(store.clone(), move |store| {
                store.mark_compute_session_cleaned(session.id, now_ms())
            })
            .await;
        }
    }
    let mut ended = 0;
    for (session, _, reason) in due {
        if matches!(finish(store, session.id, reason).await, Ok(Some(_))) {
            ended += 1;
        }
    }
    ended
}
