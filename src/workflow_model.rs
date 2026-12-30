//! Bounded workflow dispatch for registered OpenAI-compatible and local model providers.
use crate::model::{Error, Node, NodeKind, Payload, Result, payload_at_path, validate_payload};
use crate::model_providers::{Classification, ModelProvider, ProviderKind};
use crate::ports::Failure;
use crate::sqlite::SqliteStore;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::time::timeout;

const MAX_REPLY_BYTES: usize = 32 * 1024;
const DISPATCH_TIMEOUT: Duration = Duration::from_secs(40);
const STREAM_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_STREAM_BYTES: u64 = 1024 * 1024;

pub struct DispatchRequest {
    pub provider: ModelProvider,
    pub model_id: String,
    pub prompt: String,
    pub skill_markdown: Option<String>,
    pub images: Vec<String>,
    /// Optional system message sent ahead of the prompt.
    pub system_prompt: Option<String>,
}

pub fn assemble_prompt(
    node: &Node,
    input: &Payload,
    skill_markdown: Option<&str>,
) -> Result<String> {
    assemble_prompt_with(node, input, skill_markdown, |text| Ok(text.to_owned()))
}

fn assemble_prompt_with(
    node: &Node,
    input: &Payload,
    skill_markdown: Option<&str>,
    mut render: impl FnMut(&str) -> Result<String>,
) -> Result<String> {
    let binding = node
        .model
        .as_ref()
        .ok_or_else(|| Error::Invalid("LLM node is missing a model binding".into()))?;
    let mut parts = Vec::new();
    if let Some(markdown) = skill_markdown.filter(|text| !text.trim().is_empty()) {
        parts.push((format!("Skill instructions:\n{markdown}"), true));
    }
    if let Some(prompt) = &binding.prompt {
        parts.push((prompt.clone(), true));
    }
    if let Some(path) = &binding.prompt_path {
        let value = payload_at_path(input, path)
            .ok_or_else(|| Error::Invalid("prompt path is missing from the step input".into()))?;
        parts.push((
            match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
            false,
        ));
    }
    let prompt = parts
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    if prompt.trim().is_empty() || prompt.len() > 8_192 {
        return Err(Error::Invalid(
            "assembled model prompt is empty or too large".into(),
        ));
    }
    let rendered = parts
        .into_iter()
        .map(
            |(text, configured)| {
                if configured { render(&text) } else { Ok(text) }
            },
        )
        .collect::<Result<Vec<_>>>()?
        .join("\n\n");
    Ok(rendered)
}

pub fn prepare(store: &SqliteStore, node: &Node, input: &Payload) -> Result<DispatchRequest> {
    prepare_with(store, node, input, None)
}

/// Prepare a claimed model step without treating received data as a template.
pub fn prepare_run(
    store: &SqliteStore,
    node: &Node,
    input: &Payload,
    run_id: i64,
) -> Result<DispatchRequest> {
    prepare_with(store, node, input, Some(run_id))
}

fn prepare_with(
    store: &SqliteStore,
    node: &Node,
    input: &Payload,
    run_id: Option<i64>,
) -> Result<DispatchRequest> {
    if node.kind != NodeKind::Llm {
        return Err(Error::Invalid("expected an LLM node".into()));
    }
    let binding = node
        .model
        .as_ref()
        .ok_or_else(|| Error::Invalid("LLM node is missing a model binding".into()))?;
    binding.validate()?;
    let skill_markdown = published_skill(store, binding.skill_id.as_deref())?;
    let prompt = match run_id {
        Some(run_id) => assemble_prompt_with(node, input, skill_markdown.as_deref(), |text| {
            store.interpolate_run_text(run_id, text, input)
        })?,
        None => assemble_prompt(node, input, skill_markdown.as_deref())?,
    };
    let request = request_for(
        store,
        &binding.provider_id,
        binding.model_id.clone(),
        skill_markdown,
        prompt,
        input,
    )?;
    // The former whole-request interpolation imposed this additional limit.
    if run_id.is_some() && request.prompt.len() > 16_384 {
        return Err(Error::Invalid("assembled model prompt is too large".into()));
    }
    Ok(request)
}

