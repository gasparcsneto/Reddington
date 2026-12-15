//! Linux capsule for an operator-approved local embedding model.
use crate::memory_embeddings::{MemoryEmbeddingLease, MemoryEmbeddingModel};
use crate::model::{Error, Result as StoreResult, valid_id};
use crate::sqlite::SqliteStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{Instant, sleep_until};

const LAUNCHER: &str = "/usr/bin/bwrap";
const MANIFEST: &str = include_str!("../integrations/memory_embedding_model.json");
const CAPSULE: &str = include_str!("../integrations/memory_embedding.py");
const MAX_RESPONSE: usize = 65_536;
const DIMENSION: usize = 1024;
const CONTEXT: usize = 1024;
const QUERY_BUDGET: Duration = Duration::from_secs(5);
const DOCUMENT_BUDGET: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
pub enum EmbeddingError {
    Forbidden,
    Busy,
    InvalidInput,
    ContextLimit,
    Artifact,
    Isolation,
    Timeout,
    Provider,
    Store(Error),
}

impl fmt::Display for EmbeddingError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Forbidden => "local memory embedding is disabled for this profile",
            Self::Busy => "local memory embedding is busy",
            Self::InvalidInput => "invalid memory embedding input",
            Self::ContextLimit => "memory embedding context limit exceeded",
            Self::Artifact => "memory embedding artifact verification failed",
            Self::Isolation => "memory embedding capsule is unavailable",
            Self::Timeout => "memory embedding request timed out",
            Self::Provider => "memory embedding provider failed",
            Self::Store(_) => "memory embedding storage operation failed",
        })
    }
}

impl std::error::Error for EmbeddingError {}

impl From<Error> for EmbeddingError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    Query,
    Document,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum PeerResponse {
    Ok {
        vector: Vec<f32>,
        prompt_tokens: usize,
    },
    Input {},
    ContextLimit {},
    Artifact {},
    Isolation {},
    Provider {},
}

pub struct LocalEmbedding {
    pub vector: Vec<f32>,
    pub prompt_tokens: usize,
}

pub struct EmbeddingJob {
    lease: MemoryEmbeddingLease,
    permit: OwnedSemaphorePermit,
}

pub struct CompletedEmbedding {
    lease: MemoryEmbeddingLease,
    result: Result<LocalEmbedding, EmbeddingError>,
}

impl CompletedEmbedding {
    pub fn publish(
        self,
        store: &mut SqliteStore,
        clock: impl FnOnce() -> StoreResult<i64>,
    ) -> Result<(), EmbeddingError> {
        match self.result {
            Ok(output) => Ok(store.publish_memory_embedding(&self.lease, &output.vector, clock)?),
            Err(error) => {
                let retryable = matches!(error, EmbeddingError::Provider | EmbeddingError::Timeout);
                match store.fail_memory_embedding(&self.lease, retryable, clock) {
                    Ok(()) | Err(Error::StaleLease) => Err(error),
                    Err(storage) => Err(storage.into()),
                }
            }
        }
    }
}

pub struct LocalEmbeddingRuntime {
    archive: PathBuf,
    weights: PathBuf,
    profiles: BTreeSet<String>,
    fingerprint: String,
    slot: Arc<Semaphore>,
}

fn checked_path(path: &Path) -> Result<PathBuf, EmbeddingError> {
    if !path.is_absolute() || !path.is_file() {
        return Err(EmbeddingError::Artifact);
    }
    path.canonicalize().map_err(|_| EmbeddingError::Artifact)
}

