//! Schema-25 visual `web_extract` nodes for SSRF-safe HTML reading and scraping.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workspace_knowledge::DocumentDraft;
use crate::workspace_vars::interpolate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

pub const IR_VERSION: u32 = 25;
const DEFAULT_MAX_CHARS: u32 = 12_000;
const MAX_CHARS_CAP: u32 = 48_000;
const DEFAULT_TIMEOUT_S: u32 = 12;
const MAX_TIMEOUT_S: u32 = 30;
const MAX_URL: usize = 2_048;
const MAX_HTML: usize = 65_536;
const MAX_SELECTOR: usize = 80;
const MAX_COLLECTION: usize = 32;
/// What the helper may answer: two texts of up to 48,000 characters and the
/// lists. It used to be 64 KiB, less than the default size of a page that is
/// not in ASCII, so such a page failed its step.
const MAX_REPLY_BYTES: usize = 1_048_576;
/// The longest link label, link address or heading handed on.
const MAX_LABEL_CHARS: usize = 300;
const MAX_HREF_CHARS: usize = 2_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractMode {
    #[default]
    Markdown,
    Text,
    Links,
    Metadata,
    Feed,
}

impl ExtractMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Text => "text",
            Self::Links => "links",
            Self::Metadata => "metadata",
            Self::Feed => "feed",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Markdown => "MD",
            Self::Text => "TEXT",
            Self::Links => "LINKS",
            Self::Metadata => "META",
            Self::Feed => "FEED",
        }
    }
}

fn default_mode() -> ExtractMode {
    ExtractMode::Markdown
}

fn default_max_chars() -> u32 {
    DEFAULT_MAX_CHARS
}

fn default_timeout() -> u32 {
    DEFAULT_TIMEOUT_S
}

fn default_collection() -> String {
    "web-research".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebExtractBinding {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_input: Option<String>,
    #[serde(default = "default_mode")]
    pub mode: ExtractMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(default = "default_max_chars")]
    pub max_chars: u32,
    #[serde(default = "default_timeout")]
    pub timeout_s: u32,
    #[serde(default)]
    pub auto_ingest_knowledge: bool,
    #[serde(default = "default_collection")]
    pub knowledge_collection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_profile_id: Option<String>,
}

impl Default for WebExtractBinding {
    fn default() -> Self {
        Self {
            url: String::new(),
            html_input: None,
            mode: ExtractMode::Markdown,
            selector: None,
            max_chars: DEFAULT_MAX_CHARS,
            timeout_s: DEFAULT_TIMEOUT_S,
            auto_ingest_knowledge: false,
            knowledge_collection: default_collection(),
            credential_profile_id: None,
        }
    }
}

impl WebExtractBinding {
    pub fn validate(&self) -> Result<()> {
        if self.url.len() > MAX_URL || contains_secret_material(&self.url) {
            return Err(Error::Invalid(
                "web_extract url is too large or contains secret material".into(),
            ));
        }
        if crate::workflow_http::url_holds_credentials(&self.url) {
            return Err(Error::Invalid(
                "web_extract url must not include credentials; use a credential profile".into(),
            ));
        }
        if let Some(html) = &self.html_input
            && (html.len() > MAX_HTML || contains_secret_material(html))
        {
            return Err(Error::Invalid(
                "web_extract html_input is too large or contains secret material".into(),
            ));
        }
        if let Some(selector) = &self.selector
            && !selector.trim().is_empty()
            && (!valid_text(selector, MAX_SELECTOR, false) || contains_secret_material(selector))
        {
            return Err(Error::Invalid("invalid web_extract selector".into()));
        }
        if self.mode == ExtractMode::Feed
            && self
                .selector
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        {
            return Err(Error::Invalid(
                "feed mode does not take a CSS selector".into(),
            ));
        }
        if !(1..=MAX_CHARS_CAP).contains(&self.max_chars) {
            return Err(Error::Invalid(
                "web_extract max_chars must be from 1 to 48000".into(),
            ));
        }
        if !(1..=MAX_TIMEOUT_S).contains(&self.timeout_s) {
            return Err(Error::Invalid(
                "web_extract timeout_s must be from 1 to 30".into(),
            ));
        }
        if !valid_collection(&self.knowledge_collection) {
            return Err(Error::Invalid(
                "knowledge_collection must be 1 to 32 letters, digits, hyphen, or underscore"
                    .into(),
            ));
        }
        crate::credential_profiles::validate_optional_profile_id(
            self.credential_profile_id.as_deref(),
        )?;
        Ok(())
    }

