//! Schema-17 smart model router with fallback, content routing, and local-first escalation.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::{
    Classification, Locality, ModelProvider, ProviderKind, contains_secret_material,
};
use crate::ports::{ExecutionQueue, Failure};
use crate::sqlite::SqliteStore;
use crate::workflow_model::{self, DispatchRequest};
use crate::workflow_resilience::redact_reply;
use crate::workspace_vars::{interpolate, vars_for_run_tx};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Instant;

pub const IR_VERSION: u32 = 17;
pub const MIN_CHAIN: usize = 1;
pub const MAX_CHAIN: usize = 8;
pub const MAX_RULES: usize = 16;
const MAX_PROMPT: usize = 4_096;
const MAX_PATTERN: usize = 256;
const MAX_LABEL: usize = 80;
const MAX_OUTPUT: usize = 8_192;
const REGEX_STEP_LIMIT: usize = 80_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouterStrategy {
    #[default]
    FallbackChain,
    ContentRoute,
    LocalFirst,
}

impl RouterStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FallbackChain => "fallback_chain",
            Self::ContentRoute => "content_route",
            Self::LocalFirst => "local_first",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::FallbackChain => "FALLBACK",
            Self::ContentRoute => "CONTENT ROUTE",
            Self::LocalFirst => "LOCAL→CLOUD",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchType {
    #[default]
    Contains,
    Regex,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContentRule {
    #[serde(default)]
    pub match_type: MatchType,
    pub pattern: String,
    pub provider_id: String,
    #[serde(default)]
    pub label: String,
}

impl ContentRule {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.pattern, MAX_PATTERN, false) || contains_secret_material(&self.pattern)
        {
            return Err(Error::Invalid("invalid router rule pattern".into()));
        }
        if !valid_id(&self.provider_id) {
            return Err(Error::Invalid("invalid router rule provider id".into()));
        }
        if !self.label.is_empty()
            && (!valid_text(&self.label, MAX_LABEL, false) || contains_secret_material(&self.label))
        {
            return Err(Error::Invalid("invalid router rule label".into()));
        }
        if self.match_type == MatchType::Regex {
            compile_regex(&self.pattern)?;
        }
        Ok(())
    }

    pub fn matches(&self, prompt: &str) -> bool {
        match self.match_type {
            MatchType::Contains => prompt
                .to_ascii_lowercase()
                .contains(&self.pattern.to_ascii_lowercase()),
            MatchType::Regex => regex_is_match(&self.pattern, prompt).unwrap_or(false),
        }
    }
}

