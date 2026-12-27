//! Probe OpenAI-compatible, Ollama, and llama.cpp endpoints and import models.
use crate::model::{Error, Result, valid_id};
use crate::model_providers::{
    Classification, Locality, ModelProvider, ProviderDraft, ProviderKind, contains_secret_material,
    valid_env_name, validate_base_url,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

pub const DEFAULT_TIMEOUT_MS: u64 = 1_500;
pub const MAX_TIMEOUT_MS: u64 = 4_000;
const MAX_MODELS: usize = 64;
const MAX_IMPORT: usize = 32;
const ABLITERATED_MARKERS: [&str; 5] = [
    "abliterated",
    "uncensored",
    "heretic",
    "dolphin",
    "lorablated",
];

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverRequest {
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub scan_local: bool,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub models: Vec<ImportModel>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportModel {
    pub model_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub classification: Option<Classification>,
    #[serde(default)]
    pub locality: Option<Locality>,
    #[serde(default)]
    pub runtime: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoverResponse {
    pub workspace_id: String,
    pub timeout_ms: u64,
    pub endpoints: Vec<DiscoveredEndpoint>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredEndpoint {
    pub base_url: String,
    pub runtime: String,
    pub locality: Locality,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub models: Vec<DiscoveredModel>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiscoveredModel {
    pub model_id: String,
    pub runtime: String,
    pub locality: Locality,
    pub classification: Classification,
    pub suggested_provider_id: String,
    pub already_registered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registered_provider_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportResponse {
    pub workspace_id: String,
    pub imported: Vec<ModelProvider>,
    pub skipped: Vec<ImportSkip>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ImportSkip {
    pub model_id: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

impl DiscoverRequest {
    pub fn validate(&self) -> Result<u64> {
        if self
            .base_url
            .as_deref()
            .is_some_and(contains_secret_material)
            || self
                .api_key_env
                .as_deref()
                .is_some_and(contains_secret_material)
        {
            return Err(Error::Invalid(
                "discovery fields must not contain raw secret material".into(),
            ));
        }
        if let Some(env) = &self.api_key_env
            && !valid_env_name(env)
        {
            return Err(Error::Invalid(
                "api_key_env must be an uppercase environment variable name".into(),
            ));
        }
        if self.base_url.is_none() && !self.scan_local {
            return Err(Error::Invalid(
                "provide a base_url or set scan_local to probe common local runtimes".into(),
            ));
        }
        if let Some(url) = &self.base_url {
            validate_discover_url(url)?;
        }
        let timeout_ms = self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        if !(200..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
            return Err(Error::Invalid(format!(
                "timeout_ms must be between 200 and {MAX_TIMEOUT_MS}"
            )));
        }
        Ok(timeout_ms)
    }
}

impl ImportRequest {
    pub fn validate(&self) -> Result<()> {
        if self.models.is_empty() || self.models.len() > MAX_IMPORT {
            return Err(Error::Invalid(format!(
                "import between 1 and {MAX_IMPORT} discovered models"
            )));
        }
        if self
            .base_url
            .as_deref()
            .is_some_and(contains_secret_material)
            || self
                .api_key_env
                .as_deref()
                .is_some_and(contains_secret_material)
        {
            return Err(Error::Invalid(
                "import fields must not contain raw secret material".into(),
            ));
        }
        if let Some(env) = &self.api_key_env
            && !valid_env_name(env)
        {
            return Err(Error::Invalid(
                "api_key_env must be an uppercase environment variable name".into(),
            ));
        }
        if let Some(url) = &self.base_url {
            validate_discover_url(url)?;
        }
        for model in &self.models {
            if contains_secret_material(&model.model_id)
                || model.name.as_deref().is_some_and(contains_secret_material)
                || model
                    .base_url
                    .as_deref()
                    .is_some_and(contains_secret_material)
            {
                return Err(Error::Invalid(
                    "import fields must not contain raw secret material".into(),
                ));
            }
            if model.model_id.trim().is_empty() {
                return Err(Error::Invalid("imported model_id is required".into()));
            }
        }
        Ok(())
    }
}

pub fn classify_model_id(model_id: &str) -> Classification {
    let lowered = model_id.to_ascii_lowercase();
    if ABLITERATED_MARKERS
        .iter()
        .any(|marker| lowered.contains(marker))
    {
        Classification::Abliterated
    } else {
        Classification::Standard
    }
}

pub fn infer_locality(url: &str) -> Locality {
    if loopback_url(url) || docker_local_url(url) {
        Locality::Local
    } else {
        Locality::Cloud
    }
}

fn docker_local_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = rest.split('/').next().unwrap_or("");
    let hostname = host
        .rsplit_once(':')
        .filter(|(name, port)| {
            !name.is_empty() && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map(|(name, _)| name)
        .unwrap_or(host);
    matches!(hostname, "host.docker.internal" | "ollama")
}

pub fn local_defaults() -> Vec<(&'static str, &'static str)> {
    vec![
        ("ollama", "http://127.0.0.1:11434"),
        ("llama.cpp", "http://127.0.0.1:8080"),
        ("lmstudio", "http://127.0.0.1:1234"),
        ("vllm", "http://127.0.0.1:8000"),
    ]
}

pub fn suggested_provider_id(runtime: &str, model_id: &str) -> String {
    let mut slug = String::new();
    for byte in format!("{runtime}-{model_id}").bytes() {
        let next = if byte.is_ascii_alphanumeric() {
            byte as char
        } else {
            '-'
        };
        if next == '-' && slug.ends_with('-') {
            continue;
        }
        slug.push(next);
        if slug.len() == 64 {
            break;
        }
    }
    let slug = slug.trim_matches('-').to_ascii_lowercase();
    if valid_id(&slug) {
        slug
    } else {
        "discovered-model".into()
    }
}

pub fn openai_base_url(origin: &str) -> String {
    let trimmed = origin.trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}/v1")
    }
}

pub fn origin_url(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    trimmed
        .strip_suffix("/v1")
        .unwrap_or(trimmed)
        .trim_end_matches('/')
        .to_owned()
}

fn loopback_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let host = rest.split('/').next().unwrap_or("");
    let hostname = host
        .rsplit_once(':')
        .filter(|(name, port)| {
            !name.is_empty() && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
        })
        .map(|(name, _)| name)
        .unwrap_or(host);
    matches!(hostname, "127.0.0.1" | "localhost" | "[::1]" | "::1")
}

fn validate_discover_url(url: &str) -> Result<()> {
    if contains_secret_material(url) {
        return Err(Error::Invalid(
            "discovery fields must not contain raw secret material".into(),
        ));
    }
    let locality = infer_locality(url);
    validate_base_url(url, locality, ProviderKind::OpenaiCompatible)?;
    if url.starts_with("http://") && locality == Locality::Cloud {
        return Err(Error::Invalid(
            "cloud discovery endpoints must use https".into(),
        ));
    }
    Ok(())
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/model_discover.py")
}

async fn probe_urls(
    urls: &[(String, String)],
    api_key_env: Option<&str>,
    timeout_ms: u64,
) -> Result<BTreeMap<String, ProbeResult>> {
    let payload = json!({
        "timeout_ms": timeout_ms,
        "api_key_env": api_key_env,
        "urls": urls.iter().map(|(id, url)| json!({"id": id, "url": url})).collect::<Vec<_>>(),
    });
    let encoded = serde_json::to_vec(&payload)
        .map_err(|_| Error::Invalid("invalid discovery probe payload".into()))?;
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
    if let Some(name) = api_key_env
        && let Some(value) = std::env::var_os(name)
    {
        command.env(name, value);
    }
    let mut child = command
        .spawn()
        .map_err(|_| Error::Storage("discovery helper is unavailable".into()))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| Error::Storage("discovery helper stdin is unavailable".into()))?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| Error::Storage("discovery helper write failed".into()))?;
    drop(stdin);
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::Storage("discovery helper stdout is unavailable".into()))?;
    let mut output = Vec::new();
    let wait = timeout(Duration::from_millis(timeout_ms + 1_500), async {
        stdout
            .read_to_end(&mut output)
            .await
            .map_err(|_| Error::Storage("discovery helper read failed".into()))?;
        child
            .wait()
            .await
            .map_err(|_| Error::Storage("discovery helper wait failed".into()))
    })
    .await
    .map_err(|_| Error::Invalid("model discovery timed out".into()))??;
    if !wait.success() || output.len() > 256 * 1024 {
        return Err(Error::Invalid("model discovery probe failed".into()));
    }
    let body: Value = serde_json::from_slice(&output)
        .map_err(|_| Error::Invalid("model discovery helper returned invalid JSON".into()))?;
    if body.get("ok") != Some(&Value::Bool(true)) {
        let message = body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("model discovery probe failed");
        return Err(Error::Invalid(message.into()));
    }
    let mut mapped = BTreeMap::new();
    if let Some(results) = body.get("results").and_then(Value::as_array) {
        for item in results {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            mapped.insert(
                id.to_owned(),
                ProbeResult {
                    ok: item.get("ok") == Some(&Value::Bool(true)),
                    body: item.get("body").cloned(),
                },
            );
        }
    }
    Ok(mapped)
}

struct ProbeResult {
    ok: bool,
    body: Option<Value>,
}

fn model_ids_from_openai(body: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(data) = body.get("data").and_then(Value::as_array) {
        for item in data {
            if let Some(id) = item.get("id").and_then(Value::as_str)
                && !id.trim().is_empty()
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

fn model_ids_from_ollama(body: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(models) = body.get("models").and_then(Value::as_array) {
        for item in models {
            let id = item
                .get("name")
                .or_else(|| item.get("model"))
                .and_then(Value::as_str);
            if let Some(id) = id
                && !id.trim().is_empty()
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

fn model_ids_from_llama_props(body: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    for key in ["model", "model_alias", "model_path"] {
        if let Some(value) = body.get(key).and_then(Value::as_str)
            && !value.trim().is_empty()
        {
            let name = value.rsplit(['/', '\\']).next().unwrap_or(value);
            ids.push(name.to_owned());
        }
    }
    if let Some(settings) = body.get("default_generation_settings")
        && let Some(value) = settings.get("model").and_then(Value::as_str)
        && !value.trim().is_empty()
    {
        ids.push(value.to_owned());
    }
    ids
}

fn unique_models(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut unique = Vec::new();
    for id in ids {
        if seen.insert(id.clone()) {
            unique.push(id);
        }
        if unique.len() == MAX_MODELS {
            break;
        }
    }
    unique
}

fn registered_match<'a>(
    providers: &'a [ModelProvider],
    base_url: &str,
    model_id: &str,
) -> Option<&'a ModelProvider> {
    let openai = openai_base_url(base_url);
    let origin = origin_url(base_url);
    providers.iter().find(|provider| {
        provider.model_id == model_id
            && provider.base_url.as_deref().is_some_and(|url| {
                let candidate = url.trim_end_matches('/');
                candidate == openai.trim_end_matches('/')
                    || candidate == origin
                    || openai_base_url(candidate) == openai
            })
    })
}

fn decorate_models(
    ids: Vec<String>,
    runtime: &str,
    locality: Locality,
    base_url: &str,
    providers: &[ModelProvider],
) -> Vec<DiscoveredModel> {
    unique_models(ids)
        .into_iter()
        .map(|model_id| {
            let registered = registered_match(providers, base_url, &model_id);
            DiscoveredModel {
                classification: classify_model_id(&model_id),
                suggested_provider_id: suggested_provider_id(runtime, &model_id),
                already_registered: registered.is_some(),
                registered_provider_id: registered.map(|provider| provider.id.clone()),
                runtime: runtime.to_owned(),
                locality,
                model_id,
            }
        })
        .collect()
}

async fn probe_endpoint(
    base_url: &str,
    api_key_env: Option<&str>,
    timeout_ms: u64,
    providers: &[ModelProvider],
) -> DiscoveredEndpoint {
    let origin = origin_url(base_url);
    let openai = openai_base_url(base_url);
    let locality = infer_locality(base_url);
    let urls = vec![
        ("tags".into(), format!("{origin}/api/tags")),
        ("props".into(), format!("{origin}/props")),
        ("models".into(), format!("{openai}/models")),
    ];
    let probed = match probe_urls(&urls, api_key_env, timeout_ms).await {
        Ok(results) => results,
        Err(error) => {
            return DiscoveredEndpoint {
                base_url: origin,
                runtime: "openai_compat".into(),
                locality,
                ok: false,
                error: Some(error.to_string()),
                models: Vec::new(),
            };
        }
    };
    let tags = probed.get("tags");
    let props = probed.get("props");
    let models = probed.get("models");
    if tags.is_some_and(|result| result.ok) {
        let ids = tags
            .and_then(|result| result.body.as_ref())
            .map(model_ids_from_ollama)
            .unwrap_or_default();
        return DiscoveredEndpoint {
            models: decorate_models(ids, "ollama", locality, &openai, providers),
            base_url: openai,
            runtime: "ollama".into(),
            locality,
            ok: true,
            error: None,
        };
    }
    if props.is_some_and(|result| result.ok) {
        let mut ids = props
            .and_then(|result| result.body.as_ref())
            .map(model_ids_from_llama_props)
            .unwrap_or_default();
        if models.is_some_and(|result| result.ok) {
            ids.extend(
                models
                    .and_then(|result| result.body.as_ref())
                    .map(model_ids_from_openai)
                    .unwrap_or_default(),
            );
        }
        if ids.is_empty() {
            ids.push("local".into());
        }
        return DiscoveredEndpoint {
            models: decorate_models(ids, "llama.cpp", locality, &openai, providers),
            base_url: openai,
            runtime: "llama.cpp".into(),
            locality,
            ok: true,
            error: None,
        };
    }
    if models.is_some_and(|result| result.ok) {
        let ids = models
            .and_then(|result| result.body.as_ref())
            .map(model_ids_from_openai)
            .unwrap_or_default();
        return DiscoveredEndpoint {
            models: decorate_models(ids, "openai_compat", locality, &openai, providers),
            base_url: openai,
            runtime: "openai_compat".into(),
            locality,
            ok: true,
            error: None,
        };
    }
    DiscoveredEndpoint {
        base_url: origin,
        runtime: "openai_compat".into(),
        locality,
        ok: false,
        error: Some("no compatible model listing was returned".into()),
        models: Vec::new(),
    }
}

pub async fn discover(
    request: &DiscoverRequest,
    workspace_id: &str,
    providers: &[ModelProvider],
) -> Result<DiscoverResponse> {
    let timeout_ms = request.validate()?;
    let mut targets = Vec::new();
    if request.scan_local {
        for (_, url) in local_defaults() {
            targets.push(url.to_owned());
        }
        if let Ok(url) = std::env::var("OLLAMA_BASE_URL") {
            let trimmed = url.trim();
            if !trimmed.is_empty() {
                let origin = origin_url(trimmed);
                if !targets.iter().any(|item| origin_url(item) == origin) {
                    targets.push(trimmed.to_owned());
                }
            }
        }
    }
    if let Some(url) = &request.base_url {
        let origin = origin_url(url);
        if !targets.iter().any(|item| origin_url(item) == origin) {
            targets.push(url.clone());
        }
    }
    let mut endpoints = Vec::new();
    for target in targets {
        endpoints.push(
            probe_endpoint(
                &target,
                request.api_key_env.as_deref(),
                timeout_ms,
                providers,
            )
            .await,
        );
    }
    Ok(DiscoverResponse {
        workspace_id: workspace_id.to_owned(),
        timeout_ms,
        endpoints,
    })
}

pub fn import_drafts(
    request: &ImportRequest,
    existing: &[ModelProvider],
) -> Result<(Vec<ProviderDraft>, Vec<ImportSkip>)> {
    request.validate()?;
    let mut drafts = Vec::new();
    let mut skipped = Vec::new();
    let mut used_ids: BTreeSet<String> = existing.iter().map(|item| item.id.clone()).collect();
    for model in &request.models {
        let base = model
            .base_url
            .clone()
            .or_else(|| request.base_url.clone())
            .ok_or_else(|| Error::Invalid("imported models require a base_url".into()))?;
        validate_discover_url(&base)?;
        let openai = openai_base_url(&base);
        if let Some(found) = registered_match(existing, &openai, &model.model_id) {
            skipped.push(ImportSkip {
                model_id: model.model_id.clone(),
                reason: "already registered".into(),
                provider_id: Some(found.id.clone()),
            });
            continue;
        }
        if drafts.iter().any(|draft: &ProviderDraft| {
            draft.model_id == model.model_id && draft.base_url.as_deref() == Some(openai.as_str())
        }) {
            skipped.push(ImportSkip {
                model_id: model.model_id.clone(),
                reason: "duplicate in import batch".into(),
                provider_id: None,
            });
            continue;
        }
        let runtime = model.runtime.as_deref().unwrap_or("openai_compat");
        let locality = model.locality.unwrap_or_else(|| infer_locality(&openai));
        let classification = model
            .classification
            .unwrap_or_else(|| classify_model_id(&model.model_id));
        // A llama.cpp server on this machine is a local runtime. One reached
        // under another name (`host.docker.internal` from inside the shipped
        // container) is called through its OpenAI-compatible address: as a
        // local runtime it was refused for not being on a loopback host, and
        // that refusal dropped every model of the import with it.
        let kind = if runtime == "llama.cpp" && locality == Locality::Local && loopback_url(&openai)
        {
            ProviderKind::LlamaLocal
        } else {
            ProviderKind::OpenaiCompatible
        };
        if kind == ProviderKind::OpenaiCompatible
            && locality == Locality::Cloud
            && request.api_key_env.is_none()
        {
            return Err(Error::Invalid(
                "cloud OpenAI-compatible providers require api_key_env".into(),
            ));
        }
        let base_id = suggested_provider_id(runtime, &model.model_id);
        let mut id = base_id.clone();
        let mut suffix = 2;
        while used_ids.contains(&id) {
            let extra = format!("-{suffix}");
            let keep = 64usize.saturating_sub(extra.len());
            let prefix: String = base_id.chars().take(keep).collect();
            id = format!("{prefix}{extra}");
            suffix += 1;
        }
        used_ids.insert(id.clone());
        let name = model
            .name
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| model.model_id.clone());
        let draft = ProviderDraft {
            id,
            name,
            kind,
            classification,
            locality,
            model_id: model.model_id.clone(),
            base_url: Some(if kind == ProviderKind::LlamaLocal {
                origin_url(&openai)
            } else {
                openai.clone()
            }),
            context_window: None,
            api_key_env: if kind == ProviderKind::LlamaLocal {
                None
            } else {
                request.api_key_env.clone()
            },
            enabled: true,
            harness: None,
            input_cost_per_1m: 0.0,
            output_cost_per_1m: 0.0,
        };
        // One model that cannot be registered is left out with its reason;
        // the others are still imported.
        if let Err(error) = draft.validate() {
            used_ids.remove(&draft.id);
            skipped.push(ImportSkip {
                model_id: model.model_id.clone(),
                reason: error.to_string(),
                provider_id: None,
            });
            continue;
        }
        drafts.push(draft);
    }
    Ok((drafts, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_abliterated_model_ids_and_defaults_to_standard() {
        assert_eq!(
            classify_model_id("llama3.2-abliterated"),
            Classification::Abliterated
        );
        assert_eq!(
            classify_model_id("cognitivecomputations/dolphin-mixtral"),
            Classification::Abliterated
        );
        assert_eq!(classify_model_id("qwen2.5:7b"), Classification::Standard);
    }

    #[test]
    fn infers_loopback_locality_and_openai_bases() {
        assert_eq!(infer_locality("http://127.0.0.1:11434"), Locality::Local);
        assert_eq!(
            infer_locality("https://openrouter.ai/api/v1"),
            Locality::Cloud
        );
        assert_eq!(
            openai_base_url("http://127.0.0.1:11434"),
            "http://127.0.0.1:11434/v1"
        );
        assert_eq!(
            origin_url("http://127.0.0.1:11434/v1"),
            "http://127.0.0.1:11434"
        );
    }

    #[test]
    fn rejects_raw_keys_and_requires_a_target() {
        let raw = DiscoverRequest {
            base_url: Some("http://127.0.0.1:11434".into()),
            scan_local: false,
            api_key_env: Some("sk-secret".into()),
            timeout_ms: None,
            workspace_id: None,
        };
        assert!(raw.validate().is_err());
        let missing = DiscoverRequest {
            base_url: None,
            scan_local: false,
            api_key_env: None,
            timeout_ms: None,
            workspace_id: None,
        };
        assert!(missing.validate().is_err());
    }

    #[test]
    fn a_runtime_under_a_container_host_name_is_imported_with_the_rest() {
        let request: ImportRequest = serde_json::from_value(serde_json::json!({
            "models": [
                {"model_id": "qwen2.5-coder", "runtime": "llama.cpp", "base_url": "http://host.docker.internal:8080"},
                {"model_id": "llama3.2", "runtime": "ollama", "base_url": "http://host.docker.internal:11434"},
                {"model_id": "phi4", "runtime": "llama.cpp", "base_url": "http://127.0.0.1:8080"}
            ]
        }))
        .unwrap();
        let (drafts, skipped) = import_drafts(&request, &[]).unwrap();
        let kinds: Vec<_> = drafts
            .iter()
            .map(|draft| (draft.model_id.as_str(), draft.kind, draft.locality))
            .collect();
        assert_eq!(
            kinds,
            [
                (
                    "qwen2.5-coder",
                    ProviderKind::OpenaiCompatible,
                    Locality::Local
                ),
                ("llama3.2", ProviderKind::OpenaiCompatible, Locality::Local),
                ("phi4", ProviderKind::LlamaLocal, Locality::Local),
            ]
        );
        assert_eq!(
            drafts[0].base_url.as_deref(),
            Some("http://host.docker.internal:8080/v1")
        );
        assert!(skipped.is_empty());
    }
}
