//! Authenticated, bounded dispatch of the bundled pure MCP preview.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use reddington::mcp_approval::{
    Approval, Arguments, MAX_LIMIT, MAX_TEXT_CHARS, PROTOCOL, Receipt, SCHEMA_SHA256, TOOL,
};
use reddington::model::Error;
use serde::{Deserialize, Serialize};
use std::path::{Path as FilePath, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::Semaphore;

const MAX_OUTPUT: u64 = 8_192;
pub(crate) const PREVIEW_DEADLINE: Duration = Duration::from_secs(7);
const RUN_PREVIEW: &str = "import runpy, sys; sys.path.insert(0, sys.argv.pop(1)); runpy.run_module('integrations.mcp_pure', run_name='__main__')";

pub type Config = Option<Arc<Preview>>;

pub struct Preview {
    root: PathBuf,
    quota: Arc<Semaphore>,
}

impl Preview {
    pub fn load(authenticated: bool) -> Result<Config, Box<dyn std::error::Error>> {
        let Some(root) = std::env::var_os("REDDINGTON_MCP_PREVIEW_ROOT") else {
            return Ok(None);
        };
        if !authenticated {
            return Err("MCP preview approval requires operator authentication".into());
        }
        let root = PathBuf::from(root);
        if !root.is_absolute() || !root.join("integrations/mcp_pure.py").is_file() {
            return Err("configure an absolute root with the bundled MCP preview".into());
        }
        Ok(Some(Arc::new(Self {
            root: root.canonicalize()?,
            quota: Arc::new(Semaphore::new(1)),
        })))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Output {
    protocol: String,
    tool: String,
    schema_sha256: String,
    result: PreviewText,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreviewText {
    pub preview: String,
    pub truncated: bool,
}

pub(crate) async fn run(root: &FilePath, arguments: &Arguments) -> Option<PreviewText> {
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-B", "-c", RUN_PREVIEW])
        .arg(root)
        .args(["--tool", TOOL, "--arguments", "-"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let encoded = serde_json::to_vec(arguments).ok()?;
    stdin.write_all(&encoded).await.ok()?;
    drop(stdin);
    let mut data = Vec::new();
    child
        .stdout
        .take()?
        .take(MAX_OUTPUT + 1)
        .read_to_end(&mut data)
        .await
        .ok()?;
    if data.len() as u64 > MAX_OUTPUT || !child.wait().await.ok()?.success() {
        return None;
    }
    let output: Output = serde_json::from_slice(&data).ok()?;
    if output.tool != TOOL
        || output.protocol != PROTOCOL
        || output.schema_sha256 != SCHEMA_SHA256
        || !arguments.matches(&output.result.preview, output.result.truncated)
    {
        return None;
    }
    Some(output.result)
}

pub async fn approve(
    State(store): State<Store>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<Approval>,
) -> ApiResult<(StatusCode, Json<Receipt>)> {
    if config.is_none() {
        return Err(Error::Forbidden.into());
    }
    let receipt = db(store, move |store| {
        let scope = access.approval_scope().ok_or(Error::Forbidden)?;
        store.approve_preview(&scope, request, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(receipt)))
}

pub async fn describe(
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
) -> Response {
    if !access.authenticated_operator() {
        return identity::failure(
            StatusCode::UNAUTHORIZED,
            "Sign in as an operator to inspect the MCP fixture",
        );
    }
    Json(config.map(|_| {
        serde_json::json!({
            "tool": TOOL,
            "protocol": PROTOCOL,
            "schema_sha256": SCHEMA_SHA256,
            "max_text_chars": MAX_TEXT_CHARS,
            "max_limit": MAX_LIMIT
        })
    }))
    .into_response()
}

pub async fn read_receipt(
    State(store): State<Store>,
    Path(id): Path<String>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Receipt>> {
    Ok(Json(
        db(store, move |store| {
            let scope = access.approval_scope().ok_or(Error::Forbidden)?;
            store.preview_receipt(&scope, &id)
        })
        .await?,
    ))
}

pub async fn invoke(
    State(store): State<Store>,
    Path(id): Path<String>,
    Extension(config): Extension<Config>,
    Extension(access): Extension<Access>,
    Json(arguments): Json<Arguments>,
) -> ApiResult<Response> {
    let preview = config.ok_or(Error::Forbidden)?;
    if !access.authenticated_operator() {
        return Err(Error::Forbidden.into());
    }
    let permit = preview
        .quota
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Capacity)?;

    // The admitted request finishes or fails on its own after consumption, including on disconnect.
    tokio::spawn(async move {
        let _permit = permit;
        let (scope, id, arguments) = db(store.clone(), move |store| {
            let scope = access.approval_scope().ok_or(Error::Forbidden)?;
            store.consume_preview(&scope, &id, &arguments, now_ms())?;
            Ok((scope, id, arguments))
        })
        .await?;
        let outcome = tokio::time::timeout(PREVIEW_DEADLINE, run(&preview.root, &arguments)).await;
        let success = matches!(outcome, Ok(Some(_)));
        let receipt = db(store, move |store| {
            store.finish_preview(&scope, &id, success)
        })
        .await?;
        let (status, body) = match outcome {
            Ok(Some(output)) => (
                StatusCode::OK,
                serde_json::json!({"receipt":receipt,"result":output}),
            ),
            Ok(None) => (
                StatusCode::BAD_GATEWAY,
                serde_json::json!({"receipt":receipt,"message":"Preview failed"}),
            ),
            Err(_) => (
                StatusCode::GATEWAY_TIMEOUT,
                serde_json::json!({"receipt":receipt,"message":"Preview timed out"}),
            ),
        };
        Ok((status, Json(body)).into_response())
    })
    .await
    .map_err(|_| Error::Storage("preview task unavailable".into()))?
}