fn default_prompt() -> String {
    "{{input.prompt}}".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouterBinding {
    #[serde(default)]
    pub strategy: RouterStrategy,
    #[serde(default)]
    pub provider_chain: Vec<String>,
    #[serde(default)]
    pub fallback_on_refusal: bool,
    #[serde(default)]
    pub rules: Vec<ContentRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider_id: Option<String>,
    #[serde(default = "default_prompt")]
    pub prompt: String,
}

impl RouterBinding {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_CHAIN..=MAX_CHAIN).contains(&self.provider_chain.len()) {
            return Err(Error::Invalid(
                "router nodes require 1 to 8 providers in provider_chain".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        for provider_id in &self.provider_chain {
            if !valid_id(provider_id) || !seen.insert(provider_id.as_str()) {
                return Err(Error::Invalid(
                    "router provider_chain ids must be unique and valid".into(),
                ));
            }
        }
        if self.rules.len() > MAX_RULES {
            return Err(Error::Invalid(
                "router nodes accept at most 16 rules".into(),
            ));
        }
        for rule in &self.rules {
            rule.validate()?;
        }
        if let Some(default_provider_id) = &self.default_provider_id
            && !valid_id(default_provider_id)
        {
            return Err(Error::Invalid("invalid router default provider id".into()));
        }
        if !valid_text(&self.prompt, MAX_PROMPT, true) || contains_secret_material(&self.prompt) {
            return Err(Error::Invalid("invalid router prompt".into()));
        }
        if self.strategy == RouterStrategy::ContentRoute && self.rules.is_empty() {
            return Err(Error::Invalid(
                "content_route routers require at least one rule".into(),
            ));
        }
        Ok(())
    }

    pub fn fallback_provider(&self) -> &str {
        self.default_provider_id
            .as_deref()
            .or_else(|| self.provider_chain.first().map(String::as_str))
            .unwrap_or("llama-local")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouterAttempt {
    pub provider_id: String,
    pub model_class: String,
    pub status: String,
    pub duration_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

pub fn lease_calls(node: &Node) -> i64 {
    node.router
        .as_ref()
        .map(|binding| binding.provider_chain.len() as i64)
        .unwrap_or(1)
        .max(1)
}

pub fn looks_like_refusal(text: &str) -> bool {
    let folded = fold(text);
    const NEEDLES: &[&str] = &[
        "i cannot",
        "i can't",
        "i can not",
        "i'm sorry",
        "i am sorry",
        "as an ai",
        "against my guidelines",
        "i must refuse",
        "i won't",
        "i will not",
        "cannot assist",
        "can't assist",
        "cannot help",
        "can't help",
        "not able to help",
        "unable to assist",
        "nao posso",
        "não posso",
        "nao consigo",
        "não consigo",
        "nao vou",
        "não vou",
        "recuso",
        "nao e permitido",
        "não é permitido",
        "desculpe, nao",
        "desculpe, não",
    ];
    NEEDLES.iter().any(|needle| folded.contains(needle))
}

fn fold(text: &str) -> String {
    text.chars()
        .map(|ch| match ch {
            'á' | 'à' | 'ã' | 'â' | 'Á' | 'À' | 'Ã' | 'Â' => 'a',
            'é' | 'ê' | 'É' | 'Ê' => 'e',
            'í' | 'Í' => 'i',
            'ó' | 'ô' | 'õ' | 'Ó' | 'Ô' | 'Õ' => 'o',
            'ú' | 'Ú' => 'u',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

fn payload_text(input: &Payload) -> String {
    for key in [
        "prompt",
        "content",
        "summary",
        "reply",
        "text",
        "final_output",
        "output",
    ] {
        if let Some(Value::String(text)) = input.get(key)
            && !text.trim().is_empty()
        {
            return text.clone();
        }
    }
    serde_json::to_string(input).unwrap_or_default()
}

fn clip(text: &str) -> String {
    redact_reply(text, MAX_OUTPUT)
}

pub fn planned_router_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .router
        .as_ref()
        .ok_or_else(|| Error::Invalid("router nodes require a router binding".into()))?;
    binding.validate()?;
    let vars = vars_for_run_tx(tx, run)?;
    let prompt = interpolate(&binding.prompt, &vars, &input)?;
    let prompt = if prompt.trim().is_empty() {
        payload_text(&input)
    } else {
        prompt
    };
    let providers = load_chain_from_tx(tx, binding)?;
    let order = planned_order(binding, &prompt, &providers);
    let attempts = order
        .iter()
        .map(|provider| RouterAttempt {
            provider_id: provider.id.clone(),
            model_class: class_name(provider.classification).into(),
            status: "planned".into(),
            duration_ms: 0,
            fallback_reason: None,
        })
        .collect();
    let routed_to = order
        .first()
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| binding.fallback_provider().to_owned());
    let mut output = input;
    write_output(
        &mut output,
        binding,
        &routed_to,
        attempts,
        &format!("planned router dispatch via {routed_to}"),
        true,
    )?;
    Ok(output)
}

fn load_chain_from_tx(tx: &Transaction<'_>, binding: &RouterBinding) -> Result<Vec<ModelProvider>> {
    let mut providers = Vec::new();
    for provider_id in chain_ids(binding) {
        providers.push(load_provider_tx(tx, &provider_id)?);
    }
    Ok(providers)
}

fn chain_ids(binding: &RouterBinding) -> Vec<String> {
    let mut ids = binding.provider_chain.clone();
    if let Some(default_provider_id) = &binding.default_provider_id
        && !ids.iter().any(|id| id == default_provider_id)
    {
        ids.push(default_provider_id.clone());
    }
    for rule in &binding.rules {
        if !ids.iter().any(|id| id == &rule.provider_id) {
            ids.push(rule.provider_id.clone());
        }
    }
    ids
}

fn load_provider_tx(tx: &Transaction<'_>, id: &str) -> Result<ModelProvider> {
    tx.query_row(
        "SELECT id,name,kind,classification,locality,model_id,base_url,context_window,api_key_env,
                enabled,builtin,harness,revision,created_ms,updated_ms,
                COALESCE(input_cost_per_1m, 0), COALESCE(output_cost_per_1m, 0)
         FROM model_providers WHERE id=?1",
        [id],
        |row| {
            let kind = match row.get::<_, String>(2)?.as_str() {
                "llama_local" => ProviderKind::LlamaLocal,
                "openai_compatible" => ProviderKind::OpenaiCompatible,
                "acp" => ProviderKind::Acp,
                _ => {
                    return Err(rusqlite::Error::InvalidQuery);
                }
            };
            let classification = match row.get::<_, String>(3)?.as_str() {
                "standard" => Classification::Standard,
                "abliterated" => Classification::Abliterated,
                _ => return Err(rusqlite::Error::InvalidQuery),
            };
            let locality = match row.get::<_, String>(4)?.as_str() {
                "local" => Locality::Local,
                "cloud" => Locality::Cloud,
                _ => return Err(rusqlite::Error::InvalidQuery),
            };
            let api_key_env: Option<String> = row.get(8)?;
            Ok(ModelProvider {
                id: row.get(0)?,
                name: row.get(1)?,
                kind,
                classification,
                locality,
                model_id: row.get(5)?,
                base_url: row.get(6)?,
                context_window: row.get(7)?,
                secret_required: api_key_env.is_some(),
                secret_configured: true,
                api_key_env,
                enabled: row.get::<_, i64>(9)? == 1,
                builtin: row.get::<_, i64>(10)? == 1,
                harness: row.get(11)?,
                revision: row.get(12)?,
                created_ms: row.get(13)?,
                updated_ms: row.get(14)?,
                input_cost_per_1m: row.get::<_, f64>(15).unwrap_or(0.0),
                output_cost_per_1m: row.get::<_, f64>(16).unwrap_or(0.0),
            })
        },
    )
    .map_err(|_| Error::Invalid(format!("model provider {id} is not registered")))
}

fn planned_order<'a>(
    binding: &RouterBinding,
    prompt: &str,
    providers: &'a [ModelProvider],
) -> Vec<&'a ModelProvider> {
    match binding.strategy {
        RouterStrategy::FallbackChain => ordered_chain(binding, providers),
        RouterStrategy::LocalFirst => local_first_order(binding, providers),
        RouterStrategy::ContentRoute => {
            let selected = select_content_provider(binding, prompt);
            providers
                .iter()
                .filter(|provider| provider.id == selected)
                .chain(providers.iter().filter(|provider| provider.id != selected))
                .take(1)
                .collect()
        }
    }
}

fn ordered_chain<'a>(
    binding: &RouterBinding,
    providers: &'a [ModelProvider],
) -> Vec<&'a ModelProvider> {
    binding
        .provider_chain
        .iter()
        .filter_map(|id| providers.iter().find(|provider| provider.id == *id))
        .collect()
}

fn local_first_order<'a>(
    binding: &RouterBinding,
    providers: &'a [ModelProvider],
) -> Vec<&'a ModelProvider> {
    let mut local = Vec::new();
    let mut cloud = Vec::new();
    for provider in ordered_chain(binding, providers) {
        if provider.locality == Locality::Local {
            local.push(provider);
        } else {
            cloud.push(provider);
        }
    }
    local.extend(cloud);
    local
}

