//! Authenticated dispatch of the packaged workflow preview fixture.
use crate::identity::{self, Access};
use crate::mcp_preview;
use crate::{ApiResult, Store, db, now_ms};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use reddington::mcp_approval::{MAX_LIMIT, MAX_TEXT_CHARS, PROTOCOL, SCHEMA_SHA256, TOOL};
use reddington::model::{Error, Result};
use reddington::sqlite::SqliteStore;
use reddington::workflow_mcp::{ApprovalReceipt, Authority, McpFailure, McpLease, Proposal};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Semaphore;

pub(crate) const FIXTURE: &str = "350811c5637e3e11fe34efc431e75e77c53c7dbea47f0125ebea3c5934a00b2b";
const FILES: &[(&str, &[u8])] = &[
    (
        "integrations/__init__.py",
        include_bytes!("../integrations/__init__.py"),
    ),
    (
        "integrations/mcp.py",
        include_bytes!("../integrations/mcp.py"),
    ),
    (
        "integrations/mcp_pure.py",
        include_bytes!("../integrations/mcp_pure.py"),
    ),
    (
        "integrations/mcp_pure_contract.py",
        include_bytes!("../integrations/mcp_pure_contract.py"),
    ),
    (
        "integrations/mcp_pure_peer.py",
        include_bytes!("../integrations/mcp_pure_peer.py"),
    ),
    (
        "integrations/stdio.py",
        include_bytes!("../integrations/stdio.py"),
    ),
];
const PROBE_SANDBOX: &str = r#"
import pathlib, subprocess, sys, tempfile
sys.path.insert(0, sys.argv[1])
from integrations.stdio import sandbox_command
with tempfile.TemporaryDirectory(prefix="reddington-mcp-probe-") as home:
    command = sandbox_command(["/usr/bin/true"], pathlib.Path(home), [])
    sys.exit(subprocess.run(command, timeout=2).returncode)
"#;

pub type Config = Option<Arc<Supervisor>>;

struct Bundle(PathBuf);

impl Drop for Bundle {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn random_nonce() -> std::io::Result<[u8; 32]> {
    let mut nonce = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    Ok(nonce)
}

fn fixture_digest() -> String {
    let mut hash = Sha256::new();
    hash.update(b"reddington:mcp-fixture:v1\n");
    for (path, bytes) in FILES {
        hash.update(format!("{path}\t{:x}\n", Sha256::digest(bytes)));
    }
    format!("{:x}", hash.finalize())
}

impl Bundle {
    #[cfg(unix)]
    fn prepare() -> std::io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};

        let root = std::env::temp_dir().join(format!(
            "reddington-workflow-{:x}",
            Sha256::digest(random_nonce()?)
        ));
        fs::DirBuilder::new().mode(0o700).create(&root)?;
        let bundle = Self(root);
        fs::create_dir(bundle.0.join("integrations"))?;
        for (name, bytes) in FILES {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o400)
                .open(bundle.0.join(name))?
                .write_all(bytes)?;
        }
        Ok(bundle)
    }

    #[cfg(not(unix))]
    fn prepare() -> std::io::Result<Self> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "private MCP snapshot needs Unix",
        ))
    }
}

pub struct Supervisor {
    bundle: Bundle,
    issuer: [u8; 32],
    quota: Arc<Semaphore>,
}

impl Supervisor {
    pub async fn load(
        authenticated: bool,
    ) -> std::result::Result<Config, Box<dyn std::error::Error>> {
        match std::env::var("REDDINGTON_MCP_WORKFLOW").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("0") => return Ok(None),
            Ok("1") => {}
            _ => return Err("REDDINGTON_MCP_WORKFLOW must be 0 or 1".into()),
        }
        if !authenticated {
            return Err("MCP workflow dispatch requires operator authentication".into());
        }
        if !cfg!(target_os = "linux") {
            return Ok(None);
        }
        if fixture_digest() != FIXTURE {
            return Err("embedded MCP workflow fixture digest changed".into());
        }
        let bundle = Bundle::prepare()?;
        let mut probe = Command::new("/usr/bin/python3");
        probe
            .args(["-I", "-B", "-c", PROBE_SANDBOX])
            .arg(&bundle.0)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if !matches!(tokio::time::timeout(Duration::from_secs(3), probe.status()).await, Ok(Ok(status)) if status.success())
        {
            eprintln!("MCP workflow dispatch disabled: local sandbox unavailable");
            return Ok(None);
        }
        Ok(Some(Arc::new(Self {
            bundle,
            issuer: random_nonce()?,
            quota: Arc::new(Semaphore::new(1)),
        })))
    }

    /// Supervision switched on for a test, without the sandbox probe: what
    /// the routes see when `load` found a sandbox. It dispatches nothing.
    #[cfg(all(test, unix))]
    pub(crate) fn on_for_tests() -> Config {
        Some(Arc::new(Self {
            bundle: Bundle::prepare().unwrap(),
            issuer: [31; 32],
            quota: Arc::new(Semaphore::new(1)),
        }))
    }
}