/// A request for a prompt a node put together while running: a crew member's
/// turn, a router's or a comparison's question. Such a prompt carries the
/// step's input and earlier answers, so it is not held to what a person may
/// type into a node's prompt field (4 KiB, no carriage return); only the
/// size of the request as a whole bounds it.
pub fn prepare_assembled(
    store: &SqliteStore,
    provider_id: &str,
    model_id: Option<String>,
    skill_id: Option<&str>,
    prompt: &str,
    input: &Payload,
) -> Result<DispatchRequest> {
    let skill_markdown = published_skill(store, skill_id)?;
    let mut parts = Vec::new();
    if let Some(markdown) = skill_markdown
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        parts.push(format!("Skill instructions:\n{markdown}"));
    }
    parts.push(prompt.replace("\r\n", "\n").replace('\r', "\n"));
    request_for(
        store,
        provider_id,
        model_id,
        skill_markdown,
        parts.join("\n\n"),
        input,
    )
}

fn published_skill(store: &SqliteStore, skill_id: Option<&str>) -> Result<Option<String>> {
    match skill_id {
        Some(skill_id) => {
            Ok(Some(store.published_skill_markdown(skill_id)?.ok_or_else(
                || Error::Invalid("published skill is required".into()),
            )?))
        }
        None => Ok(None),
    }
}

fn request_for(
    store: &SqliteStore,
    provider_id: &str,
    model_id: Option<String>,
    skill_markdown: Option<String>,
    prompt: String,
    input: &Payload,
) -> Result<DispatchRequest> {
    let provider = store.model_provider(provider_id)?;
    if !provider.enabled {
        return Err(Error::Invalid("model provider is disabled".into()));
    }
    if provider.kind == ProviderKind::Acp {
        return Err(Error::Invalid(
            "ACP providers cannot run workflow LLM nodes yet".into(),
        ));
    }
    if provider.secret_required && !provider.secret_configured {
        return Err(Error::Invalid(
            "referenced provider secret is not configured".into(),
        ));
    }
    let (extra, images) = crate::workflow_media::multimodal_context(store, input);
    let prompt = crate::workflow_media::append_multimodal_text(prompt, &extra);
    if prompt.trim().is_empty() || prompt.len() > 24_576 {
        return Err(Error::Invalid(
            "assembled model prompt is empty or too large".into(),
        ));
    }
    Ok(DispatchRequest {
        system_prompt: None,
        model_id: model_id.unwrap_or_else(|| provider.model_id.clone()),
        provider,
        prompt,
        skill_markdown,
        images,
    })
}

pub fn apply_reply(node: &Node, mut input: Payload, reply: &str) -> Result<Payload> {
    let field = node
        .model
        .as_ref()
        .map(|binding| binding.output_key())
        .unwrap_or("reply");
    input.insert(field.to_owned(), Value::String(reply.to_owned()));
    if let Some(binding) = &node.model {
        input.insert(
            "model_provider".into(),
            Value::String(binding.provider_id.clone()),
        );
    }
    validate_payload(&input)?;
    Ok(input)
}

