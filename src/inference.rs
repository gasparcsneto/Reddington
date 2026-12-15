use axum::Json;
use axum::body::Body;
use axum::extract::Extension;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{Semaphore, mpsc};

const MAX_PROMPT: usize = 4_096;
const MAX_FRAME: usize = 16_384;

pub type ModelConfig = Option<Arc<LocalModel>>;

pub struct LocalModel {
    port: u16,
    bridge: PathBuf,
    quota: Arc<Semaphore>,
}

impl LocalModel {
    pub fn load() -> Result<ModelConfig, Box<dyn std::error::Error>> {
        let Some(port) = std::env::var_os("REDDINGTON_LLAMA_PORT") else {
            return Ok(None);
        };
        let port: u16 = port.to_str().ok_or("invalid model port")?.parse()?;
        let bridge = PathBuf::from(
            std::env::var_os("REDDINGTON_MODEL_BRIDGE").ok_or("model bridge path is required")?,
        );
        if port == 0 || !bridge.is_absolute() || !bridge.is_file() {
            return Err("provide a nonzero model port and an absolute bridge path".into());
        }
        Ok(Some(Arc::new(Self {
            port,
            bridge,
            quota: Arc::new(Semaphore::new(1)),
        })))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    prompt: String,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Text {
        text: String,
    },
    Finished {
        reason: String,
        usage: Option<Counters>,
    },
    Error {
        message: String,
    },
}

#[derive(Deserialize, Serialize)]
struct Counters {
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

async fn generate(model: Arc<LocalModel>, prompt: String, tx: &mpsc::Sender<Event>) -> Option<()> {
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-u"])
        .arg(&model.bridge)
        .arg(model.port.to_string())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    stdin.write_all(prompt.as_bytes()).await.ok()?;
    drop(stdin);
    let mut reader = BufReader::new(child.stdout.take()?);
    for _ in 0..128 {
        let mut line = Vec::new();
        (&mut reader)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut line)
            .await
            .ok()?;
        if line.len() > MAX_FRAME || line.last() != Some(&b'\n') {
            return None;
        }
        let event: Event = serde_json::from_slice(&line).ok()?;
        match &event {
            Event::Finished { reason, .. } if matches!(reason.as_str(), "stop" | "length") => {
                if child.wait().await.ok()?.success() {
                    tx.send(event).await.ok()?;
                    return Some(());
                }
                return None;
            }
            Event::Text { .. } => tx.send(event).await.ok()?,
            _ => return None,
        }
    }
    None
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({"message": message}))).into_response()
}

pub async fn start(
    Extension(model): Extension<ModelConfig>,
    Json(request): Json<Prompt>,
) -> Response {
    let Some(model) = model else {
        return failure(StatusCode::FORBIDDEN, "Local inference is disabled");
    };
    if request.prompt.trim().is_empty() || request.prompt.len() > MAX_PROMPT {
        return failure(StatusCode::BAD_REQUEST, "Enter 1 to 4096 UTF-8 bytes");
    }
    let Ok(permit) = model.quota.clone().try_acquire_owned() else {
        return failure(StatusCode::TOO_MANY_REQUESTS, "Local inference is busy");
    };
    let (tx, rx) = mpsc::channel(4);
    tokio::spawn(async move {
        let _permit = permit;
        let result = tokio::select! {
            _ = tx.closed() => return,
            res = tokio::time::timeout(Duration::from_secs(45), generate(model, request.prompt, &tx)) => res,
        };
        if !matches!(result, Ok(Some(()))) {
            let message = if result.is_err() {
                "Local inference timed out"
            } else {
                "Local inference did not complete"
            };
            let _ = tx
                .send(Event::Error {
                    message: message.into(),
                })
                .await;
        }
    });
    let body = Body::from_stream(stream::unfold(rx, |mut rx| async {
        let event = rx.recv().await?;
        let line = serde_json::to_string(&event).expect("serializable model event") + "\n";
        Some((Ok::<_, Infallible>(line), rx))
    }));
    (
        [(header::CONTENT_TYPE, "application/x-ndjson; charset=utf-8")],
        body,
    )
        .into_response()
}
