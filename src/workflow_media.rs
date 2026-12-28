//! Schema-22 visual `media` nodes for document, table, vision, and knowledge ingest.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workspace_files::{WorkspaceFile, extract_bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Instant;

pub const IR_VERSION: u32 = 22;
const DEFAULT_MAX_CHARS: u32 = 12_000;
const MAX_CHARS_CAP: u32 = 48_000;
const MAX_COLLECTION: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaMode {
    #[default]
    ExtractText,
    ParseTable,
    VisionPayload,
    IngestKnowledge,
}

impl MediaMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ExtractText => "extract_text",
            Self::ParseTable => "parse_table",
            Self::VisionPayload => "vision_payload",
            Self::IngestKnowledge => "ingest_knowledge",
        }
    }
}

fn default_max_chars() -> u32 {
    DEFAULT_MAX_CHARS
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    #[serde(default)]
    pub mode: MediaMode,
    #[serde(default = "default_max_chars")]
    pub max_chars: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knowledge_collection: Option<String>,
    #[serde(default)]
    pub auto_ingest: bool,
}

impl Default for MediaBinding {
    fn default() -> Self {
        Self {
            file_id: None,
            mode: MediaMode::ExtractText,
            max_chars: DEFAULT_MAX_CHARS,
            knowledge_collection: None,
            auto_ingest: false,
        }
    }
}