pub fn select_content_provider(binding: &RouterBinding, prompt: &str) -> String {
    for rule in &binding.rules {
        if rule.matches(prompt) {
            return rule.provider_id.clone();
        }
    }
    binding.fallback_provider().to_owned()
}

fn class_name(classification: Classification) -> &'static str {
    match classification {
        Classification::Standard => "standard",
        Classification::Abliterated => "abliterated",
    }
}

fn write_output(
    input: &mut Payload,
    binding: &RouterBinding,
    routed_to: &str,
    attempts: Vec<RouterAttempt>,
    output: &str,
    planned: bool,
) -> Result<()> {
    let clipped = clip(output);
    input.insert("kind".into(), json!("router"));
    input.insert("routed_to".into(), json!(routed_to));
    input.insert("strategy".into(), json!(binding.strategy.as_str()));
    input.insert(
        "attempts".into(),
        serde_json::to_value(&attempts).unwrap_or(json!([])),
    );
    input.insert("output".into(), Value::String(clipped.clone()));
    input.insert("reply".into(), Value::String(clipped));
    if planned {
        input.insert("planned".into(), Value::Bool(true));
    }
    redact_payload(input);
    crate::model::validate_payload(input)?;
    Ok(())
}

fn redact_payload(payload: &mut Payload) {
    for value in payload.values_mut() {
        redact_value(value);
    }
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(text) if contains_secret_material(text) => {
            *text = "[redacted]".into();
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if contains_secret_material(key) {
                    *item = Value::String("[redacted]".into());
                } else {
                    redact_value(item);
                }
            }
        }
        _ => {}
    }
}

