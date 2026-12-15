use crate::identity::{Access, Identity};
use axum::Json;
use axum::body::Body;
use axum::extract::Extension;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::stream;
use reddington::model::valid_id;
use reddington::model_turns::{
    MAX_MODEL_INPUT_BYTES, MAX_MODEL_OUTPUT_BYTES, MODEL_TURN_WINDOW_MS, ModelFinish, ModelOutput,
    ModelTurnStop, ModelUsage, PROVIDER,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{Instant, sleep, sleep_until, timeout};

const MAX_FRAME: usize = 16_384;
pub(crate) const WINDOW: Duration = Duration::from_millis(MODEL_TURN_WINDOW_MS as u64);
pub(crate) const BUFFERED_FRAMES: usize = 4;

pub type ModelConfig = Option<Arc<LocalModel>>;

pub struct LocalModel {
    port: u16,
    bridge: PathBuf,
    quota: Arc<Semaphore>,
    profiles: BTreeSet<String>,
    pub(crate) config_id: String,
}

impl LocalModel {
    pub fn load(identity: Option<&Identity>) -> Result<ModelConfig, Box<dyn std::error::Error>> {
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
        let configured = identity
            .map(Identity::configured_profiles)
            .unwrap_or_default();
        let profiles = match std::env::var("REDDINGTON_MODEL_PROFILES") {
            Ok(value) if !value.trim().is_empty() => {
                let mut profiles = BTreeSet::new();
                for profile in value.split(',').map(str::trim) {
                    if !configured.contains(&profile) || !profiles.insert(profile.into()) {
                        return Err("model profiles must name distinct configured profiles".into());
                    }
                }
                profiles
            }
            Ok(_) | Err(std::env::VarError::NotPresent) => BTreeSet::new(),
            Err(error) => return Err(error.into()),
        };
        let config_id = match std::env::var("REDDINGTON_MODEL_CONFIG_ID") {
            Ok(value) if valid_id(&value) => value,
            Err(std::env::VarError::NotPresent) => PROVIDER.into(),
            _ => return Err("invalid model configuration ID".into()),
        };
        Ok(Some(Arc::new(Self {
            port,
            bridge,
            quota: Arc::new(Semaphore::new(1)),
            profiles,
            config_id,
        })))
    }

    pub(crate) fn allows_profile(&self, profile: &str) -> bool {
        self.profiles.contains(profile)
    }

    pub(crate) fn reserve(&self) -> Option<OwnedSemaphorePermit> {
        self.quota.clone().try_acquire_owned().ok()
    }

    fn spawn(&self) -> std::io::Result<Child> {
        Command::new("/usr/bin/python3")
            .args(["-I", "-u"])
            .arg(&self.bridge)
            .arg(self.port.to_string())
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    prompt: String,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Event {
    Started {
        turn_id: i64,
    },
    Text {
        text: String,
    },
    Finished {
        reason: ModelFinish,
        usage: Option<ModelUsage>,
    },
    Error {
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
    },
}

impl Event {
    pub(crate) fn finished(output: &ModelOutput) -> Self {
        Self::Finished {
            reason: output.finish,
            usage: output.usage,
        }
    }
}

async fn read_bridge(
    child: &mut Child,
    prompt: &str,
    tx: &mpsc::Sender<Event>,
) -> Result<ModelOutput, ModelTurnStop> {
    let mut stdin = child.stdin.take().ok_or(ModelTurnStop::ProviderFailed)?;
    stdin
        .write_all(prompt.as_bytes())
        .await
        .map_err(|_| ModelTurnStop::ProviderFailed)?;
    drop(stdin);
    let mut reader = BufReader::new(child.stdout.take().ok_or(ModelTurnStop::ProviderFailed)?);
    let mut text = String::new();
    for _ in 0..128 {
        let mut line = Vec::new();
        (&mut reader)
            .take((MAX_FRAME + 1) as u64)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| ModelTurnStop::ProviderFailed)?;
        if line.is_empty() {
            return Err(ModelTurnStop::ProviderFailed);
        }
        if line.len() > MAX_FRAME || line.last() != Some(&b'\n') {
            return Err(ModelTurnStop::InvalidOutput);
        }
        let event: Event =
            serde_json::from_slice(&line).map_err(|_| ModelTurnStop::InvalidOutput)?;
        match event {
            Event::Finished { reason, usage } => {
                if !reader
                    .fill_buf()
                    .await
                    .map_err(|_| ModelTurnStop::ProviderFailed)?
                    .is_empty()
                {
                    return Err(ModelTurnStop::InvalidOutput);
                }
                if !child.wait().await.is_ok_and(|status| status.success()) {
                    return Err(ModelTurnStop::ProviderFailed);
                }
                return Ok(ModelOutput {
                    text,
                    finish: reason,
                    usage,
                });
            }
            Event::Text { text: chunk } => {
                if text.len() + chunk.len() > MAX_MODEL_OUTPUT_BYTES {
                    return Err(ModelTurnStop::InvalidOutput);
                }
                text.push_str(&chunk);
                tx.send(Event::Text { text: chunk })
                    .await
                    .map_err(|_| ModelTurnStop::Disconnected)?;
            }
            _ => return Err(ModelTurnStop::InvalidOutput),
        }
    }
    Err(ModelTurnStop::InvalidOutput)
}

async fn revoked(access: Option<&Access>) {
    if let Some(access) = access {
        while access.active() {
            sleep(Duration::from_millis(25)).await;
        }
    } else {
        std::future::pending().await
    }
}

pub(crate) async fn generate(
    model: &LocalModel,
    prompt: &str,
    tx: &mpsc::Sender<Event>,
    access: Option<&Access>,
    deadline: Instant,
) -> Result<ModelOutput, ModelTurnStop> {
    if access.is_some_and(|access| !access.active()) {
        return Err(ModelTurnStop::SessionEnded);
    }
    if tx.is_closed() {
        return Err(ModelTurnStop::Disconnected);
    }
    if Instant::now() >= deadline {
        return Err(ModelTurnStop::Timeout);
    }
    let mut child = model.spawn().map_err(|_| ModelTurnStop::ProviderFailed)?;
    let result = tokio::select! {
        biased;
        _ = tx.closed() => Err(ModelTurnStop::Disconnected),
        _ = revoked(access) => Err(ModelTurnStop::SessionEnded),
        _ = sleep_until(deadline) => Err(ModelTurnStop::Timeout),
        result = read_bridge(&mut child, prompt, tx) => result,
    };
    if result.is_err() {
        // Keep the shared slot until this child has exited and been reaped.
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
    result
}

pub(crate) async fn notify(tx: &mpsc::Sender<Event>, event: Event) {
    let _ = timeout(Duration::from_secs(1), tx.send(event)).await;
}

pub(crate) fn stream_response(
    status: StatusCode,
    rx: mpsc::Receiver<Event>,
    access: Option<Access>,
) -> Response {
    let body = Body::from_stream(stream::unfold((rx, access), |(mut rx, access)| async {
        if access.as_ref().is_some_and(|access| !access.active()) {
            return None;
        }
        let event = rx.recv().await?;
        if access.as_ref().is_some_and(|access| !access.active()) {
            return None;
        }
        let line = serde_json::to_string(&event).expect("serializable model event") + "\n";
        Some((Ok::<_, Infallible>(line), (rx, access)))
    }));
    (
        status,
        [(header::CONTENT_TYPE, "application/x-ndjson; charset=utf-8")],
        body,
    )
        .into_response()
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
    if request.prompt.trim().is_empty() || request.prompt.len() > MAX_MODEL_INPUT_BYTES {
        return failure(StatusCode::BAD_REQUEST, "Enter 1 to 4096 UTF-8 bytes");
    }
    let Some(permit) = model.reserve() else {
        return failure(StatusCode::TOO_MANY_REQUESTS, "Local inference is busy");
    };
    let (tx, rx) = mpsc::channel(BUFFERED_FRAMES);
    tokio::spawn(async move {
        let result = generate(&model, &request.prompt, &tx, None, Instant::now() + WINDOW).await;
        drop(permit);
        let event = match result {
            Ok(output) => Event::finished(&output),
            Err(ModelTurnStop::Disconnected) => return,
            Err(problem) => Event::Error {
                message: match problem {
                    ModelTurnStop::Timeout => "Local inference timed out",
                    _ => "Local inference did not complete",
                }
                .into(),
                code: None,
            },
        };
        notify(&tx, event).await;
    });
    stream_response(StatusCode::OK, rx, None)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn timeout_reaps_the_bridge_before_returning() {
        let model = LocalModel {
            port: 1,
            bridge: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/inference_silent.py"),
            quota: Arc::new(Semaphore::new(1)),
            profiles: BTreeSet::new(),
            config_id: "timeout-fixture".into(),
        };
        let permit = model.reserve().unwrap();
        let (tx, mut rx) = mpsc::channel(BUFFERED_FRAMES);
        let result = generate(
            &model,
            "synthetic prompt",
            &tx,
            None,
            Instant::now() + Duration::from_secs(1),
        )
        .await;
        assert!(matches!(result, Err(ModelTurnStop::Timeout)));
        let Event::Text { text } = rx.try_recv().expect("child PID frame") else {
            panic!("expected the fixture to report its PID");
        };
        let pid = text.parse::<u32>().unwrap();
        assert!(!PathBuf::from(format!("/proc/{pid}")).exists());
        drop(permit);
        assert!(model.reserve().is_some());
    }
}
