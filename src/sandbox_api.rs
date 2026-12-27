//! HTTP surface for agent sandboxes: what the instance offers, which sessions
//! exist, what a session's folder holds, and removing one.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::agent_tools;
use reddington::model::Error;
use reddington::sandbox::{self, SandboxRow};
use serde_json::{Map, Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/sandboxes", get(list))
        .route("/api/sandboxes/{key}", get(files).delete(remove))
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

fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    raw?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name && !value.is_empty()).then(|| value.replace("%2F", "/").replace('+', " "))
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_value(query.as_deref(), "workspace_id");
    let sandboxes = db(store, move |store| store.sandboxes(workspace.as_deref())).await?;
    Ok(Json(json!({
        "isolation": sandbox::snapshot(),
        "workspace_configured": agent_tools::workspace_root().is_ok(),
        "sandboxes": sandboxes,
    })))
}

/// A harness turn holds its sandbox for minutes: say so instead of waiting
/// for its lock, and never stop what it runs.
fn busy(key: &str) -> Result<(), Error> {
    if crate::harness_api::running(key) {
        return Err(Error::Conflict(
            "a harness turn is running in this sandbox; stop the turn first".into(),
        ));
    }
    Ok(())
}

/// Lists a folder of the session, as the agent's own `fs_list` would.
async fn files(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(key): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    busy(&key)?;
    let lookup = key.clone();
    let (row, _maintenance) = db(store, move |store| {
        let maintenance = crate::harness_api::maintenance(&lookup)?;
        Ok((store.sandbox(&lookup)?, maintenance))
    })
    .await?;
    let path = query_value(query.as_deref(), "path").unwrap_or_else(|| ".".into());
    let listing = tokio::task::spawn_blocking(move || {
        let workspace = agent_tools::workspace_root()?;
        let session = sandbox::session_of(&workspace, &row);
        let _guard = sandbox::lock(&workspace, &session.key)?;
        if !sandbox::stop_processes(&session) {
            return Err(Error::Conflict(
                "the sandbox is still running a command".into(),
            ));
        }
        sandbox::owned(&session, &agent_tools::resolve_path(&session.dir, &path)?)?;
        let mut arguments = Map::new();
        arguments.insert("path".into(), Value::String(path));
        let entries = agent_tools::fs_list(&session.dir, &arguments)?;
        Ok(json!({ "sandbox": row, "listing": entries }))
    })
    .await
    .map_err(|_| Error::Invalid("sandbox task failed".into()))??;
    Ok(Json(listing))
}

/// Stops whatever the session still runs, deletes its folder and frees its
/// user id. Used by the Studio and by the janitor for idle sessions.
pub(crate) async fn discard(store: &Store, row: SandboxRow) -> Result<(), Error> {
    let key = row.session_key.clone();
    // Chat maintenance and admission take the same reservation while under
    // the store lock. A stale janitor observation must not delete a sandbox
    // a subsequent turn has reopened or used.
    let _maintenance = if key.starts_with(reddington::harness::CHAT_PREFIX) {
        let expected = row.clone();
        db(store.clone(), move |store| {
            let maintenance = crate::harness_api::maintenance(&expected.session_key)?;
            let current = store.sandbox(&expected.session_key)?;
            if current != expected {
                return Err(Error::Conflict(
                    "the chat sandbox changed before removal; retry if it is still idle".into(),
                ));
            }
            Ok(maintenance)
        })
        .await
        .map_err(|error| error.0)?
    } else {
        None
    };
    // The lock is held until the row is gone: a tool call that starts meanwhile
    // waits, then finds no row and opens a fresh session.
    let guard = tokio::task::spawn_blocking(move || {
        // Without a workspace there is no folder to remove; the row still goes.
        let Ok(workspace) = agent_tools::workspace_root() else {
            return Ok(None);
        };
        let guard = sandbox::lock(&workspace, &row.session_key)?;
        sandbox::remove(&workspace, &row.session_key, row.uid)?;
        Ok::<_, Error>(Some(guard))
    })
    .await
    .map_err(|_| Error::Invalid("sandbox task failed".into()))??;
    let forgotten = db(store.clone(), move |store| store.forget_sandbox(&key)).await;
    drop(guard);
    forgotten.map_err(|error| error.0)?;
    Ok(())
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(key): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    busy(&key)?;
    let lookup = key.clone();
    let row = db(store.clone(), move |store| store.sandbox(&lookup)).await?;
    let (workspace_id, bytes) = (row.workspace_id.clone(), row.bytes);
    discard(&store, row).await?;
    let audited = key.clone();
    let _ = db(store, move |store| {
        // The audit table knows no sandbox entity: it is recorded on its workspace.
        store.record_audit(
            reddington::studio_audit::AuditDraft {
                workspace_id: &workspace_id,
                entity_type: "workspace",
                entity_id: &audited,
                entity_name: "Agent sandbox",
                action: "delete",
                summary: "Agent sandbox removed",
                metadata: json!({ "bytes": bytes }),
            },
            now_ms(),
        )
    })
    .await;
    Ok(Json(json!({ "removed": key })))
}

/// One janitor pass: removes sessions nobody used for the idle time.
pub(crate) async fn sweep_idle(store: &Store) -> usize {
    let before = now_ms() - sandbox::settings().idle_ms;
    let idle = db(store.clone(), move |store| store.idle_sandboxes(before, 25))
        .await
        .unwrap_or_default();
    let mut removed = 0;
    for row in idle {
        if discard(store, row).await.is_ok() {
            removed += 1;
        }
    }
    // With most slots taken, what ended runs left goes before its idle time,
    // so that the next run still gets a sandbox.
    let crowded = db(store.clone(), |store| store.crowded_sandboxes(25))
        .await
        .unwrap_or_default();
    for row in crowded {
        if discard(store, row).await.is_ok() {
            removed += 1;
        }
    }
    removed
}