impl LocalEmbeddingRuntime {
    /// Operator-owned paths and explicit profile grants. One instance is shared by an installation.
    pub fn open(
        archive: &Path,
        weights: &Path,
        profiles: BTreeSet<String>,
    ) -> Result<Self, EmbeddingError> {
        if profiles.iter().any(|profile| !valid_id(profile)) {
            return Err(EmbeddingError::Forbidden);
        }
        if !Path::new(LAUNCHER).is_file() {
            return Err(EmbeddingError::Isolation);
        }
        let manifest: serde_json::Value =
            serde_json::from_str(MANIFEST).map_err(|_| EmbeddingError::Artifact)?;
        if manifest["dimension"].as_u64() != Some(DIMENSION as u64)
            || manifest["context_tokens"].as_u64() != Some(CONTEXT as u64)
            || manifest["tokenizer"]["embedding_input"] != "token_ids"
        {
            return Err(EmbeddingError::Artifact);
        }
        let canonical = serde_json::to_vec(&manifest).map_err(|_| EmbeddingError::Artifact)?;
        Ok(Self {
            archive: checked_path(archive)?,
            weights: checked_path(weights)?,
            profiles,
            fingerprint: format!("{:x}", Sha256::digest(canonical)),
            slot: Arc::new(Semaphore::new(1)),
        })
    }

    fn authorize(&self, model: &MemoryEmbeddingModel) -> Result<(), EmbeddingError> {
        if !self.profiles.contains(model.profile())
            || model.fingerprint() != self.fingerprint
            || model.dimension() != DIMENSION
        {
            return Err(EmbeddingError::Forbidden);
        }
        Ok(())
    }

    pub fn allows_profile(&self, profile: &str) -> bool {
        self.profiles.contains(profile)
    }

    async fn verify(&self) -> Result<(), EmbeddingError> {
        let permit = self.reserve()?;
        self.request("Verificação local de embeddings.", Purpose::Query, permit)
            .await?;
        Ok(())
    }

    /// An explicit operator opt-in. The caller decides which configured profiles to activate.
    pub async fn enable_profile(
        &self,
        store: &mut SqliteStore,
        profile: &str,
    ) -> Result<MemoryEmbeddingModel, EmbeddingError> {
        if !self.profiles.contains(profile) {
            return Err(EmbeddingError::Forbidden);
        }
        self.verify().await?;
        Ok(store.configure_memory_embeddings(profile, &self.fingerprint, DIMENSION, false)?)
    }

    /// Verify the shared capsule once before activating the configured profile set.
    pub async fn enable_profiles(
        &self,
        store: &mut SqliteStore,
    ) -> Result<Vec<MemoryEmbeddingModel>, EmbeddingError> {
        self.verify().await?;
        Ok(store.configure_memory_embedding_profiles(
            &self.profiles,
            &self.fingerprint,
            DIMENSION,
        )?)
    }

    /// The eventual API must also verify the live login before calling and after computing.
    pub async fn query(
        &self,
        model: &MemoryEmbeddingModel,
        text: &str,
    ) -> Result<LocalEmbedding, EmbeddingError> {
        self.authorize(model)?;
        let permit = self.reserve()?;
        self.request(text, Purpose::Query, permit).await
    }

    /// Execute one durable indexing reservation without holding a SQLite transaction over the model.
    pub async fn index_one(
        &self,
        store: &mut SqliteStore,
        model: &MemoryEmbeddingModel,
        clock: impl Fn() -> StoreResult<i64>,
    ) -> Result<bool, EmbeddingError> {
        let Some(job) = self.begin_index(store, model, &clock)? else {
            return Ok(false);
        };
        self.compute_index(job).await.publish(store, clock)?;
        Ok(true)
    }

    pub fn begin_index(
        &self,
        store: &mut SqliteStore,
        model: &MemoryEmbeddingModel,
        clock: impl FnOnce() -> StoreResult<i64>,
    ) -> Result<Option<EmbeddingJob>, EmbeddingError> {
        self.authorize(model)?;
        let permit = self.reserve()?;
        Ok(store
            .claim_memory_embedding(model, clock)?
            .map(|lease| EmbeddingJob { lease, permit }))
    }