fn chat_url(provider: &ModelProvider) -> Result<String> {
    let base = if let Some(url) = provider.base_url.as_deref() {
        url.trim_end_matches('/').to_owned()
    } else if provider.kind == ProviderKind::LlamaLocal {
        let port = std::env::var("REDDINGTON_LLAMA_PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port > 0)
            .ok_or_else(|| {
                Error::Invalid(
                    "local llama.cpp runtime is not configured for workflow dispatch".into(),
                )
            })?;
        format!("http://127.0.0.1:{port}/v1")
    } else {
        return Err(Error::Invalid("provider base URL is required".into()));
    };
    if base.ends_with("/chat/completions") {
        Ok(base)
    } else if base.ends_with("/v1") {
        Ok(format!("{base}/chat/completions"))
    } else {
        Ok(format!("{base}/v1/chat/completions"))
    }
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/openai_chat.py")
}

fn helper_command(
    request: &DispatchRequest,
    stream: bool,
    max_tokens: Option<u32>,
) -> std::result::Result<(Command, Vec<u8>), Failure> {
    let url = chat_url(&request.provider).map_err(|_| Failure::InvalidOutput)?;
    let payload = json!({
        "url": url,
        "model": request.model_id,
        "prompt": request.prompt,
        "api_key_env": request.provider.api_key_env,
        "classification": match request.provider.classification {
            Classification::Standard => "standard",
            Classification::Abliterated => "abliterated",
        },
        "locality": match request.provider.locality {
            crate::model_providers::Locality::Local => "local",
            crate::model_providers::Locality::Cloud => "cloud",
        },
        "timeout_ms": 35_000,
        "images": request.images,
        "system": request.system_prompt,
        "stream": stream,
        "max_tokens": max_tokens
    });
    let encoded = serde_json::to_vec(&payload).map_err(|_| Failure::InvalidOutput)?;
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-u"])
        .arg(helper_path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(name) = &request.provider.api_key_env
        && let Some(value) = std::env::var_os(name)
    {
        command.env(name, value);
    }
    if let Ok(port) = std::env::var("REDDINGTON_LLAMA_PORT") {
        command.env("REDDINGTON_LLAMA_PORT", port);
    }
    Ok((command, encoded))
}

/// What a call the helper could not complete failed with. A provider that
/// refused for now and said how long to wait (`retry_after_ms`, which the
/// helper reads from the answer's headers) is not asked again before then.
fn refusal(body: &Value) -> Failure {
    match body.get("retry_after_ms").and_then(Value::as_u64) {
        Some(wait) if wait > 0 => {
            Failure::Throttled(u32::try_from(wait.div_ceil(1_000)).unwrap_or(u32::MAX))
        }
        _ => Failure::Transient,
    }
}

/// Receives the text of model calls made while a workflow step runs.
pub struct LiveTokens {
    sink: Box<dyn Fn(&str) + Send + Sync>,
    calls: std::sync::atomic::AtomicUsize,
}

tokio::task_local! {
    static LIVE_TOKENS: std::sync::Arc<LiveTokens>;
}

/// Runs `step` with every [`dispatch`] it makes streamed into `sink`, so a
/// node that calls models several times (an agent turn, crew members, router
/// attempts, compare candidates, loop items) shows its text as it arrives.
/// Each call is introduced by a line naming the provider and model.
pub async fn with_live_tokens<F: Future>(
    sink: impl Fn(&str) + Send + Sync + 'static,
    step: F,
) -> F::Output {
    let live = std::sync::Arc::new(LiveTokens {
        sink: Box::new(sink),
        calls: std::sync::atomic::AtomicUsize::new(0),
    });
    LIVE_TOKENS.scope(live, step).await
}

/// The text a call sends, for the run's meter. `None` outside a metered step.
fn metered_prompt(request: &DispatchRequest) -> Option<String> {
    crate::run_limits::current()?;
    let mut sent = String::with_capacity(request.prompt.len());
    for part in [
        request.system_prompt.as_deref(),
        request.skill_markdown.as_deref(),
        Some(request.prompt.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        sent.push_str(part);
    }
    Some(sent)
}

/// Calls the model. Inside a workflow step the call is counted against the
/// run's ceilings first, and refused with [`Failure::LimitExceeded`] past one.
pub async fn dispatch(request: &DispatchRequest) -> std::result::Result<String, Failure> {
    let sent = metered_prompt(request);
    if let Some(sent) = &sent {
        crate::run_limits::admit(sent).map_err(Failure::LimitExceeded)?;
    }
    // Dropped while waiting: the prompt was sent, and that much is counted.
    let mut bill = DroppedCall {
        provider: &request.provider,
        sent,
        received: String::new(),
    };
    let reply = dispatch_unmetered(request).await;
    let sent = bill.sent.take();
    let reply = reply?;
    if let Some(sent) = &sent {
        crate::run_limits::charge(&request.provider, sent, &reply);
    }
    Ok(reply)
}

async fn dispatch_unmetered(request: &DispatchRequest) -> std::result::Result<String, Failure> {
    if let Ok(live) = LIVE_TOKENS.try_with(std::sync::Arc::clone) {
        let earlier = live
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let lead = if earlier == 0 { "" } else { "\n\n" };
        (live.sink)(&format!(
            "{lead}▸ {} · {}\n",
            request.provider.name, request.model_id
        ));
        // A cancelled run drops this future, which kills the provider call.
        return match stream_unmetered(request, |delta| (live.sink)(delta), std::future::pending())
            .await?
        {
            StreamEnd::Completed(text) => Ok(text),
            StreamEnd::Cancelled(_) => Err(Failure::Transient),
        };
    }
    ask_once(request, None).await
}

/// One call whose answer the provider is told to keep within `max_tokens`,
/// for a caller outside a workflow step: nothing is counted against a run.
pub async fn dispatch_short(
    request: &DispatchRequest,
    max_tokens: u32,
) -> std::result::Result<String, Failure> {
    ask_once(request, Some(max_tokens)).await
}

async fn ask_once(
    request: &DispatchRequest,
    max_tokens: Option<u32>,
) -> std::result::Result<String, Failure> {
    let (mut command, encoded) = helper_command(request, false, max_tokens)?;
    let mut child = command.spawn().map_err(|_| Failure::Transient)?;
    let mut stdin = child.stdin.take().ok_or(Failure::Transient)?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| Failure::Transient)?;
    drop(stdin);
    let mut stdout = child.stdout.take().ok_or(Failure::Transient)?;
    let mut output = Vec::new();
    let read = timeout(DISPATCH_TIMEOUT, async {
        stdout
            .read_to_end(&mut output)
            .await
            .map_err(|_| Failure::Transient)?;
        child.wait().await.map_err(|_| Failure::Transient)
    })
    .await
    .map_err(|_| Failure::Transient)??;
    if !read.success() || output.len() > MAX_REPLY_BYTES {
        return Err(Failure::Transient);
    }
    let body: Value = serde_json::from_slice(&output).map_err(|_| Failure::InvalidOutput)?;
    if body.get("ok") != Some(&Value::Bool(true)) {
        return Err(refusal(&body));
    }
    let text = body
        .get("text")
        .and_then(Value::as_str)
        .ok_or(Failure::InvalidOutput)?;
    if text.len() > MAX_REPLY_BYTES {
        return Err(Failure::InvalidOutput);
    }
    Ok(text.to_owned())
}

/// How a streamed completion ended. `Cancelled` carries the text received so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEnd {
    Completed(String),
    Cancelled(String),
}

/// Streams a completion token by token. `on_delta` sees every text fragment as
/// it arrives; when `cancelled` resolves the provider call is killed at once.
/// Providers that ignore `stream` still work: their reply arrives as one delta.
pub async fn dispatch_stream(
    request: &DispatchRequest,
    mut on_delta: impl FnMut(&str),
    cancelled: impl Future<Output = ()>,
) -> std::result::Result<StreamEnd, Failure> {
    let sent = metered_prompt(request);
    if let Some(sent) = &sent {
        crate::run_limits::admit(sent).map_err(Failure::LimitExceeded)?;
    }
    let mut bill = DroppedCall {
        provider: &request.provider,
        sent,
        received: String::new(),
    };
    let mut noted = |delta: &str| {
        if bill.sent.is_some() {
            bill.received.push_str(delta);
        }
        on_delta(delta)
    };
    let end = stream_unmetered(request, &mut noted, cancelled).await;
    // The call ended by itself: it is charged here, or, having failed, not at all.
    let sent = bill.sent.take();
    let end = end?;
    if let Some(sent) = &sent {
        // Text received before a cancel was paid for too.
        let (StreamEnd::Completed(text) | StreamEnd::Cancelled(text)) = &end;
        crate::run_limits::charge(&request.provider, sent, text);
    }
    Ok(end)
}

/// A call that was dropped while the model was writing, because its step was
/// dropped (the run was cancelled or stopped at its time ceiling): the prompt
/// was sent and text may have been received, and what is known of both is
/// charged as the call goes. A call that ends by itself takes `sent` back and
/// charges there.
struct DroppedCall<'a> {
    provider: &'a ModelProvider,
    sent: Option<String>,
    received: String,
}