pub(crate) async fn authorized<T: Send + 'static>(
    store: Store,
    config: Config,
    identity: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut SqliteStore, &Authority<'_>, &Access) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    let supervisor = config.ok_or(Error::Forbidden)?;
    let identity = identity.ok_or(Error::Forbidden)?;
    db(store, move |store| {
        identity.with_live_operator(&access, |scope| {
            operation(
                store,
                &Authority {
                    scope,
                    issuer: &supervisor.issuer,
                    fixture: FIXTURE,
                },
                &access,
            )
        })
    })
    .await
}

pub async fn capability(
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Option<Value>>> {
    if !access.authenticated_operator() {
        return Err(Error::Forbidden.into());
    }
    Ok(Json(config.map(|_| json!({
        "tool": TOOL, "protocol": PROTOCOL, "schema_sha256": SCHEMA_SHA256, "fixture_sha256": FIXTURE,
        "max_text_chars": MAX_TEXT_CHARS, "max_limit": MAX_LIMIT
    }))))
}

pub async fn proposal(
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Proposal>> {
    if !access.authenticated_operator() {
        return Err(Error::Forbidden.into());
    }
    Ok(Json(
        db(store, move |store| store.mcp_proposal(run, &node)).await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    proposal_sha256: String,
    expected_generation: i64,
}

pub async fn approve(
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    Extension(config): Extension<Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<Approve>,
) -> ApiResult<(StatusCode, Json<ApprovalReceipt>)> {
    let receipt = authorized(
        store,
        config,
        identity,
        access,
        move |store, authority, _| {
            let reviewed = store.mcp_proposal(run, &node)?;
            if reviewed.generation != request.expected_generation
                || reviewed.proposal_sha256 != request.proposal_sha256
            {
                return Err(Error::Conflict("MCP approval changed".into()));
            }
            store.approve_workflow_mcp(run, &node, &reviewed, authority, now_ms())
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(receipt)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dispatch {
    generation: i64,
}

async fn check(store: Store, lease: Arc<McpLease>) -> ApiResult<()> {
    db(store, move |s| s.check_workflow_mcp_lease(&lease, now_ms())).await
}

async fn wait_for_cancellation(store: &Store, lease: &Arc<McpLease>) -> ApiResult<()> {
    loop {
        tokio::time::sleep(Duration::from_millis(40)).await;
        check(store.clone(), lease.clone()).await?;
    }
}

async fn execute(
    store: Store,
    lease: &Arc<McpLease>,
    run_fixture: impl Future<Output = Option<mcp_preview::PreviewText>>,
) -> ApiResult<StatusCode> {
    check(store.clone(), lease.clone()).await?;
    let remaining = lease.deadline_ms().saturating_sub(now_ms());
    if remaining <= 0 {
        return Err(Error::StaleLease.into());
    }
    let timeout = mcp_preview::PREVIEW_DEADLINE.min(Duration::from_millis(remaining as u64));
    let outcome = tokio::time::timeout(timeout, async {
        tokio::select! {
            biased;
            cancelled = wait_for_cancellation(&store, lease) => cancelled.map(|()| None),
            output = run_fixture => Ok(output),
        }
    })
    .await;
    let outcome = match outcome {
        Ok(result) => Ok(result?),
        Err(elapsed) => Err(elapsed),
    };
    let lease = lease.clone();
    db(store, move |s| match outcome {
        Ok(Some(output)) => {
            s.finish_workflow_mcp(&lease, &output.preview, output.truncated, now_ms)?;
            Ok(StatusCode::OK)
        }
        Ok(None) => {
            s.fail_workflow_mcp(&lease, McpFailure::Failed, now_ms)?;
            Ok(StatusCode::BAD_GATEWAY)
        }
        Err(_) => {
            s.fail_workflow_mcp(&lease, McpFailure::Timeout, now_ms)?;
            Ok(StatusCode::GATEWAY_TIMEOUT)
        }
    })
    .await
}

pub async fn dispatch(
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    Extension(config): Extension<Config>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<Dispatch>,
) -> ApiResult<StatusCode> {
    if !access.authenticated_operator() {
        return Err(Error::Forbidden.into());
    }
    let supervisor = config.clone().ok_or(Error::Forbidden)?;
    let permit = supervisor
        .quota
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Capacity)?;
    // A disconnected HTTP request cannot abandon a committed reservation.
    tokio::spawn(async move {
        let _permit = permit;
        let lease = authorized(
            store.clone(),
            config,
            identity,
            access,
            move |s, authority, access| {
                let worker = format!("mcp-{}", std::process::id());
                s.reserve_workflow_mcp(run, &node, request.generation, authority, &worker, || {
                    access
                        .authenticated_operator()
                        .then(now_ms)
                        .ok_or(Error::Forbidden)
                })
            },
        )
        .await?;
        let lease = Arc::new(lease);
        execute(
            store,
            &lease,
            mcp_preview::run(&supervisor.bundle.0, lease.arguments()),
        )
        .await
    })
    .await
    .map_err(|_| Error::Storage("MCP dispatch task unavailable".into()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use reddington::mcp_approval::Scope;
    use reddington::model::{Publication, StartRun};
    use reddington::ports::{ExecutionEvents, ExecutionQueue};
    use reddington::worker::{PureExecutor, tick};
    use std::sync::Mutex;
    use tokio::sync::oneshot;

    #[test]
    fn build_embeds_the_reviewed_fixture_bytes() {
        assert_eq!(fixture_digest(), FIXTURE);
    }

    #[cfg(unix)]
    #[test]
    fn fixture_snapshot_is_private_and_contains_the_embedded_bytes() {
        use std::os::unix::fs::PermissionsExt;

        let bundle = Bundle::prepare().unwrap();
        assert_eq!(
            fs::metadata(&bundle.0).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for (name, bytes) in FILES {
            let file = bundle.0.join(name);
            assert_eq!(
                fs::metadata(&file).unwrap().permissions().mode() & 0o777,
                0o400
            );
            assert_eq!(fs::read(file).unwrap(), *bytes);
        }
    }

    #[tokio::test]
    async fn cancellation_drops_an_in_progress_fixture_and_keeps_the_receipt_used() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let workflow =
            serde_json::from_str(include_str!("../tests/fixtures/workflow-mcp-v2.json")).unwrap();
        store
            .publish_mcp(
                Publication {
                    workflow,
                    expected_revision: None,
                    version_note: None,
                },
                FIXTURE,
            )
            .unwrap();
        let run = store
            .submit_mcp(
                StartRun {
                    stop_after: None,
                    workflow_id: "approved_preview".into(),
                    input: Default::default(),
                    idempotency_key: None,
                    revision: None,
                },
                FIXTURE,
                now_ms(),
            )
            .unwrap()
            .run_id;
        assert!(tick(&mut store, &PureExecutor, "ordinary", now_ms).unwrap());
        let scope = Scope {
            operator: "owner".into(),
            login_scope: [13; 32],
        };
        let authority = Authority {
            scope: &scope,
            issuer: &[31; 32],
            fixture: FIXTURE,
        };
        let proposal = store.mcp_proposal(run, "preview").unwrap();
        store
            .approve_workflow_mcp(run, "preview", &proposal, &authority, now_ms())
            .unwrap();
        let lease = Arc::new(
            store
                .reserve_workflow_mcp(run, "preview", 1, &authority, "supervisor", || Ok(now_ms()))
                .unwrap(),
        );
        let store = Arc::new(Mutex::new(store));
        let quota = Arc::new(Semaphore::new(1));
        let permit = quota.clone().try_acquire_owned().unwrap();
        let (started, running) = oneshot::channel();
        let (released, stopped) = oneshot::channel::<()>();
        let dispatch_store = store.clone();
        let dispatch = tokio::spawn(async move {
            let _permit = permit;
            execute(dispatch_store, &lease, async {
                let _released_on_drop = released;
                started.send(()).unwrap();
                std::future::pending().await
            })
            .await
        });
        running.await.unwrap();
        assert!(quota.try_acquire().is_err());
        db(store.clone(), move |s| s.cancel(run, now_ms()))
            .await
            .ok()
            .unwrap();
        assert!(matches!(
            dispatch.await.unwrap(),
            Err(crate::ApiError(Error::StaleLease))
        ));
        assert!(stopped.await.is_err());
        assert!(quota.try_acquire().is_ok());
        let store = store.lock().unwrap();
        assert!(!store.run(run).unwrap().output.contains_key("preview"));
        let events = store.events(run, 0, 100).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.kind == "step.mcp_reserved")
                .count(),
            1
        );
    }
}