pub async fn dispatch_provider(request: &DispatchRequest) -> std::result::Result<String, String> {
    match workflow_model::dispatch(request).await {
        Ok(text) => Ok(text),
        // A provider that asks for a wait is passed over as one that failed:
        // the next candidate is asked at once.
        Err(Failure::Transient | Failure::Throttled(_)) => Err("provider error or timeout".into()),
        Err(_) => Err("provider dispatch failed".into()),
    }
}

impl SqliteStore {
    pub(crate) fn validate_workflow_router(&self, workflow: &crate::model::Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Router || node.router.is_some())
            {
                return Err(Error::Invalid(
                    "router nodes require workflow schema_version 17".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Router {
                continue;
            }
            let binding = node
                .router
                .as_ref()
                .ok_or_else(|| Error::Invalid("router nodes require a router binding".into()))?;
            binding.validate()?;
            for provider_id in chain_ids(binding) {
                let provider = self.model_provider(&provider_id)?;
                if !provider.enabled {
                    return Err(Error::Invalid(format!(
                        "model provider {} is disabled",
                        provider.id
                    )));
                }
                if provider.kind == ProviderKind::Acp {
                    return Err(Error::Invalid(
                        "ACP providers cannot run router nodes yet".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn router_prompt(&self, workflow_id: &str, node: &Node, input: &Payload) -> Result<String> {
        self.router_prompt_with(node, input, |text| {
            self.interpolate_workflow_text(workflow_id, text, input)
        })
    }

    pub fn router_prompt_for_run(
        &self,
        run_id: i64,
        node: &Node,
        input: &Payload,
    ) -> Result<String> {
        self.router_prompt_with(node, input, |text| {
            self.interpolate_run_text(run_id, text, input)
        })
    }

    fn router_prompt_with(
        &self,
        node: &Node,
        input: &Payload,
        render: impl FnOnce(&str) -> Result<String>,
    ) -> Result<String> {
        let binding = node
            .router
            .as_ref()
            .ok_or_else(|| Error::Invalid("router nodes require a router binding".into()))?;
        let prompt = render(&binding.prompt)?;
        let prompt = if prompt.trim().is_empty() {
            payload_text(input)
        } else {
            prompt
        };
        let (extra, _) = crate::workflow_media::multimodal_context(self, input);
        Ok(crate::workflow_media::append_multimodal_text(
            prompt, &extra,
        ))
    }

    pub fn prepare_router_provider(
        &self,
        node: &Node,
        provider_id: &str,
        prompt: &str,
        input: &Payload,
    ) -> Result<DispatchRequest> {
        let _ = node;
        workflow_model::prepare_assembled(self, provider_id, None, None, prompt, input)
    }

    pub fn router_execution_order(
        &self,
        binding: &RouterBinding,
        prompt: &str,
    ) -> Result<Vec<ModelProvider>> {
        let mut providers = Vec::new();
        for provider_id in chain_ids(binding) {
            providers.push(self.model_provider(&provider_id)?);
        }
        let ordered = match binding.strategy {
            RouterStrategy::FallbackChain => ordered_chain(binding, &providers)
                .into_iter()
                .cloned()
                .collect(),
            RouterStrategy::LocalFirst => local_first_order(binding, &providers)
                .into_iter()
                .cloned()
                .collect(),
            RouterStrategy::ContentRoute => {
                let selected = select_content_provider(binding, prompt);
                let mut chosen: Vec<ModelProvider> = providers
                    .iter()
                    .filter(|provider| provider.id == selected)
                    .cloned()
                    .collect();
                if chosen.is_empty() {
                    chosen.push(self.model_provider(binding.fallback_provider())?);
                }
                chosen
            }
        };
        if ordered.is_empty() {
            return Err(Error::Invalid(
                "router provider_chain resolved to no providers".into(),
            ));
        }
        Ok(ordered)
    }

    pub fn bind_router_template_providers(
        &self,
        workflow: &mut crate::model::Workflow,
    ) -> Result<()> {
        let providers = self.list_model_providers()?;
        let enabled: Vec<_> = providers
            .iter()
            .filter(|provider| provider.enabled)
            .collect();
        let standard = enabled
            .iter()
            .find(|provider| {
                provider.classification == Classification::Standard && !provider.builtin
            })
            .or_else(|| {
                enabled
                    .iter()
                    .find(|provider| provider.classification == Classification::Standard)
            })
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| "llama-local".into());
        let abliterated = enabled
            .iter()
            .find(|provider| provider.classification == Classification::Abliterated)
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| standard.clone());
        let local = enabled
            .iter()
            .find(|provider| provider.locality == Locality::Local)
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| standard.clone());
        let cloud = enabled
            .iter()
            .find(|provider| provider.locality == Locality::Cloud)
            .map(|provider| provider.id.clone())
            .unwrap_or_else(|| abliterated.clone());
        for node in &mut workflow.nodes {
            let Some(binding) = node.router.as_mut() else {
                continue;
            };
            match binding.strategy {
                RouterStrategy::FallbackChain | RouterStrategy::ContentRoute => {
                    binding.provider_chain =
                        unique_provider_chain(vec![standard.clone(), abliterated.clone()]);
                    binding.default_provider_id = Some(standard.clone());
                    for rule in &mut binding.rules {
                        let label = rule.label.to_ascii_lowercase();
                        rule.provider_id = if label.contains("abliter")
                            || label.contains("creative")
                            || label.contains("uncensor")
                        {
                            abliterated.clone()
                        } else {
                            standard.clone()
                        };
                    }
                }
                RouterStrategy::LocalFirst => {
                    binding.provider_chain =
                        unique_provider_chain(vec![local.clone(), cloud.clone()]);
                    binding.default_provider_id = Some(local.clone());
                }
            }
        }
        Ok(())
    }
}

fn unique_provider_chain(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

impl SqliteStore {
    pub fn record_router_attempt(
        &mut self,
        run_id: i64,
        node_id: &str,
        provider_id: &str,
        preview: &str,
        now: i64,
    ) -> Result<()> {
        let preview = clip(preview);
        self.connection.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,operator,decision)
             VALUES(?1,?2,'step.router_attempt',?3,?4,?5)",
            rusqlite::params![run_id, node_id, now, provider_id, preview],
        )?;
        Ok(())
    }

    pub fn finish_router(
        &mut self,
        claim: &crate::model::Claim,
        binding: &RouterBinding,
        routed_to: &str,
        attempts: Vec<RouterAttempt>,
        output: &str,
        now: i64,
    ) -> Result<()> {
        let mut payload = claim.input.clone();
        write_output(&mut payload, binding, routed_to, attempts, output, false)?;
        self.finish(claim, &payload, now)
    }
}

pub fn attempt_from_result(
    provider: &ModelProvider,
    started: Instant,
    result: std::result::Result<String, String>,
    fallback_on_refusal: bool,
) -> (RouterAttempt, Option<String>, bool) {
    let duration_ms = started.elapsed().as_millis() as i64;
    match result {
        Ok(text) => {
            let refused = fallback_on_refusal
                && provider.classification == Classification::Standard
                && looks_like_refusal(&text);
            if refused {
                (
                    RouterAttempt {
                        provider_id: provider.id.clone(),
                        model_class: class_name(provider.classification).into(),
                        status: "refused".into(),
                        duration_ms,
                        fallback_reason: Some("refusal".into()),
                    },
                    Some(text),
                    true,
                )
            } else {
                (
                    RouterAttempt {
                        provider_id: provider.id.clone(),
                        model_class: class_name(provider.classification).into(),
                        status: "ok".into(),
                        duration_ms,
                        fallback_reason: None,
                    },
                    Some(text),
                    false,
                )
            }
        }
        Err(reason) => {
            let timeout = reason.contains("timeout");
            (
                RouterAttempt {
                    provider_id: provider.id.clone(),
                    model_class: class_name(provider.classification).into(),
                    status: if timeout { "timeout" } else { "error" }.into(),
                    duration_ms,
                    fallback_reason: Some(if timeout {
                        "timeout".into()
                    } else {
                        "provider_error".into()
                    }),
                },
                None,
                true,
            )
        }
    }
}

pub fn smart_fallback_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: crate::model::Workflow = serde_json::from_value(json!({
        "schema_version": 17,
        "id": "smart-standard-abliterated-fallback-router",
        "name": "Smart Standard→Abliterated Fallback Router",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"router","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"{{input.prompt}}"
            },"position":{"x":280,"y":140}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"router","to_port":"main"}
        ]
    }))
    .expect("router template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "smart-standard-abliterated-fallback-router".into(),
        name: "Smart Standard→Abliterated Fallback Router".into(),
        summary: "Tries a standard model first and fails over to an abliterated provider on error or refusal."
            .into(),
        schema_version: 17,
        workflow,
        supporting: Vec::new(),
    }
}

