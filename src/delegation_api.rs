//! Profile-scoped approvals and dispatch for the fixed, local pure tool catalog.
use crate::identity::{self, Access, Identity};
use crate::{ApiError, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::agent::{ToolCall, ToolDescriptor, ToolRegistry};
use reddington::delegation::{
    DelegationAuthority, DelegationClaim, DelegationEvent, DelegationOutcome, DelegationParent,
    DelegationReceipt, DelegationRequest, DelegationScope, DelegationTool,
};
use reddington::model::{Error, Result as StoreResult};
use reddington::sqlite::SqliteStore;
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::sync::Arc;
use std::time::Duration;

pub type Config = Option<Arc<BTreeSet<String>>>;
type HttpResult<T> = Result<T, Response>;
const OPT_IN: &str = "REDDINGTON_DELEGATION_PROFILES";
const POLL: Duration = Duration::from_millis(150);

pub fn load(identity: Option<&Identity>) -> Result<Config, Box<dyn std::error::Error>> {
    let Some(raw) = std::env::var_os(OPT_IN) else {
        return Ok(None);
    };
    let raw = raw
        .to_str()
        .ok_or("invalid delegation profile configuration")?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let configured = identity
        .ok_or("delegation requires authenticated profiles")?
        .configured_profiles();
    let mut selected = BTreeSet::new();
    for profile in raw.split(',').map(str::trim) {
        if !configured.contains(&profile) || !selected.insert(profile.to_owned()) {
            return Err("delegation profiles must name distinct authenticated profiles".into());
        }
    }
    Ok(Some(Arc::new(selected)))
}

/// Only the HTTP instance that owns delegation sessions can reconcile or dispatch this queue.
pub fn activate(
    store: &mut SqliteStore,
    enabled: bool,
) -> Result<Option<Arc<File>>, Box<dyn std::error::Error>> {
    if !enabled && !store.delegation_recovery_needed()? {
        return Ok(None);
    }
    let Some(path) = store.delegation_database_file()? else {
        store.interrupt_delegations(now_ms())?;
        return Ok(None);
    };
    let mut lock_path = path.canonicalize()?.into_os_string();
    lock_path.push(".delegation.lock");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let owner = options.open(lock_path)?;
    match owner.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) if !enabled => return Ok(None),
        Err(TryLockError::WouldBlock) => {
            return Err("local delegation already has an HTTP session owner".into());
        }
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }
    store.interrupt_delegations(now_ms())?;
    Ok(enabled.then(|| Arc::new(owner)))
}

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/agents/{profile}/delegation-tools", get(tools))
        .route(
            "/api/agents/{profile}/{session}/model-turns/{parent}/delegations",
            get(turn_tools)
                .post(approve)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}",
            get(read),
        )
        .route(
            "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}/cancel",
            post(cancel),
        )
        .route(
            "/api/agents/{profile}/{session}/model-turns/{parent}/delegations/{id}/events",
            get(events),
        )
}

fn response_error(access: &Access, error: ApiError) -> Response {
    if !access.active() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error":"unauthenticated", "message":"Sign in to the local workspace",
            })),
        )
            .into_response();
    }
    error.into_response()
}

struct Caller {
    identity: Arc<Identity>,
    profiles: Arc<BTreeSet<String>>,
    access: Access,
    profile: String,
}

impl Caller {
    fn new(
        identity: identity::Config,
        config: Config,
        access: Access,
        profile: String,
    ) -> HttpResult<Self> {
        let forbidden = || ApiError(Error::Forbidden).into_response();
        let caller = Self {
            identity: identity.ok_or_else(forbidden)?,
            profiles: config.ok_or_else(forbidden)?,
            access,
            profile,
        };
        caller
            .authorized(|_, _| Ok(()))
            .map_err(|error| response_error(&caller.access, ApiError(error)))?;
        Ok(caller)
    }

    fn authorized<T>(
        &self,
        operation: impl FnOnce(&DelegationScope, &DelegationAuthority<'_>) -> StoreResult<T>,
    ) -> StoreResult<T> {
        self.identity.with_delegation_authority(
            &self.profiles,
            Some((&self.access, &self.profile)),
            |requested, authority| operation(requested.ok_or(Error::Forbidden)?, authority),
        )
    }

    async fn in_store<T: Send + 'static>(
        self,
        store: Store,
        operation: impl FnOnce(
            &mut SqliteStore,
            &DelegationScope,
            &DelegationAuthority<'_>,
        ) -> StoreResult<T>
        + Send
        + 'static,
    ) -> HttpResult<T> {
        let access = self.access.clone();
        let value = db(store, move |s| {
            self.authorized(|scope, authority| operation(s, scope, authority))
        })
        .await
        .map_err(|error| response_error(&access, error))?;
        if !access.active() {
            return Err(response_error(&access, ApiError(Error::Forbidden)));
        }
        Ok(value)
    }
}

#[derive(Serialize)]
struct CatalogEntry {
    tool: DelegationTool,
    manifest_sha256: String,
    descriptor: ToolDescriptor,
}

fn catalog() -> StoreResult<Vec<CatalogEntry>> {
    DelegationTool::ALL
        .into_iter()
        .map(|tool| {
            Ok(CatalogEntry {
                tool,
                manifest_sha256: tool.manifest()?,
                descriptor: tool.descriptor()?,
            })
        })
        .collect()
}