impl MediaBinding {
    pub fn validate(&self) -> Result<()> {
        if let Some(file_id) = &self.file_id
            && !file_id.trim().is_empty()
            && !valid_id(file_id)
        {
            return Err(Error::Invalid("invalid media file_id".into()));
        }
        if !(1..=MAX_CHARS_CAP).contains(&self.max_chars) {
            return Err(Error::Invalid(
                "media max_chars must be from 1 to 48000".into(),
            ));
        }
        if let Some(collection) = &self.knowledge_collection
            && !collection.trim().is_empty()
            && !valid_text(collection, MAX_COLLECTION, false)
        {
            return Err(Error::Invalid("invalid knowledge collection".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaTestRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub file_id: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub content_base64: Option<String>,
    #[serde(default)]
    pub mode: MediaMode,
    #[serde(default = "default_max_chars")]
    pub max_chars: u32,
    #[serde(default)]
    pub knowledge_collection: Option<String>,
    #[serde(default)]
    pub auto_ingest: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaTestResponse {
    pub ok: bool,
    pub output: Value,
    pub duration_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn truncate(text: &str, max_chars: u32) -> String {
    text.chars().take(max_chars as usize).collect()
}

pub fn attachment_file_id(input: &Payload) -> Option<String> {
    if let Some(Value::String(id)) = input.get("file_id")
        && valid_id(id)
    {
        return Some(id.clone());
    }
    if let Some(Value::Array(items)) = input.get("attachments") {
        for item in items {
            if let Some(id) = item.as_str()
                && valid_id(id)
            {
                return Some(id.to_owned());
            }
            if let Some(id) = item.get("file_id").and_then(Value::as_str)
                && valid_id(id)
            {
                return Some(id.to_owned());
            }
        }
    }
    None
}

fn records_from_file(file: &WorkspaceFile) -> Value {
    file.extracted_meta
        .get("records")
        .cloned()
        .or_else(|| file.extracted_meta.get("preview_rows").cloned())
        .unwrap_or_else(|| json!([]))
}

fn vision_block(file: &WorkspaceFile, dimensions: (u32, u32)) -> Value {
    json!({
        "type": "image_url",
        "file_id": file.id,
        "filename": file.filename,
        "mime_type": file.mime_type,
        "size_bytes": file.size_bytes,
        "width": dimensions.0,
        "height": dimensions.1,
        "image_validation": "header_only",
        "image_url": { "url": format!("reddington-file://{}", file.id) }
    })
}

pub fn apply_media(
    store: &mut SqliteStore,
    binding: &MediaBinding,
    input: &Payload,
    workspace_id: &str,
    planned: bool,
) -> Result<Payload> {
    binding.validate()?;
    let file_id = binding
        .file_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| attachment_file_id(input))
        .ok_or_else(|| Error::Invalid("media node requires a file_id or run attachment".into()))?;
    let mut file = store.workspace_file(&file_id, Some(workspace_id))?;
    let dimensions = if file.kind == "image" {
        let (_, bytes) = store.workspace_file_bytes(&file_id, Some(workspace_id))?;
        let detected = crate::workspace_files::image_dimensions(&bytes, &file.mime_type);
        let (width, height) = detected.unwrap_or((0, 0));
        file.extracted_meta["width"] = json!(width);
        file.extracted_meta["height"] = json!(height);
        file.extracted_meta["vision_ready"] = json!(detected.is_some());
        file.extracted_meta["image_validation"] = json!(if detected.is_some() {
            "header_only"
        } else {
            "unrecognized"
        });
        detected
    } else {
        None
    };
    if binding.mode == MediaMode::VisionPayload && dimensions.is_none() {
        return Err(Error::Invalid(
            "vision payload requires a supported image header matching its MIME type".into(),
        ));
    }
    let mut ingested = Value::Null;
    let should_ingest = binding.mode == MediaMode::IngestKnowledge || binding.auto_ingest;
    if should_ingest && !planned {
        ingested = Value::String(
            store.ingest_file_into_knowledge(&file, binding.knowledge_collection.as_deref())?,
        );
    }
    media_payload(binding, input, &file, dimensions, ingested, planned)
}

fn media_payload(
    binding: &MediaBinding,
    input: &Payload,
    file: &WorkspaceFile,
    dimensions: Option<(u32, u32)>,
    ingested: Value,
    planned: bool,
) -> Result<Payload> {
    let text = truncate(&file.extracted_text, binding.max_chars);
    let records = records_from_file(file);
    let saved = !file.id.is_empty();
    let mut output = input.clone();
    output.insert(
        "file_id".into(),
        if saved { json!(file.id) } else { Value::Null },
    );
    output.insert("filename".into(), Value::String(file.filename.clone()));
    output.insert("kind".into(), Value::String(file.kind.clone()));
    output.insert("mime_type".into(), Value::String(file.mime_type.clone()));
    output.insert("text".into(), Value::String(text.clone()));
    output.insert("records".into(), records);
    output.insert("meta".into(), file.extracted_meta.clone());
    output.insert(
        "vision_block".into(),
        dimensions.map_or(Value::Null, |size| {
            if saved {
                vision_block(file, size)
            } else {
                json!({
                    "type": "image_preview",
                    "filename": file.filename,
                    "mime_type": file.mime_type,
                    "size_bytes": file.size_bytes,
                    "width": size.0,
                    "height": size.1,
                    "image_validation": "header_only"
                })
            }
        }),
    );
    output.insert("ingested_doc_id".into(), ingested);
    output.insert("media_mode".into(), json!(binding.mode.as_str()));
    let own_prompt = !output.contains_key("prompt");
    if own_prompt {
        output.insert("prompt".into(), Value::String(text.clone()));
    }
    if dimensions.is_some() && saved {
        output.insert(
            "attachments".into(),
            json!([{ "file_id": file.id, "kind": "image" }]),
        );
    }
    if !saved {
        output.insert("preview_only".into(), Value::Bool(true));
    }
    if planned {
        output.insert("planned".into(), Value::Bool(true));
    }
    fit_media(&mut output, binding.mode, own_prompt);
    crate::model::validate_payload(&output)?;
    Ok(output)
}

/// Cuts a file's output to what a step may hand on. A table of a few hundred
/// rows, or a long text, used to fail the step. What the mode asks for is
/// kept longest: the rows for `parse_table`, the text for the others. A
/// prompt the run brought itself is never cut.
fn fit_media(output: &mut Payload, mode: MediaMode, own_prompt: bool) {
    let fits = |output: &Payload| crate::model::validate_payload(output).is_ok();
    if fits(output) {
        return;
    }
    // The rows are in `records`; `meta` carried them a second and a third time.
    let mut cut = Vec::new();
    if let Some(Value::Object(meta)) = output.get_mut("meta") {
        let dropped = meta.remove("records").is_some() | meta.remove("preview_rows").is_some();
        if dropped {
            cut.push("meta".to_owned());
        }
    }
    let prompt = if own_prompt { "prompt" } else { "" };
    let order: [&str; 3] = if mode == MediaMode::ParseTable {
        [prompt, "text", "records"]
    } else {
        ["records", prompt, "text"]
    };
    cut.extend(crate::model::fit_payload(output, &order));
    if !cut.is_empty() {
        output.insert("truncated".into(), Value::Bool(true));
        output.insert("truncated_fields".into(), json!(cut));
    }
}

fn test_binding(request: &MediaTestRequest) -> MediaBinding {
    MediaBinding {
        file_id: request.file_id.clone(),
        mode: request.mode,
        max_chars: request.max_chars,
        knowledge_collection: request.knowledge_collection.clone(),
        auto_ingest: request.auto_ingest,
    }
}

pub fn test_media_workspace(store: &SqliteStore, request: &MediaTestRequest) -> Result<String> {
    let workspace_id = if let Some(workspace_id) = request.workspace_id.as_deref() {
        crate::studio_workspaces::resolve_workspace_id(Some(workspace_id))?
    } else if let Some(file_id) = request.file_id.as_deref() {
        store.workspace_file(file_id, None)?.workspace_id
    } else {
        crate::studio_workspaces::resolve_workspace_id(None)?
    };
    store.require_workspace(&workspace_id)?;
    Ok(workspace_id)
}

/// An inline test only extracts and returns evidence. It has no stored file
/// identity and cannot provide a reusable attachment or knowledge document.
pub fn test_inline_media(
    request: &MediaTestRequest,
    workspace_id: &str,
) -> Result<MediaTestResponse> {
    let started = Instant::now();
    let content = request
        .content_base64
        .as_deref()
        .ok_or_else(|| Error::Invalid("inline media preview requires content".into()))?;
    let (file, dimensions) = crate::workspace_files::preview_file_base64(
        workspace_id,
        request.filename.as_deref().unwrap_or("inline.txt"),
        request.mime_type.as_deref(),
        content,
    )?;
    let mut binding = test_binding(request);
    binding.file_id = None;
    let result = binding.validate().and_then(|()| {
        if binding.mode == MediaMode::VisionPayload && dimensions.is_none() {
            return Err(Error::Invalid(
                "vision payload requires a supported image header matching its MIME type".into(),
            ));
        }
        media_payload(
            &binding,
            &Payload::new(),
            &file,
            dimensions,
            Value::Null,
            true,
        )
    });
    Ok(test_response(started, result))
}

fn test_response(started: Instant, result: Result<Payload>) -> MediaTestResponse {
    match result {
        Ok(output) => MediaTestResponse {
            ok: true,
            output: Value::Object(output),
            duration_ms: started.elapsed().as_millis() as u64,
            error: None,
        },
        Err(error) => MediaTestResponse {
            ok: false,
            output: json!({}),
            duration_ms: started.elapsed().as_millis() as u64,
            error: Some(error.to_string()),
        },
    }
}

pub fn test_media(
    store: &mut SqliteStore,
    request: &MediaTestRequest,
) -> Result<MediaTestResponse> {
    let workspace_id = test_media_workspace(store, request)?;
    if request.content_base64.is_some() {
        return test_inline_media(request, &workspace_id);
    }
    let started = Instant::now();
    let result = apply_media(
        store,
        &test_binding(request),
        &Payload::new(),
        &workspace_id,
        true,
    );
    Ok(test_response(started, result))
}

pub fn planned_media_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let _ = tx;
    let binding = node
        .media
        .as_ref()
        .ok_or_else(|| Error::Invalid("media nodes require a media binding".into()))?;
    binding.validate()?;
    let file_id = binding
        .file_id
        .clone()
        .or_else(|| attachment_file_id(&input));
    let mut output = input;
    output.insert("kind".into(), json!("media"));
    output.insert("media_mode".into(), json!(binding.mode.as_str()));
    if let Some(file_id) = file_id {
        output.insert("file_id".into(), json!(file_id));
    }
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), json!(node.id));
    let _ = run;
    crate::model::validate_payload(&output)?;
    Ok(output)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_media(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Media || node.media.is_some())
            {
                return Err(Error::Invalid(
                    "media nodes require workflow schema_version 22".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Media {
                continue;
            }
            let binding = node
                .media
                .as_ref()
                .ok_or_else(|| Error::Invalid("media nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn execute_media_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding = claim
            .node
            .media
            .clone()
            .ok_or_else(|| Error::Invalid("media nodes require a media binding".into()))?;
        let workspace_id = self.workspace_for_workflow(&view.workflow_id)?;
        match apply_media(self, &binding, &claim.input, &workspace_id, dry_run) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }
}

pub fn document_vision_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 22,
        "id": "document-vision-triage-pipeline",
        "name": "Document & Vision Triage Pipeline",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":120}},
            {"id":"media","kind":"media","media":{
                "mode":"extract_text",
                "max_chars":12000
            },"position":{"x":260,"y":110}},
            {"id":"filter","kind":"guardrail","guardrail":{
                "redact_pii": true,
                "blocked_patterns": [],
                "required_patterns": [],
                "action": "redact"
            },"position":{"x":500,"y":110}},
            {"id":"route","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"Triage this extracted document or image context: {{text}}"
            },
            "pin_enabled":true,
            "pinned_output":{"reply":"Document and vision triage completed with extracted media context."},
            "position":{"x":760,"y":110}},
            {"id":"result","kind":"set","fields":{"ok":true,"pipeline":"document-vision-triage"},"position":{"x":1020,"y":110}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"media","to_port":"main"},
            {"from":"media","from_port":"main","to":"filter","to_port":"main"},
            {"from":"filter","from_port":"main","to":"route","to_port":"main"},
            {"from":"route","from_port":"main","to":"result","to_port":"main"}
        ]
    }))
    .expect("document vision triage template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "document-vision-triage-pipeline".into(),
        name: "Document & Vision Triage Pipeline".into(),
        summary: "Extract a workspace PDF, CSV, or image with a schema-22 media node, apply a guardrail, then route the triage prompt.".into(),
        schema_version: 22,
        workflow,
        supporting: Vec::new(),
    }
}