    pub async fn compute_index(&self, job: EmbeddingJob) -> CompletedEmbedding {
        let EmbeddingJob { lease, permit } = job;
        let result = self.request(lease.text(), Purpose::Document, permit).await;
        CompletedEmbedding { lease, result }
    }

    fn reserve(&self) -> Result<OwnedSemaphorePermit, EmbeddingError> {
        self.slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| EmbeddingError::Busy)
    }

    fn capsule_command(&self) -> Command {
        let mut command = Command::new(LAUNCHER);
        command.args([
            "--unshare-all",
            "--die-with-parent",
            "--new-session",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
            "--symlink",
            "usr/bin",
            "/bin",
            "--symlink",
            "usr/lib",
            "/lib",
            "--symlink",
            "usr/lib64",
            "/lib64",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ]);
        command
            .arg(&self.archive)
            .args(["/input/llama.tar.gz", "--ro-bind"]);
        command.arg(&self.weights).args([
            "/input/model.gguf",
            "--clearenv",
            "--setenv",
            "PATH",
            "/usr/bin:/bin",
            "--setenv",
            "HOME",
            "/tmp",
            "--setenv",
            "LANG",
            "C.UTF-8",
            "--chdir",
            "/tmp",
            "--",
            "/usr/bin/python3",
            "-I",
            "-B",
            "-c",
            CAPSULE,
            MANIFEST,
        ]);
        command
    }

    async fn request(
        &self,
        text: &str,
        purpose: Purpose,
        permit: OwnedSemaphorePermit,
    ) -> Result<LocalEmbedding, EmbeddingError> {
        let (limit, budget) = match purpose {
            Purpose::Query => (256, QUERY_BUDGET),
            Purpose::Document => (4096, DOCUMENT_BUDGET),
        };
        if text.len() > limit
            || text.contains('\0')
            || text
                .trim_matches([' ', '\t', '\r', '\n', '\x0b', '\x0c'])
                .is_empty()
        {
            return Err(EmbeddingError::InvalidInput);
        }
        #[derive(Serialize)]
        struct Request<'a> {
            purpose: Purpose,
            text: &'a str,
        }
        let input = serde_json::to_vec(&Request { purpose, text })
            .map_err(|_| EmbeddingError::InvalidInput)?;
        let response = supervise(self.capsule_command(), input, permit, budget).await?;
        decode_response(&response)
    }
}

fn decode_response(response: &[u8]) -> Result<LocalEmbedding, EmbeddingError> {
    let response: PeerResponse =
        serde_json::from_slice(response).map_err(|_| EmbeddingError::Provider)?;
    match response {
        PeerResponse::Ok {
            vector,
            prompt_tokens,
        } if vector.len() == DIMENSION
            && (1..=CONTEXT).contains(&prompt_tokens)
            && vector.iter().all(|value| value.is_finite())
            && (vector
                .iter()
                .map(|value| f64::from(*value).powi(2))
                .sum::<f64>()
                - 1.0)
                .abs()
                < 0.003 =>
        {
            Ok(LocalEmbedding {
                vector,
                prompt_tokens,
            })
        }
        PeerResponse::Input {} => Err(EmbeddingError::InvalidInput),
        PeerResponse::ContextLimit {} => Err(EmbeddingError::ContextLimit),
        PeerResponse::Artifact {} => Err(EmbeddingError::Artifact),
        PeerResponse::Isolation {} => Err(EmbeddingError::Isolation),
        _ => Err(EmbeddingError::Provider),
    }
}

async fn exchange(child: &mut Child, input: &[u8]) -> Result<Vec<u8>, EmbeddingError> {
    let mut stdin = child.stdin.take().ok_or(EmbeddingError::Provider)?;
    stdin
        .write_all(input)
        .await
        .map_err(|_| EmbeddingError::Provider)?;
    drop(stdin);
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or(EmbeddingError::Provider)?
        .take((MAX_RESPONSE + 1) as u64)
        .read_to_end(&mut output)
        .await
        .map_err(|_| EmbeddingError::Provider)?;
    if output.len() > MAX_RESPONSE || !child.wait().await.is_ok_and(|status| status.success()) {
        return Err(EmbeddingError::Provider);
    }
    Ok(output)
}