async fn tools(
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
) -> HttpResult<Json<Vec<CatalogEntry>>> {
    let caller = Caller::new(identity, config, access, profile)?;
    catalog()
        .map(Json)
        .map_err(|error| response_error(&caller.access, ApiError(error)))
}

async fn turn_tools(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, parent)): Path<(String, String, String)>,
) -> HttpResult<Json<Vec<CatalogEntry>>> {
    Caller::new(identity, config, access, profile)?
        .in_store(store, move |s, scope, authority| {
            s.verify_delegation_parent(
                DelegationParent {
                    scope,
                    session: &session,
                    request_key: &parent,
                },
                authority,
            )?;
            catalog()
        })
        .await
        .map(Json)
}

async fn approve(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, parent)): Path<(String, String, String)>,
    request: Request,
) -> HttpResult<(StatusCode, Json<DelegationReceipt>)> {
    let caller = Caller::new(identity, config, access, profile)?;
    let Json(request) = Json::<DelegationRequest>::from_request(request, &())
        .await
        .map_err(|rejection| {
            (rejection.status(), Json(json!({
            "error":"invalid_delegation_request", "message":"Invalid delegation approval request",
        }))).into_response()
        })?;
    let admission = caller
        .in_store(store, move |s, scope, authority| {
            s.admit_delegation(
                DelegationParent {
                    scope,
                    session: &session,
                    request_key: &parent,
                },
                request,
                authority,
                || Ok(now_ms()),
            )
        })
        .await?;
    Ok((
        if admission.reused {
            StatusCode::OK
        } else {
            StatusCode::ACCEPTED
        },
        Json(admission.receipt),
    ))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, parent, id)): Path<(String, String, String, i64)>,
) -> HttpResult<Json<DelegationReceipt>> {
    Caller::new(identity, config, access, profile)?
        .in_store(store, move |s, scope, authority| {
            s.delegation(
                DelegationParent {
                    scope,
                    session: &session,
                    request_key: &parent,
                },
                authority,
                id,
                now_ms(),
            )
        })
        .await
        .map(Json)
}

async fn cancel(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, parent, id)): Path<(String, String, String, i64)>,
) -> HttpResult<Json<DelegationReceipt>> {
    Caller::new(identity, config, access, profile)?
        .in_store(store, move |s, scope, authority| {
            s.cancel_delegation(
                DelegationParent {
                    scope,
                    session: &session,
                    request_key: &parent,
                },
                authority,
                id,
                || Ok(now_ms()),
            )
        })
        .await
        .map(Json)
}

async fn events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, parent, id)): Path<(String, String, String, i64)>,
) -> HttpResult<Json<Vec<DelegationEvent>>> {
    Caller::new(identity, config, access, profile)?
        .in_store(store, move |s, scope, authority| {
            s.delegation_events(
                DelegationParent {
                    scope,
                    session: &session,
                    request_key: &parent,
                },
                authority,
                id,
            )
        })
        .await
        .map(Json)
}

fn execute_pure(claim: &DelegationClaim) -> DelegationOutcome {
    let tool = claim.tool();
    if tool.manifest().ok().as_deref() != Some(claim.manifest_sha256()) {
        return DelegationOutcome::InvalidOutput;
    }
    match ToolRegistry::local().execute(&ToolCall {
        id: tool.id().into(),
        argument: claim.argument().clone(),
    }) {
        Ok(result) => DelegationOutcome::Succeeded(result),
        Err(_) => DelegationOutcome::InvalidOutput,
    }
}

pub(crate) fn dispatch_one(
    store: &Store,
    identity: &Identity,
    profiles: &BTreeSet<String>,
    execute: impl FnOnce(&DelegationClaim) -> DelegationOutcome,
) -> StoreResult<()> {
    let claim = {
        let mut database = store
            .lock()
            .map_err(|_| Error::Storage("store lock unavailable".into()))?;
        identity.with_delegation_authority(profiles, None, |_, live| {
            database.claim_delegation(live, || Ok(now_ms()))
        })?
    };
    let Some(claim) = claim else {
        return Ok(());
    };
    let current = {
        let database = store
            .lock()
            .map_err(|_| Error::Storage("store lock unavailable".into()))?;
        identity.with_delegation_authority(profiles, None, |_, live| {
            database.delegation_claim_is_current(live, &claim, now_ms())
        })?
    };
    if !current {
        return Ok(());
    }
    // The fixed tools are bounded CPU-only operations. No store or session lock is held here.
    let outcome = execute(&claim);
    let mut database = store
        .lock()
        .map_err(|_| Error::Storage("store lock unavailable".into()))?;
    match identity.with_delegation_authority(profiles, None, |_, live| {
        database.settle_delegation(live, &claim, outcome, || Ok(now_ms()))
    }) {
        Ok(()) | Err(Error::StaleLease) => Ok(()),
        Err(error) => Err(error),
    }
}

pub async fn work(
    store: Store,
    identity: Arc<Identity>,
    profiles: Arc<BTreeSet<String>>,
    owner: Option<Arc<File>>,
) {
    loop {
        let (store, identity, profiles) = (store.clone(), identity.clone(), profiles.clone());
        let owner = owner.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            let _owner = owner;
            dispatch_one(&store, &identity, &profiles, execute_pure)
        })
        .await;
        if !matches!(outcome, Ok(Ok(()))) {
            eprintln!("local delegation worker could not advance the queue");
        }
        tokio::time::sleep(POLL).await;
    }
}