    pub fn has_source(&self) -> bool {
        !self.url.trim().is_empty()
            || self
                .html_input
                .as_deref()
                .is_some_and(|html| !html.trim().is_empty())
    }
}

fn valid_collection(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_COLLECTION
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebExtractTestRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub html_input: Option<String>,
    #[serde(default)]
    pub mode: ExtractMode,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default = "default_max_chars")]
    pub max_chars: u32,
    #[serde(default = "default_timeout")]
    pub timeout_s: u32,
    #[serde(default)]
    pub auto_ingest_knowledge: bool,
    #[serde(default = "default_collection")]
    pub knowledge_collection: String,
    #[serde(default)]
    pub input: Option<Payload>,
    #[serde(default)]
    pub credential_profile_id: Option<String>,
}

impl WebExtractTestRequest {
    fn binding(&self) -> WebExtractBinding {
        WebExtractBinding {
            url: self.url.clone(),
            html_input: self.html_input.clone(),
            mode: self.mode,
            selector: self.selector.clone(),
            max_chars: self.max_chars,
            timeout_s: self.timeout_s,
            auto_ingest_knowledge: self.auto_ingest_knowledge,
            knowledge_collection: self.knowledge_collection.clone(),
            credential_profile_id: self.credential_profile_id.clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PreparedExtract {
    pub url: String,
    pub html_input: Option<String>,
    pub mode: ExtractMode,
    pub selector: Option<String>,
    pub max_chars: u32,
    pub timeout_s: u32,
    pub auto_ingest_knowledge: bool,
    pub knowledge_collection: String,
    pub credential_auth: Option<crate::credential_profiles::CredentialAuthSpec>,
}

pub fn resolve_binding(
    binding: &WebExtractBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<PreparedExtract> {
    binding.validate()?;
    let url = if binding.url.trim().is_empty() {
        String::new()
    } else {
        interpolate(&binding.url, vars, input)?
    };
    let html_input = match &binding.html_input {
        Some(html) if !html.trim().is_empty() => Some(interpolate(html, vars, input)?),
        _ => None,
    };
    if url.trim().is_empty() && html_input.is_none() {
        return Err(Error::Invalid(
            "web_extract requires url or html_input".into(),
        ));
    }
    if contains_secret_material(&url) {
        return Err(Error::Invalid(
            "resolved web_extract url cannot include secret material".into(),
        ));
    }
    if html_input.is_none() {
        enforce_url_policy(&url)?;
    }
    Ok(PreparedExtract {
        url,
        html_input,
        mode: binding.mode,
        selector: binding
            .selector
            .as_ref()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        max_chars: binding.max_chars,
        timeout_s: binding.timeout_s.min(MAX_TIMEOUT_S),
        auto_ingest_knowledge: binding.auto_ingest_knowledge,
        knowledge_collection: binding.knowledge_collection.clone(),
        credential_auth: None,
    })
}

pub fn allow_local_web_extract() -> bool {
    matches!(
        std::env::var("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT")
            .unwrap_or_default()
            .trim(),
        "1" | "true" | "yes"
    )
}

pub fn enforce_url_policy(url: &str) -> Result<()> {
    let lowered = url.trim().to_ascii_lowercase();
    if lowered.starts_with("file:") {
        return Err(Error::Invalid("web_extract blocks file:// urls".into()));
    }
    crate::workflow_http::enforce_host_policy(url, allow_local_web_extract())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/web_extract.py")
}

pub async fn dispatch(prepared: &PreparedExtract) -> std::result::Result<Value, Failure> {
    let payload = json!({
        "url": prepared.url,
        "html_input": prepared.html_input,
        "mode": prepared.mode.as_str(),
        "selector": prepared.selector,
        "max_chars": prepared.max_chars,
        "timeout_s": prepared.timeout_s,
        "credential_auth": prepared.credential_auth,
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
    if allow_local_web_extract() {
        command.env("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", "1");
    }
    if let Some(auth) = &prepared.credential_auth {
        crate::oauth_connections::refresh_for_env(&auth.env_var_name).await;
        if let Some(value) = crate::oauth_connections::secret_value(&auth.env_var_name) {
            command.env(&auth.env_var_name, value);
        }
        if let Some(name) = &auth.secondary_env_var_name
            && let Some(value) = std::env::var_os(name)
        {
            command.env(name, value);
        }
    }
    let mut child = command.spawn().map_err(|_| Failure::Transient)?;
    let mut stdin = child.stdin.take().ok_or(Failure::Transient)?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| Failure::Transient)?;
    drop(stdin);
    let mut stdout = child.stdout.take().ok_or(Failure::Transient)?;
    let mut output = Vec::new();
    let wait = Duration::from_secs(u64::from(prepared.timeout_s).saturating_add(2));
    let status = timeout(wait, async {
        (&mut stdout)
            .take(MAX_REPLY_BYTES as u64 + 1)
            .read_to_end(&mut output)
            .await
            .map_err(|_| Failure::Transient)?;
        child.wait().await.map_err(|_| Failure::Transient)
    })
    .await
    .map_err(|_| Failure::Transient)??;
    if output.len() > MAX_REPLY_BYTES {
        return Err(Failure::InvalidOutput);
    }
    let body: Value = serde_json::from_slice(&output).map_err(|_| Failure::InvalidOutput)?;
    if !status.success() || body.get("ok_helper") != Some(&Value::Bool(true)) {
        return Err(Failure::InvalidOutput);
    }
    Ok(body)
}

fn clipped(value: Option<&Value>, most: usize) -> Value {
    json!(
        value
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(most)
            .collect::<String>()
    )
}

/// A page's links with a bounded label and address each: one `data:` address
/// or one link around a whole article used to take the output's whole room.
fn bounded_links(extracted: &Value) -> Value {
    let links = extracted.get("links").and_then(Value::as_array);
    Value::Array(
        links
            .into_iter()
            .flatten()
            .filter(|link| {
                link.get("href")
                    .and_then(Value::as_str)
                    .is_some_and(|href| href.chars().count() <= MAX_HREF_CHARS)
            })
            .map(|link| {
                json!({
                    "text": clipped(link.get("text"), MAX_LABEL_CHARS),
                    "href": link.get("href").cloned().unwrap_or(Value::Null),
                })
            })
            .collect(),
    )
}

fn bounded_headings(extracted: &Value) -> Value {
    let headings = extracted.get("headings").and_then(Value::as_array);
    Value::Array(
        headings
            .into_iter()
            .flatten()
            .map(|heading| match heading {
                Value::String(_) => clipped(Some(heading), MAX_LABEL_CHARS),
                Value::Object(fields) => {
                    let mut fields = fields.clone();
                    if let Some(text) = fields.get("text").cloned() {
                        fields.insert("text".into(), clipped(Some(&text), MAX_LABEL_CHARS));
                    }
                    Value::Object(fields)
                }
                other => other.clone(),
            })
            .collect(),
    )
}

pub fn apply_extract(
    store: &mut SqliteStore,
    prepared: &PreparedExtract,
    extracted: &Value,
    input: &Payload,
    workspace_id: &str,
    planned: bool,
    now: i64,
) -> Result<Payload> {
    let title = extracted
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let markdown = extracted
        .get("markdown")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let mut ingested = Value::Null;
    if prepared.auto_ingest_knowledge && !planned {
        let mut safe_title = if title.trim().is_empty() {
            "Web extract".into()
        } else {
            title.chars().take(160).collect::<String>()
        };
        if contains_secret_material(&safe_title) {
            safe_title = "Web extract".into();
        }
        let content = if markdown.trim().is_empty() {
            extracted
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("Empty web extract")
                .to_owned()
        } else {
            markdown.clone()
        };
        let document = store.ingest_knowledge_document(
            DocumentDraft {
                id: None,
                workspace_id: Some(workspace_id.to_owned()),
                title: safe_title,
                content,
                tags: vec!["web-extract".into(), prepared.knowledge_collection.clone()],
                source_type: Some("workflow".into()),
            },
            now,
        )?;
        ingested = Value::String(document.id);
    }
    let mut output = input.clone();
    output.insert("ok".into(), json!(true));
    output.insert("kind".into(), json!("web_extract"));
    output.insert(
        "url".into(),
        extracted
            .get("url")
            .cloned()
            .unwrap_or_else(|| json!(prepared.url)),
    );
    output.insert("title".into(), json!(title));
    output.insert(
        "description".into(),
        extracted
            .get("description")
            .cloned()
            .unwrap_or_else(|| json!("")),
    );
    output.insert("markdown".into(), json!(markdown));
    output.insert(
        "text".into(),
        extracted.get("text").cloned().unwrap_or_else(|| json!("")),
    );
    output.insert("headings".into(), bounded_headings(extracted));
    output.insert("links".into(), bounded_links(extracted));
    output.insert(
        "link_count".into(),
        extracted
            .get("link_count")
            .cloned()
            .unwrap_or_else(|| json!(0)),
    );
    output.insert(
        "char_count".into(),
        extracted
            .get("char_count")
            .cloned()
            .unwrap_or_else(|| json!(0)),
    );
    output.insert("mode".into(), json!(prepared.mode.as_str()));
    output.insert("ingested_doc_id".into(), ingested);
    if prepared.mode == ExtractMode::Feed {
        output.insert(
            "feed_entries".into(),
            extracted
                .get("feed_entries")
                .cloned()
                .unwrap_or_else(|| json!([])),
        );
    }
    // The page is cut to what a step may hand on, the form that was not asked
    // for first. It used to fail the step: at the default size for a page not
    // in ASCII, and for any long page from 33,000 characters up.
    let order: &[&str] = match prepared.mode {
        ExtractMode::Text => &["markdown", "text", "links", "headings"],
        ExtractMode::Feed => &["text", "markdown", "links", "feed_entries"],
        _ => &["text", "markdown", "links", "headings"],
    };
    crate::model::fit_payload(&mut output, order);
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn planned_web_extract_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let _ = (tx, run);
    let binding = node
        .web_extract
        .as_ref()
        .ok_or_else(|| Error::Invalid("web_extract nodes require a binding".into()))?;
    binding.validate()?;
    let mut output = input;
    output.insert("kind".into(), json!("web_extract"));
    output.insert("mode".into(), json!(binding.mode.as_str()));
    output.insert("url".into(), json!(binding.url));
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), json!(node.id));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_web_extract(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::WebExtract || node.web_extract.is_some())
            {
                return Err(Error::Invalid(
                    "web_extract nodes require workflow schema_version 25".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::WebExtract {
                continue;
            }
            let binding = node
                .web_extract
                .as_ref()
                .ok_or_else(|| Error::Invalid("web_extract nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn prepare_web_extract(
        &self,
        workflow_id: &str,
        node: &Node,
        input: &Payload,
    ) -> Result<PreparedExtract> {
        let scoped = self.scoped_input_for_workflow(workflow_id, input);
        self.prepare_web_extract_scoped(workflow_id, node, &scoped)
    }

    pub fn prepare_web_extract_for_run(
        &self,
        run_id: i64,
        node: &Node,
        input: &Payload,
    ) -> Result<PreparedExtract> {
        let view = ExecutionQueue::run(self, run_id)?;
        let scoped = self.scoped_input_for_run(run_id, input);
        self.prepare_web_extract_scoped(&view.workflow_id, node, &scoped)
    }

    fn prepare_web_extract_scoped(
        &self,
        workflow_id: &str,
        node: &Node,
        scoped: &Payload,
    ) -> Result<PreparedExtract> {
        if node.kind != NodeKind::WebExtract {
            return Err(Error::Invalid("expected a web_extract node".into()));
        }
        let binding = node
            .web_extract
            .as_ref()
            .ok_or_else(|| Error::Invalid("web_extract nodes require a binding".into()))?;
        let vars = self.vars_for_workflow(workflow_id)?;
        let mut prepared = resolve_binding(binding, &vars, scoped)?;
        if let Some(profile_id) = binding.credential_profile_id.as_deref() {
            prepared.credential_auth =
                Some(self.credential_auth_for_workflow(workflow_id, profile_id)?);
        }
        Ok(prepared)
    }

    pub fn settle_web_extract_claim(
        &mut self,
        claim: &crate::model::Claim,
        extracted: &Value,
        now: i64,
    ) -> Result<()> {
        let prepared = self.prepare_web_extract_for_run(claim.run_id, &claim.node, &claim.input)?;
        self.settle_web_extract_prepared_claim(claim, &prepared, extracted, now)
    }

    /// Preserve exactly the prepared request that produced the response.
    pub fn settle_web_extract_prepared_claim(
        &mut self,
        claim: &crate::model::Claim,
        prepared: &PreparedExtract,
        extracted: &Value,
        now: i64,
    ) -> Result<()> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
        match apply_extract(
            self,
            prepared,
            extracted,
            &claim.input,
            &workspace_id,
            dry_run,
            now,
        ) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }

    pub fn prepare_web_extract_test(
        &self,
        request: &WebExtractTestRequest,
    ) -> Result<PreparedExtract> {
        let binding = request.binding();
        binding.validate()?;
        if !binding.has_source() {
            return Err(Error::Invalid(
                "web_extract requires url or html_input".into(),
            ));
        }
        let input = request.input.clone().unwrap_or_default();
        let mut prepared = resolve_binding(&binding, &BTreeMap::new(), &input)?;
        // The test sends what the node will: with the profile selected in the editor.
        if let Some(profile_id) = binding.credential_profile_id.as_deref() {
            let workspace_id =
                crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
            prepared.credential_auth = Some(self.credential_auth_spec(&workspace_id, profile_id)?);
        }
        Ok(prepared)
    }

    pub fn finish_web_extract_test(
        &mut self,
        request: &WebExtractTestRequest,
        prepared: &PreparedExtract,
        extracted: &Value,
    ) -> Result<Value> {
        let input = request.input.clone().unwrap_or_default();
        let workspace_id =
            crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
        if prepared.auto_ingest_knowledge {
            self.require_workspace(&workspace_id)?;
        }
        let output = apply_extract(
            self,
            prepared,
            extracted,
            &input,
            &workspace_id,
            !prepared.auto_ingest_knowledge,
            now_ms(),
        )?;
        Ok(json!({
            "ok": true,
            "title": output.get("title").cloned().unwrap_or(Value::Null),
            "description": output.get("description").cloned().unwrap_or(Value::Null),
            "markdown": output.get("markdown").cloned().unwrap_or(Value::Null),
            "markdown_preview": output.get("markdown").and_then(Value::as_str).map(|text| text.chars().take(400).collect::<String>()),
            "text": output.get("text").cloned().unwrap_or(Value::Null),
            "links": output.get("links").cloned().unwrap_or_else(|| json!([])),
            "link_count": output.get("link_count").cloned().unwrap_or_else(|| json!(0)),
            "headings": output.get("headings").cloned().unwrap_or_else(|| json!([])),
            "char_count": output.get("char_count").cloned().unwrap_or_else(|| json!(0)),
            "url": output.get("url").cloned().unwrap_or(Value::Null),
            "ingested_doc_id": output.get("ingested_doc_id").cloned().unwrap_or(Value::Null),
            "output": output,
        }))
    }
}

pub fn web_research_digest_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 25,
        "id": "web-research-digest-agent",
        "name": "Web Research & Digest Agent",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"reader","kind":"web_extract","web_extract":{
                "url":"{{input.url}}",
                "mode":"markdown",
                "max_chars":12000,
                "timeout_s":12,
                "auto_ingest_knowledge": true,
                "knowledge_collection":"web-research"
            },"position":{"x":260,"y":140}},
            {"id":"filter","kind":"guardrail","guardrail":{
                "redact_pii": true,
                "blocked_patterns": [],
                "required_patterns": [],
                "action": "redact"
            },"position":{"x":500,"y":140}},
            {"id":"digest","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"Summarize this research page: {{markdown}}"
            },
            "position":{"x":760,"y":140}},
            {"id":"alert","kind":"notify","notify":{
                "channel":"in_app",
                "title":"Web research digest ready",
                "message":"{{reply}}",
                "severity":"success",
                "dry_run": true
            },"position":{"x":1020,"y":140}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"reader","to_port":"main"},
            {"from":"reader","from_port":"main","to":"filter","to_port":"main"},
            {"from":"filter","from_port":"main","to":"digest","to_port":"main"},
            {"from":"digest","from_port":"main","to":"alert","to_port":"main"}
        ]
    }))
    .expect("web research digest template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "web-research-digest-agent".into(),
        name: "Web Research & Digest Agent".into(),
        summary: "Fetch the supplied input.url, extract markdown, ingest it into the knowledge base, sanitize it, summarize with a configured model router, and preview an in-app alert.".into(),
        schema_version: 25,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn research_templates_require_live_sources_and_model_calls() {
        for template in [
            web_research_digest_template(),
            crate::workflow_data_table::web_research_crm_template(),
        ] {
            let reader = template
                .workflow
                .nodes
                .iter()
                .find_map(|node| node.web_extract.as_ref())
                .unwrap();
            assert_eq!(reader.url, "{{input.url}}");
            assert!(reader.html_input.is_none());
            let document = serde_json::to_value(&template.workflow).unwrap();
            let router = document["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|node| node["kind"] == "router")
                .unwrap();
            assert_ne!(router["pin_enabled"], true);
            assert!(router["pinned_output"].is_null());
        }
    }

    #[test]
    fn binding_defaults_and_rejects_secrets() {
        let binding = WebExtractBinding::default();
        binding.validate().unwrap();
        let mut secret = binding.clone();
        secret.url = "https://example.com/?token=sk-secretvalue".into();
        assert!(secret.validate().is_err());
    }

    #[test]
    fn html_input_skips_network_policy() {
        let binding: WebExtractBinding = serde_json::from_value(json!({
            "html_input": "<html><title>Hi</title><p>Hello</p></html>",
            "mode": "markdown"
        }))
        .unwrap();
        let prepared = resolve_binding(&binding, &BTreeMap::new(), &Payload::new()).unwrap();
        assert!(prepared.html_input.is_some());
    }

    #[test]
    fn blocks_loopback_without_opt_in() {
        if allow_local_web_extract() {
            return;
        }
        let binding: WebExtractBinding = serde_json::from_value(json!({
            "url": "http://127.0.0.1:9/page",
            "mode": "markdown"
        }))
        .unwrap();
        assert!(resolve_binding(&binding, &BTreeMap::new(), &Payload::new()).is_err());
    }
}