async fn supervise(
    mut command: Command,
    input: Vec<u8>,
    permit: OwnedSemaphorePermit,
    budget: Duration,
) -> Result<Vec<u8>, EmbeddingError> {
    let (mut sender, receiver) = oneshot::channel();
    tokio::spawn(async move {
        let deadline = Instant::now() + budget;
        let output = match command
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(mut child) => {
                let result = tokio::select! {
                    result = exchange(&mut child, &input) => result,
                    () = sleep_until(deadline) => Err(EmbeddingError::Timeout),
                    () = sender.closed() => Err(EmbeddingError::Provider),
                };
                if result.is_err() {
                    // Reap the launcher before making the slot available. Bubblewrap tears down its PID namespace.
                    let _ = child.kill().await;
                }
                result
            }
            Err(_) => Err(EmbeddingError::Isolation),
        };
        drop(permit);
        let _ = sender.send(output);
    });
    receiver.await.map_err(|_| EmbeddingError::Provider)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::{sleep, timeout};

    fn fixture(script: &str) -> Command {
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-I", "-B", "-c", script]);
        command
    }

    #[test]
    fn validates_closed_response_shape_dimension_and_measured_tokens() {
        let mut vector = vec![0.0; DIMENSION];
        vector[0] = 1.0;
        let mut output = serde_json::json!({"status":"ok","vector":vector,"prompt_tokens":12});
        let valid = decode_response(&serde_json::to_vec(&output).unwrap()).unwrap();
        assert_eq!(valid.prompt_tokens, 12);
        output["prompt_tokens"] = serde_json::json!(CONTEXT + 1);
        assert!(matches!(
            decode_response(&serde_json::to_vec(&output).unwrap()),
            Err(EmbeddingError::Provider)
        ));
        for input in [
            &br#"{"status":"ok","vector":[1.0],"prompt_tokens":1}"#[..],
            &br#"{"status":"context_limit","text":"unexpected"}"#[..],
            &br#"{"status":"artifact"}{"status":"artifact"}"#[..],
        ] {
            assert!(matches!(
                decode_response(input),
                Err(EmbeddingError::Provider)
            ));
        }
    }

    #[tokio::test]
    async fn bounds_output_and_releases_slot_after_timeout() {
        let slot = Arc::new(Semaphore::new(1));
        let permit = slot.clone().try_acquire_owned().unwrap();
        let result = supervise(
            fixture("import sys, time; sys.stdout.buffer.write(b'x'*65537); sys.stdout.flush(); time.sleep(60)"),
            vec![], permit, Duration::from_secs(2),
        ).await;
        assert_eq!(result, Err(EmbeddingError::Provider));
        let permit = slot.clone().try_acquire_owned().unwrap();
        assert_eq!(
            supervise(
                fixture("import time; time.sleep(60)"),
                vec![],
                permit,
                Duration::from_millis(50)
            )
            .await,
            Err(EmbeddingError::Timeout)
        );
        assert!(slot.try_acquire_owned().is_ok());
    }

    #[tokio::test]
    async fn dropping_the_request_cancels_the_child_and_returns_the_slot() {
        let slot = Arc::new(Semaphore::new(1));
        let permit = slot.clone().try_acquire_owned().unwrap();
        let compute = tokio::spawn(supervise(
            fixture("import time; time.sleep(60)"),
            vec![],
            permit,
            Duration::from_secs(20),
        ));
        sleep(Duration::from_millis(50)).await;
        assert!(slot.clone().try_acquire_owned().is_err());
        compute.abort();
        assert!(compute.await.unwrap_err().is_cancelled());
        assert!(
            timeout(Duration::from_secs(2), slot.acquire_owned())
                .await
                .unwrap()
                .is_ok()
        );
    }
}
