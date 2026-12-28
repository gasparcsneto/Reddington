//! Schema-15 knowledge node for workspace RAG search and ingest.
use crate::model::{Error, Node, Payload, Result, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workspace_knowledge::{
    DEFAULT_TOP_K, MAX_TOP_K, SearchResponse, preview_document, search_on_tx, workspace_for_run_tx,
};
use crate::workspace_vars::{interpolate, vars_for_run_tx};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub const IR_VERSION: u32 = 15;
const MAX_QUERY: usize = 512;
const MAX_TITLE: usize = 160;
const MAX_TEMPLATE: usize = 16_384;
const MAX_TAGS: usize = 16;
const MAX_TAG: usize = 32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnowledgeOp {
    #[default]
    Search,
    Ingest,
}

impl KnowledgeOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Ingest => "ingest",
        }
    }
}

fn default_top_k() -> usize {
    DEFAULT_TOP_K
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnowledgeBinding {
    #[serde(default)]
    pub operation: KnowledgeOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_template: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl KnowledgeBinding {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_TOP_K).contains(&self.top_k) {
            return Err(Error::Invalid(
                "knowledge top_k must be from 1 to 16".into(),
            ));
        }
        if let Some(query) = &self.query
            && (!valid_text(query, MAX_QUERY, true) || contains_secret_material(query))
        {
            return Err(Error::Invalid("invalid knowledge query".into()));
        }
        if let Some(tag) = &self.tag
            && (tag.len() > MAX_TAG
                || !tag
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')))
        {
            return Err(Error::Invalid("invalid knowledge tag".into()));
        }
        if let Some(title) = &self.title
            && (!valid_text(title, MAX_TITLE, false) || contains_secret_material(title))
        {
            return Err(Error::Invalid("invalid knowledge title".into()));
        }
        if let Some(template) = &self.content_template
            && (template.len() > MAX_TEMPLATE || contains_secret_material(template))
        {
            return Err(Error::Invalid("invalid knowledge content template".into()));
        }
        if self.tags.len() > MAX_TAGS {
            return Err(Error::Invalid("too many knowledge tags".into()));
        }
        match self.operation {
            KnowledgeOp::Search => {
                if self
                    .query
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    return Err(Error::Invalid(
                        "knowledge search requires a query template".into(),
                    ));
                }
            }
            KnowledgeOp::Ingest => {
                if self
                    .title
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty()
                {
                    return Err(Error::Invalid("knowledge ingest requires a title".into()));
                }
            }
        }
        Ok(())
    }
}

fn payload_text(input: &Payload) -> String {
    for key in ["content", "summary", "reply", "text", "context_text"] {
        if let Some(Value::String(text)) = input.get(key)
            && !text.trim().is_empty()
        {
            return text.clone();
        }
    }
    serde_json::to_string(input).unwrap_or_default()
}