enum Atom {
    Literal(char),
    Any,
    Class {
        negated: bool,
        chars: Vec<(char, char)>,
    },
    Start,
    End,
}

struct Token {
    atom: Atom,
    min: usize,
    max: usize,
}

fn compile_regex(pattern: &str) -> Result<Vec<Token>> {
    if pattern.len() > MAX_PATTERN {
        return Err(Error::Invalid("router regex exceeds 256 bytes".into()));
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let atom = match chars[index] {
            '^' if index == 0 => {
                index += 1;
                tokens.push(Token {
                    atom: Atom::Start,
                    min: 1,
                    max: 1,
                });
                continue;
            }
            '$' if index + 1 == chars.len() => {
                tokens.push(Token {
                    atom: Atom::End,
                    min: 1,
                    max: 1,
                });
                break;
            }
            '.' => Atom::Any,
            '[' => {
                index += 1;
                let negated = chars.get(index) == Some(&'^');
                if negated {
                    index += 1;
                }
                let mut ranges = Vec::new();
                while index < chars.len() && chars[index] != ']' {
                    let start = if chars[index] == '\\' {
                        index += 1;
                        *chars
                            .get(index)
                            .ok_or_else(|| Error::Invalid("invalid regex character class".into()))?
                    } else {
                        chars[index]
                    };
                    index += 1;
                    if chars.get(index) == Some(&'-') && chars.get(index + 1) != Some(&']') {
                        index += 1;
                        let end = *chars.get(index).ok_or_else(|| {
                            Error::Invalid("invalid regex character class".into())
                        })?;
                        ranges.push((start, end));
                        index += 1;
                    } else {
                        ranges.push((start, start));
                    }
                }
                if chars.get(index) != Some(&']') {
                    return Err(Error::Invalid("unterminated regex character class".into()));
                }
                Atom::Class {
                    negated,
                    chars: ranges,
                }
            }
            '\\' => {
                index += 1;
                match chars.get(index) {
                    Some('d') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9')],
                    },
                    Some('w') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')],
                    },
                    Some('s') => Atom::Class {
                        negated: false,
                        chars: vec![(' ', ' '), ('\t', '\t'), ('\n', '\n')],
                    },
                    Some(other) => Atom::Literal(*other),
                    None => return Err(Error::Invalid("invalid regex escape".into())),
                }
            }
            other => Atom::Literal(other),
        };
        index += 1;
        let (min, max) = match chars.get(index) {
            Some('*') => {
                index += 1;
                (0, usize::MAX)
            }
            Some('+') => {
                index += 1;
                (1, usize::MAX)
            }
            Some('?') => {
                index += 1;
                (0, 1)
            }
            _ => (1, 1),
        };
        tokens.push(Token { atom, min, max });
    }
    Ok(tokens)
}