impl Drop for DroppedCall<'_> {
    fn drop(&mut self) {
        if let Some(sent) = &self.sent {
            crate::run_limits::charge(self.provider, sent, &self.received);
        }
    }
}

async fn stream_unmetered(
    request: &DispatchRequest,
    mut on_delta: impl FnMut(&str),
    cancelled: impl Future<Output = ()>,
) -> std::result::Result<StreamEnd, Failure> {
    let (mut command, encoded) = helper_command(request, true, None)?;
    let mut child = command.spawn().map_err(|_| Failure::Transient)?;
    let mut stdin = child.stdin.take().ok_or(Failure::Transient)?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| Failure::Transient)?;
    drop(stdin);
    let stdout = child.stdout.take().ok_or(Failure::Transient)?;
    let mut lines = BufReader::new(stdout.take(MAX_STREAM_BYTES)).lines();
    let mut partial = String::new();
    let deadline = tokio::time::sleep(STREAM_TIMEOUT);
    tokio::pin!(cancelled, deadline);
    loop {
        let line = tokio::select! {
            biased;
            _ = &mut cancelled => {
                let _ = child.kill().await;
                return Ok(StreamEnd::Cancelled(partial));
            }
            _ = &mut deadline => {
                let _ = child.kill().await;
                return Err(Failure::Transient);
            }
            line = lines.next_line() => line.map_err(|_| Failure::Transient)?,
        };
        let Some(line) = line else {
            return Err(Failure::Transient);
        };
        let body: Value = serde_json::from_str(&line).map_err(|_| Failure::InvalidOutput)?;
        if let Some(delta) = body.get("delta").and_then(Value::as_str) {
            if partial.len() + delta.len() > MAX_REPLY_BYTES {
                let _ = child.kill().await;
                return Err(Failure::InvalidOutput);
            }
            partial.push_str(delta);
            on_delta(delta);
            continue;
        }
        if body.get("ok") != Some(&Value::Bool(true)) {
            return Err(refusal(&body));
        }
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| text.len() <= MAX_REPLY_BYTES)
            .ok_or(Failure::InvalidOutput)?;
        let _ = child.wait().await;
        return Ok(StreamEnd::Completed(text.to_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_providers::{Locality, ModelBinding};
    use serde_json::json;

    #[test]
    fn a_refusal_that_names_a_wait_is_throttled_and_any_other_is_transient() {
        let wait = |body: Value| match refusal(&body) {
            Failure::Throttled(seconds) => Some(seconds),
            Failure::Transient => None,
            other => panic!("unexpected failure: {other:?}"),
        };
        assert_eq!(wait(json!({"ok": false, "error": "x"})), None);
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 0})), None);
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": "7000"})), None);
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": -5})), None);
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 1.5})), None);
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": null})), None);
        // Whole seconds, rounded up: a step is never tried before the time asked.
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 1})), Some(1));
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 1_000})), Some(1));
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 1_001})), Some(2));
        assert_eq!(wait(json!({"ok": false, "retry_after_ms": 7_000})), Some(7));
        assert_eq!(
            wait(json!({"ok": false, "retry_after_ms": u64::MAX})),
            Some(u32::MAX)
        );
    }

    #[test]
    fn assembles_prompt_from_binding_and_input_path() {
        let node = Node {
            id: "ask".into(),
            kind: NodeKind::Llm,
            node_version: None,
            fields: None,
            mcp: None,
            predicate: None,
            wait_ms: None,
            wait_until_ms: None,
            wait_for_signal: false,
            inputs: None,
            item_merge_by_index: false,
            join_first_produced: false,
            execute_once: false,
            always_output_data: false,
            item_path: None,
            batch_size: None,
            model: Some(ModelBinding {
                provider_id: "fixture-provider".into(),
                model_id: None,
                skill_id: None,
                prompt: Some("Summarize.".into()),
                prompt_path: Some(vec!["text".into()]),
                output_field: Some("reply".into()),
            }),
            permission_mode: None,
            agent_id: None,
            agent: None,
            trigger: None,
            memory: None,
            checkpoint: None,
            switch: None,
            subworkflow: None,
            mcp_tool: None,
            compare: None,
            http: None,
            transform: None,
            knowledge: None,
            crew: None,
            router: None,
            human_input: None,
            code: None,
            loop_node: None,
            guardrail: None,
            media: None,
            notify: None,
            cache: None,
            web_extract: None,
            data_table: None,
            output_schema: None,
            repair_on_invalid: false,
            retry: None,
            on_error: None,
            pin_enabled: false,
            pinned_output: None,
            disabled: false,
            notes: None,
            notes_in_flow: false,
            position: None,
        };
        let input = json!({"text":"hello world"}).as_object().unwrap().clone();
        let prompt = assemble_prompt(&node, &input, Some("Stay concise.")).unwrap();
        assert!(prompt.contains("Stay concise."));
        assert!(prompt.contains("Summarize."));
        assert!(prompt.contains("hello world"));
        assert!(!prompt.contains("sk-"));

        let input = json!({"text":"{{input.marker}}", "marker":"private"})
            .as_object()
            .unwrap()
            .clone();
        let prompt = assemble_prompt_with(&node, &input, Some("{{input.marker}}"), |text| {
            crate::workspace_vars::interpolate(text, &Default::default(), &input)
        })
        .unwrap();
        assert_eq!(
            prompt,
            "Skill instructions:\nprivate\n\nSummarize.\n\n{{input.marker}}"
        );
    }

    #[tokio::test]
    async fn a_dropped_call_is_charged_once_and_an_ended_one_not_here() {
        use crate::run_limits::{Budget, Meter, current, with_meter};
        let provider = local_provider();
        let spend = with_meter(Meter::new(7, "ask", 1, Budget::default()), async {
            // Dropped with text received: one call, prompt and text counted.
            drop(DroppedCall {
                provider: &provider,
                sent: Some("a prompt of some length".into()),
                received: "twelve chars".into(),
            });
            let first = current().unwrap();
            assert_eq!(first.calls, 1);
            assert!(first.prompt_tokens > 0 && first.completion_tokens > 0);
            // Ended by itself: `sent` was taken back, so dropping charges nothing.
            let mut ended = DroppedCall {
                provider: &provider,
                sent: Some("another prompt".into()),
                received: "more".into(),
            };
            assert!(ended.sent.take().is_some());
            drop(ended);
            assert_eq!(current().unwrap(), first);
            first
        })
        .await;
        assert_eq!((spend.run_id, spend.node_id.as_str()), (7, "ask"));
        // Outside a step there is no meter, and dropping is harmless.
        drop(DroppedCall {
            provider: &provider,
            sent: Some("unmetered".into()),
            received: String::new(),
        });
        assert!(current().is_none());
    }

    fn local_provider() -> ModelProvider {
        ModelProvider {
            id: "fixture-provider".into(),
            name: "fixture-provider".into(),
            kind: ProviderKind::OpenaiCompatible,
            classification: Classification::Abliterated,
            locality: Locality::Local,
            model_id: "fixture-local-instruct".into(),
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            context_window: Some(8192),
            api_key_env: None,
            secret_required: false,
            secret_configured: true,
            enabled: true,
            builtin: false,
            harness: None,
            revision: 1,
            created_ms: 1,
            updated_ms: 1,
            input_cost_per_1m: 0.0,
            output_cost_per_1m: 0.0,
        }
    }

    #[test]
    fn chat_url_normalizes_openai_compatible_bases() {
        let provider = ModelProvider {
            id: "fixture-provider".into(),
            name: "fixture-provider".into(),
            kind: ProviderKind::OpenaiCompatible,
            classification: Classification::Abliterated,
            locality: Locality::Local,
            model_id: "fixture-local-instruct".into(),
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            context_window: Some(8192),
            api_key_env: None,
            secret_required: false,
            secret_configured: true,
            enabled: true,
            builtin: false,
            harness: None,
            revision: 1,
            created_ms: 1,
            updated_ms: 1,
            input_cost_per_1m: 0.0,
            output_cost_per_1m: 0.0,
        };
        assert_eq!(
            chat_url(&provider).unwrap(),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
    }
}