fn interpolate_knowledge(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<String> {
    interpolate(template, vars, input)
}

// Only operator-configured content templates are expressions. Text received
// from a prior step is data, even if it contains template delimiters.
fn knowledge_content(
    binding: &KnowledgeBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    scoped: &Payload,
) -> Result<String> {
    match binding.content_template.as_deref() {
        Some(template) if template.contains("{{") => interpolate_knowledge(template, vars, scoped),
        Some(template) => Ok(template.to_owned()),
        None => Ok(payload_text(input)),
    }
}

fn search_output(input: Payload, result: SearchResponse, planned: bool) -> Result<Payload> {
    let mut output = input;
    output.insert("query".into(), Value::String(result.query));
    output.insert("count".into(), json!(result.count));
    output.insert(
        "chunks".into(),
        serde_json::to_value(&result.chunks).unwrap_or(json!([])),
    );
    output.insert("context_text".into(), Value::String(result.context_text));
    output.insert("kind".into(), json!("knowledge"));
    output.insert("operation".into(), json!("search"));
    if planned {
        output.insert("planned".into(), Value::Bool(true));
    }
    crate::model::validate_payload(&output)?;
    Ok(output)
}

fn ingest_preview_output(
    input: Payload,
    title: &str,
    content: &str,
    tags: &[String],
    planned: bool,
) -> Result<Payload> {
    let preview = preview_document(title, content, tags)?;
    let mut output = input;
    output.insert("kind".into(), json!("knowledge"));
    output.insert("operation".into(), json!("ingest"));
    output.insert("title".into(), json!(title));
    output.insert("preview".into(), preview);
    output.insert("written".into(), Value::Bool(!planned));
    if planned {
        output.insert("planned".into(), Value::Bool(true));
    }
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn planned_knowledge_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .knowledge
        .as_ref()
        .ok_or_else(|| Error::Invalid("knowledge nodes require a knowledge binding".into()))?;
    let vars = vars_for_run_tx(tx, run)?;
    let workspace_id = workspace_for_run_tx(tx, run)?;
    match binding.operation {
        KnowledgeOp::Search => {
            let query = interpolate_knowledge(
                binding.query.as_deref().unwrap_or("{{input.query}}"),
                &vars,
                &input,
            )?;
            let result = search_on_tx(
                tx,
                &workspace_id,
                query.trim(),
                binding.top_k,
                binding.tag.as_deref(),
            )?;
            search_output(input, result, true)
        }
        KnowledgeOp::Ingest => {
            let title = interpolate_knowledge(
                binding.title.as_deref().unwrap_or("Untitled"),
                &vars,
                &input,
            )?;
            let content = knowledge_content(binding, &vars, &input, &input)?;
            ingest_preview_output(input, title.trim(), &content, &binding.tags, true)
        }
    }
}

impl SqliteStore {
    pub fn execute_knowledge_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = crate::ports::ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding =
            claim.node.knowledge.as_ref().ok_or_else(|| {
                Error::Invalid("knowledge nodes require a knowledge binding".into())
            })?;
        let vars = self.vars_for_workflow(&view.workflow_id)?;
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        let workspace_id = self
            .workflow_workspace_id(&view.workflow_id)
            .unwrap_or_else(|_| crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
        let outcome = match binding.operation {
            KnowledgeOp::Search => {
                let query = interpolate_knowledge(
                    binding.query.as_deref().unwrap_or("{{input.query}}"),
                    &vars,
                    &scoped,
                )?;
                self.search_knowledge(
                    &workspace_id,
                    query.trim(),
                    Some(binding.top_k),
                    binding.tag.as_deref(),
                )
                .and_then(|result| search_output(claim.input.clone(), result, dry_run))
            }
            KnowledgeOp::Ingest => {
                let title = interpolate_knowledge(
                    binding.title.as_deref().unwrap_or("Untitled"),
                    &vars,
                    &scoped,
                )?;
                let content = knowledge_content(binding, &vars, &claim.input, &scoped)?;
                if dry_run {
                    ingest_preview_output(
                        claim.input.clone(),
                        title.trim(),
                        &content,
                        &binding.tags,
                        true,
                    )
                } else {
                    self.ingest_knowledge_document(
                        crate::workspace_knowledge::DocumentDraft {
                            id: None,
                            workspace_id: Some(workspace_id),
                            title: title.trim().to_owned(),
                            content,
                            tags: binding.tags.clone(),
                            source_type: Some("workflow".into()),
                        },
                        now,
                    )
                    .and_then(|document| {
                        let mut output = ingest_preview_output(
                            claim.input.clone(),
                            &document.title,
                            &document.content,
                            &document.tags,
                            false,
                        )?;
                        output.insert("document_id".into(), json!(document.id));
                        output.insert("chunk_count".into(), json!(document.chunk_count));
                        crate::model::validate_payload(&output)?;
                        Ok(output)
                    })
                }
            }
        };
        match outcome {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, crate::ports::Failure::InvalidOutput, now),
        }
    }
}

pub fn rag_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: crate::model::Workflow = serde_json::from_value(json!({
        "schema_version": 15,
        "id": "rag-qa-knowledge-compare-arena",
        "name": "RAG Q&A: Knowledge → Compare Arena",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"retrieve","kind":"knowledge","knowledge":{
                "operation":"search",
                "query":"{{input.prompt}}",
                "top_k":4
            },"position":{"x":260,"y":140}},
            {"id":"arena","kind":"compare","compare":{
                "prompt":"Answer the question using only the retrieved workspace knowledge. Cite document titles.",
                "prompt_path":["context_text"],
                "strategy":"all",
                "output_field":"reply",
                "candidates":[
                    {"id":"standard","agent_id":"local-writer","routing_classification":"standard"},
                    {"id":"abliterated","agent_id":"local-reviewer","routing_classification":"abliterated"}
                ]
            },"position":{"x":500,"y":140}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"retrieve","to_port":"main"},
            {"from":"retrieve","from_port":"main","to":"arena","to_port":"main"}
        ]
    }))
    .expect("rag template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "rag-qa-knowledge-compare-arena".into(),
        name: "RAG Q&A: Knowledge → Compare Arena".into(),
        summary: "Searches the workspace knowledge base, then fans the retrieved context across standard and abliterated candidates.".into(),
        schema_version: 15,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ingest_content_is_not_a_template() {
        let mut binding: KnowledgeBinding = serde_json::from_value(json!({
            "operation": "ingest", "title": "Example"
        }))
        .unwrap();
        let input = Payload::from_iter([
            ("content".into(), json!("literal {{input.marker}}")),
            ("marker".into(), json!("hidden")),
        ]);
        let vars = BTreeMap::new();
        assert_eq!(
            knowledge_content(&binding, &vars, &input, &input).unwrap(),
            "literal {{input.marker}}"
        );
        binding.content_template = Some("configured {{input.marker}} / {{input.content}}".into());
        assert_eq!(
            knowledge_content(&binding, &vars, &input, &input).unwrap(),
            "configured hidden / literal {{input.marker}}"
        );
        binding.content_template = None;
        let fallback = Payload::from_iter([("other".into(), json!("{{input.marker}}"))]);
        assert_eq!(
            knowledge_content(&binding, &vars, &fallback, &input).unwrap(),
            serde_json::to_string(&fallback).unwrap()
        );
    }
}