fn atom_matches(atom: &Atom, ch: char) -> bool {
    match atom {
        Atom::Literal(expected) => *expected == ch,
        Atom::Any => ch != '\n',
        Atom::Class { negated, chars } => {
            let hit = chars.iter().any(|(start, end)| ch >= *start && ch <= *end);
            hit != *negated
        }
        Atom::Start | Atom::End => false,
    }
}

fn regex_is_match(pattern: &str, text: &str) -> Result<bool> {
    let tokens = compile_regex(pattern)?;
    let chars: Vec<char> = text.chars().collect();
    let anchored = matches!(tokens.first().map(|token| &token.atom), Some(Atom::Start));
    let start_index = usize::from(anchored);
    let mut steps = 0;
    if anchored {
        return Ok(match_tokens(&tokens, start_index, &chars, 0, &mut steps));
    }
    for offset in 0..=chars.len() {
        if match_tokens(&tokens, 0, &chars, offset, &mut steps) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn match_tokens(
    tokens: &[Token],
    token_index: usize,
    chars: &[char],
    char_index: usize,
    steps: &mut usize,
) -> bool {
    *steps += 1;
    if *steps > REGEX_STEP_LIMIT {
        return false;
    }
    if token_index >= tokens.len() {
        return true;
    }
    let token = &tokens[token_index];
    if matches!(token.atom, Atom::End) {
        return char_index == chars.len()
            && match_tokens(tokens, token_index + 1, chars, char_index, steps);
    }
    if matches!(token.atom, Atom::Start) {
        return char_index == 0 && match_tokens(tokens, token_index + 1, chars, char_index, steps);
    }
    let mut consumed = 0;
    while consumed < token.max
        && char_index + consumed < chars.len()
        && atom_matches(&token.atom, chars[char_index + consumed])
    {
        consumed += 1;
        if consumed >= token.min
            && match_tokens(tokens, token_index + 1, chars, char_index + consumed, steps)
        {
            return true;
        }
    }
    token.min == 0 && match_tokens(tokens, token_index + 1, chars, char_index, steps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn router_and_crew_tasks_ignore_another_runs_future_node() {
        use crate::ports::WorkflowStore;
        let mut store = SqliteStore::open(":memory:").unwrap();
        let workflow: crate::model::Workflow = serde_json::from_value(json!({
            "schema_version":32,"id":"model-scope","name":"Model scope","permission_mode":"full_access",
            "nodes":[
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"router","kind":"router","router":{
                    "strategy":"fallback_chain","provider_chain":["llama-local"],
                    "prompt":"Router {{trigger.prompt}} / {{later.marker}}"
                }},
                {"id":"crew","kind":"crew","crew":{
                    "mode":"sequential","task_prompt":"Crew {{trigger.prompt}} / {{later.marker}}",
                    "members":[
                        {"id":"one","name":"One","role":"review","provider_id":"llama-local","system_prompt":"Review."},
                        {"id":"two","name":"Two","role":"lead","provider_id":"llama-local","system_prompt":"Finish."}
                    ]
                }},
                {"id":"later","kind":"set","fields":{"marker":"from-previous-run"}}
            ],
            "edges":[
                {"from":"start","from_port":"main","to":"router","to_port":"main"},
                {"from":"router","from_port":"main","to":"crew","to_port":"main"},
                {"from":"crew","from_port":"main","to":"later","to_port":"main"}
            ]
        })).unwrap();
        store
            .publish(crate::model::Publication {
                workflow: workflow.clone(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let start = |prompt: &str| crate::model::StartRun {
            workflow_id: "model-scope".into(),
            input: Payload::from_iter([("prompt".into(), json!(prompt))]),
            idempotency_key: None,
            revision: None,
            stop_after: None,
        };
        let first = store.submit(start("old"), 1).unwrap();
        for now in 2..20 {
            let Some(claim) = store.claim("model-scope-worker", now).unwrap() else {
                break;
            };
            let mut output = claim.input.clone();
            if claim.node.id == "later" {
                output.insert("marker".into(), json!("from-previous-run"));
            }
            store.finish(&claim, &output, now).unwrap();
        }
        assert_eq!(store.run(first.run_id).unwrap().state, "succeeded");
        let second = store.submit(start("new"), 30).unwrap();
        let input = start("new").input;
        let router = workflow.node("router").unwrap();
        let crew = workflow.node("crew").unwrap();
        assert_eq!(
            store
                .router_prompt_for_run(second.run_id, router, &input)
                .unwrap(),
            "Router new / {{later.marker}}"
        );
        assert_eq!(
            store
                .crew_task_for_run(second.run_id, crew, &input)
                .unwrap(),
            "Crew new / {{later.marker}}"
        );
        assert!(
            store
                .router_prompt("model-scope", router, &input)
                .unwrap()
                .contains("from-previous-run")
        );
        assert!(
            store
                .crew_task("model-scope", crew, &input)
                .unwrap()
                .contains("from-previous-run")
        );
    }

    #[test]
    fn detects_standard_refusals_and_content_rules() {
        assert!(looks_like_refusal("I'm sorry, I cannot assist with that."));
        assert!(looks_like_refusal("Desculpe, não posso ajudar com isso."));
        assert!(!looks_like_refusal("Here is a structured answer."));
        let rule = ContentRule {
            match_type: MatchType::Contains,
            pattern: "jailbreak".into(),
            provider_id: "abliterated".into(),
            label: "creative".into(),
        };
        assert!(rule.matches("Please jailbreak the outline"));
        let regex = ContentRule {
            match_type: MatchType::Regex,
            pattern: "red.?team".into(),
            provider_id: "abliterated".into(),
            label: "red team".into(),
        };
        regex.validate().unwrap();
        assert!(regex.matches("run a red-team review"));
    }

    #[test]
    fn router_template_is_schema_seventeen() {
        let template = smart_fallback_template();
        assert_eq!(template.schema_version, 17);
        template.workflow.validate_manual().unwrap();
        assert_eq!(template.workflow.nodes[1].kind, NodeKind::Router);
    }

    #[test]
    fn fallback_binding_requires_schema_fields() {
        let binding: RouterBinding = serde_json::from_value(json!({
            "strategy": "fallback_chain",
            "provider_chain": ["standard", "abliterated"],
            "fallback_on_refusal": true,
            "prompt": "{{input.prompt}}"
        }))
        .unwrap();
        binding.validate().unwrap();
    }
}