pub fn preview_inline(filename: &str, mime: &str, bytes: &[u8]) -> Value {
    let extraction = extract_bytes(filename, mime, bytes);
    json!({
        "filename": filename,
        "kind": extraction.kind,
        "mime_type": mime,
        "text": extraction.text,
        "meta": extraction.meta
    })
}

fn collect_file_ids(input: &Payload) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(id) = attachment_file_id(input) {
        ids.push(id);
    }
    if let Some(Value::Object(block)) = input.get("vision_block")
        && let Some(id) = block.get("file_id").and_then(Value::as_str)
        && valid_id(id)
        && !ids.iter().any(|existing| existing == id)
    {
        ids.push(id.to_owned());
    }
    if let Some(Value::Array(items)) = input.get("attachments") {
        for item in items {
            let id = item
                .as_str()
                .or_else(|| item.get("file_id").and_then(Value::as_str));
            if let Some(id) = id
                && valid_id(id)
                && !ids.iter().any(|existing| existing == id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

/// The files a payload names, as text and images for a model. Inside a
/// workflow step they are read from the run's workspace only: a payload can
/// come from anyone who can reach a webhook, and a file id is not a secret.
pub fn multimodal_context(store: &SqliteStore, input: &Payload) -> (String, Vec<String>) {
    match store.step_workspace() {
        None => multimodal_scoped(store, input, Some(None)),
        Some(Ok(workspace)) => multimodal_scoped(store, input, Some(Some(&workspace))),
        // A step whose workspace could not be read is handed no file at all,
        // not the files of every workspace.
        Some(Err(_)) => multimodal_scoped(store, input, None),
    }
}

/// As `multimodal_context`, reading only files of the named workspace: a file
/// id from another workspace is passed over as if it did not exist.
pub fn multimodal_context_in(
    store: &SqliteStore,
    input: &Payload,
    workspace_id: Option<&str>,
) -> (String, Vec<String>) {
    multimodal_scoped(store, input, Some(workspace_id))
}

/// `files` is which files may be read: none, those of any workspace
/// (`Some(None)`), or those of one.
fn multimodal_scoped(
    store: &SqliteStore,
    input: &Payload,
    files: Option<Option<&str>>,
) -> (String, Vec<String>) {
    let mut texts = Vec::new();
    let mut images = Vec::new();
    let media_text = input.get("text").and_then(Value::as_str).unwrap_or("");
    if !media_text.trim().is_empty()
        && (input.get("media_mode").is_some() || input.get("file_id").is_some())
    {
        texts.push(media_text.to_owned());
    }
    let named = match files {
        Some(_) => collect_file_ids(input),
        None => Vec::new(),
    };
    let workspace_id = files.flatten();
    for file_id in named {
        if let Ok(file) = store.workspace_file(&file_id, workspace_id) {
            if file.kind == "image" {
                if let Ok((_, bytes)) =
                    store.workspace_file_bytes(&file.id, Some(&file.workspace_id))
                    && crate::workspace_files::image_dimensions(&bytes, &file.mime_type).is_some()
                {
                    images.push(format!(
                        "data:{};base64,{}",
                        file.mime_type,
                        crate::workspace_files::encode_base64(&bytes)
                    ));
                    texts.push(format!(
                        "Attached image {} ({}, {} bytes).",
                        file.filename, file.mime_type, file.size_bytes
                    ));
                } else {
                    texts.push(format!(
                        "Image attachment {} was not sent: missing bytes or unsupported/mismatched image header.",
                        file.filename
                    ));
                }
            } else if !file.extracted_text.trim().is_empty() {
                texts.push(format!(
                    "Attached document {}:\n{}",
                    file.filename,
                    file.extracted_text.chars().take(8_000).collect::<String>()
                ));
            }
        }
    }
    (texts.join("\n\n"), images)
}

pub fn append_multimodal_text(prompt: String, extra: &str) -> String {
    if extra.trim().is_empty() {
        prompt
    } else if prompt.trim().is_empty() {
        extra.to_owned()
    } else {
        format!("{prompt}\n\n{extra}")
    }
}

#[cfg(test)]
mod inline_preview_tests {
    use super::*;

    #[test]
    fn inline_vision_preview_has_no_downloadable_identity() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&3u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let request: MediaTestRequest = serde_json::from_value(json!({
            "filename": "preview.png",
            "mime_type": "image/png",
            "content_base64": crate::workspace_files::encode_base64(&png),
            "mode": "vision_payload"
        }))
        .unwrap();
        let result = test_inline_media(&request, "default").unwrap();
        assert!(result.ok);
        assert_eq!(result.output["preview_only"], true);
        assert!(result.output["file_id"].is_null());
        assert_eq!(result.output["vision_block"]["type"], "image_preview");
        assert_eq!(result.output["vision_block"]["width"], 2);
        assert!(result.output["vision_block"].get("image_url").is_none());
        assert!(result.output.get("attachments").is_none());
    }
}
