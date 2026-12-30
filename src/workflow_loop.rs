//! Schema-20 visual for-each / map-over-items `loop` nodes.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_code::{self, CodeBinding};
use crate::workflow_resilience::redact_summary;
use crate::workflow_router::RouterBinding;
use crate::workspace_vars::interpolate_with;
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Instant;

pub const IR_VERSION: u32 = 20;
pub const DEFAULT_MAX_ITERATIONS: u32 = 25;
pub const HARD_MAX_ITERATIONS: u32 = 100;
const MAX_PATH: usize = 80;
const MAX_TEMPLATE: usize = 8_192;
const MAX_PROMPT: usize = 4_096;
const MAX_FALLBACK: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopMode {
    #[default]
    Sequential,
    Parallel,
}

impl LoopMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::Parallel => "parallel",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Sequential => "SEQ",
            Self::Parallel => "PAR",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopActionKind {
    #[default]
    Template,
    Code,
    Llm,
    Router,
}

impl LoopActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Template => "template",
            Self::Code => "code",
            Self::Llm => "llm",
            Self::Router => "router",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoopBinding {
    #[serde(default)]
    pub items_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_items: Option<Value>,
    #[serde(default = "default_item_var")]
    pub item_var: String,
    #[serde(default)]
    pub mode: LoopMode,
    #[serde(default = "default_max_iterations")]
    pub max_iterations: u32,
    #[serde(default)]
    pub action_kind: LoopActionKind,
    #[serde(default)]
    pub continue_on_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<CodeBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub router: Option<RouterBinding>,
}

fn default_item_var() -> String {
    "item".into()
}

fn default_max_iterations() -> u32 {
    DEFAULT_MAX_ITERATIONS
}

impl LoopBinding {
    pub fn max_iterations(&self) -> u32 {
        self.max_iterations.clamp(1, HARD_MAX_ITERATIONS)
    }

    pub fn item_var(&self) -> &str {
        if self.item_var.trim().is_empty() {
            "item"
        } else {
            self.item_var.as_str()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.items_path.len() > MAX_PATH
            || self.items_path.chars().any(|ch| ch.is_control())
            || contains_secret_material(&self.items_path)
        {
            return Err(Error::Invalid("invalid loop items_path".into()));
        }
        if !self.items_path.is_empty()
            && !self
                .items_path
                .split('.')
                .all(|part| !part.is_empty() && part.len() <= 64)
        {
            return Err(Error::Invalid(
                "loop items_path must be a dotted JSON path".into(),
            ));
        }
        if !valid_id(self.item_var()) {
            return Err(Error::Invalid("invalid loop item_var".into()));
        }
        if !(1..=HARD_MAX_ITERATIONS).contains(&self.max_iterations) {
            return Err(Error::Invalid(
                "loop max_iterations must be between 1 and 100".into(),
            ));
        }
        if let Some(fallback) = &self.fallback_items {
            let Some(items) = fallback.as_array() else {
                return Err(Error::Invalid(
                    "loop fallback_items must be a JSON array".into(),
                ));
            };
            if items.len() > MAX_FALLBACK {
                return Err(Error::Invalid(
                    "loop fallback_items cannot exceed 100 entries".into(),
                ));
            }
        }
        match self.action_kind {
            LoopActionKind::Template => {
                let template = self.template.as_deref().unwrap_or("");
                if !valid_text(template, MAX_TEMPLATE, true) {
                    return Err(Error::Invalid(
                        "loop template actions require a template".into(),
                    ));
                }
                if contains_secret_material(template) {
                    return Err(Error::Invalid(
                        "loop template cannot include raw secret material".into(),
                    ));
                }
            }
            LoopActionKind::Code => {
                let binding = self.code.as_ref().ok_or_else(|| {
                    Error::Invalid("loop code actions require a code binding".into())
                })?;
                binding.validate()?;
                if binding.static_data {
                    return Err(Error::Invalid(
                        "static data is available on graph code nodes".into(),
                    ));
                }
            }
            LoopActionKind::Llm => {
                let provider_id = self.provider_id.as_deref().unwrap_or("");
                if !valid_id(provider_id) {
                    return Err(Error::Invalid(
                        "loop llm actions require a provider_id".into(),
                    ));
                }
                let prompt = self.prompt.as_deref().unwrap_or("{{item}}");
                if !valid_text(prompt, MAX_PROMPT, true) || contains_secret_material(prompt) {
                    return Err(Error::Invalid("invalid loop llm prompt".into()));
                }
            }
            LoopActionKind::Router => {
                let binding = self.router.as_ref().ok_or_else(|| {
                    Error::Invalid("loop router actions require a router binding".into())
                })?;
                binding.validate()?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoopItemResult {
    pub index: usize,
    pub status: String,
    pub output: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub duration_ms: u64,
}

pub fn lease_ms(node: &Node) -> i64 {
    let Some(binding) = node.loop_node.as_ref() else {
        return crate::model::LEASE_MS;
    };
    let per_item = match binding.action_kind {
        LoopActionKind::Template => 250,
        LoopActionKind::Code => binding
            .code
            .as_ref()
            .map(|code| code.timeout_ms() as i64)
            .unwrap_or(workflow_code::DEFAULT_TIMEOUT_MS as i64)
            .saturating_add(750),
        LoopActionKind::Llm | LoopActionKind::Router => crate::model_providers::MODEL_LEASE_MS
            .saturating_mul(
                binding
                    .router
                    .as_ref()
                    .map(|router| router.provider_chain.len() as i64)
                    .unwrap_or(1)
                    .max(1),
            ),
    };
    per_item
        .saturating_mul(binding.max_iterations() as i64)
        .max(crate::model::LEASE_MS)
}

pub fn planned_loop_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .loop_node
        .as_ref()
        .ok_or_else(|| Error::Invalid("loop nodes require a loop binding".into()))?;
    binding.validate()?;
    let vars = crate::workspace_vars::vars_for_run_tx(tx, run)?;
    apply_loop(binding, &vars, &input, true)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_loop(&self, workflow: &Workflow) -> Result<()> {
        crate::workflow_output_schema::validate_workflow(workflow)?;
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Loop || node.loop_node.is_some())
            {
                return Err(Error::Invalid(
                    "loop nodes require workflow schema_version 20".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Loop {
                continue;
            }
            let binding = node
                .loop_node
                .as_ref()
                .ok_or_else(|| Error::Invalid("loop nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn execute_loop_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let job = self.prepare_loop_claim(claim)?;
        let outcome = job.run(&claim.input);
        self.settle_loop_claim(claim, Some(outcome), now)
    }

    /// What a loop over templates or code needs from the store, read once so
    /// that its iterations can run with the store free.
    pub fn prepare_loop_claim(&self, claim: &crate::model::Claim) -> Result<LoopJob> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding = claim
            .node
            .loop_node
            .clone()
            .ok_or_else(|| Error::Invalid("loop nodes require a loop binding".into()))?;
        if matches!(
            binding.action_kind,
            LoopActionKind::Llm | LoopActionKind::Router
        ) && !dry_run
        {
            return Err(Error::Invalid(
                "loop llm and router actions require async dispatch".into(),
            ));
        }
        let vars = self.vars_for_run(claim.run_id)?;
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        Ok(LoopJob {
            binding,
            vars,
            scoped,
            dry_run,
            item_mode: claim.item_mode,
        })
    }

    /// Writes what the loop gave. `outcome` is `None` when it could not be run at all.
    pub fn settle_loop_claim(
        &mut self,
        claim: &crate::model::Claim,
        outcome: Option<Result<Payload>>,
        now: i64,
    ) -> Result<()> {
        match outcome {
            Some(Ok(output)) => {
                self.record_loop_progress(claim.run_id, &claim.node.id, &output, now)?;
                self.finish(claim, &output, now)
            }
            _ => self.fail(claim, Failure::InvalidOutput, now),
        }
    }

    pub fn record_loop_progress(
        &mut self,
        run_id: i64,
        node_id: &str,
        output: &Payload,
        now: i64,
    ) -> Result<()> {
        let processed = output
            .get("processed")
            .and_then(Value::as_u64)
            .or_else(|| {
                output
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|items| items.len() as u64)
            })
            .unwrap_or(0);
        let preview = format!("loop processed {processed}");
        self.connection.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,decision)
             VALUES(?1,?2,'step.loop_item',?3,?4)",
            rusqlite::params![run_id, node_id, now, preview],
        )?;
        Ok(())
    }
}

/// A loop over templates or code, ready to run: nothing in it reads the store.
pub struct LoopJob {
    binding: LoopBinding,
    vars: BTreeMap<String, String>,
    scoped: Payload,
    dry_run: bool,
    item_mode: bool,
}

impl LoopJob {
    /// `base` is what the step was given; the result is written onto it.
    pub fn run(&self, base: &Payload) -> Result<Payload> {
        if self.item_mode {
            let batch = crate::workflow_items::local_action_input(base)?;
            let mut scoped = self.scoped.clone();
            scoped.extend(batch);
            let mut outcome =
                apply_scoped_loop(&self.binding, &self.vars, &Payload::new(), &scoped, false)?;
            let results = serde_json::from_value::<Vec<LoopItemResult>>(
                outcome.remove("results").unwrap_or(Value::Null),
            )
            .map_err(|_| Error::Invalid("loop returned invalid item results".into()))?;
            let results = results
                .into_iter()
                .map(|result| {
                    let json = match (result.output, result.error) {
                        (_, Some(error)) => Payload::from_iter([("error".into(), json!(error))]),
                        (Value::Object(object), None) => object,
                        (value, None) => Payload::from_iter([("value".into(), value)]),
                    };
                    crate::workflow_items::LocalResult {
                        json,
                        sources: Some(vec![result.index]),
                    }
                })
                .collect();
            return crate::workflow_items::finish_local_action(base, results);
        }
        apply_scoped_loop(&self.binding, &self.vars, base, &self.scoped, self.dry_run)
    }
}

pub fn apply_loop(
    binding: &LoopBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    planned: bool,
) -> Result<Payload> {
    apply_scoped_loop(binding, vars, input, input, planned)
}

/// Runs the loop with the run's other outputs in reach of its expressions
/// (`input`), and writes its result onto what the step was actually given
/// (`base`). The scope is context the loop reads; written into the output it
/// would be stored with every step and grow with every run.
pub fn apply_scoped_loop(
    binding: &LoopBinding,
    vars: &BTreeMap<String, String>,
    base: &Payload,
    input: &Payload,
    planned: bool,
) -> Result<Payload> {
    binding.validate()?;
    let items = resolve_items(binding, input)?;
    let items_total = items.len();
    let cap = binding.max_iterations() as usize;
    let truncated = items_total > cap;
    let slice = &items[..items_total.min(cap)];
    let total = slice.len();
    let mut results = Vec::with_capacity(total);
    if binding.mode == LoopMode::Parallel && !planned && binding.action_kind != LoopActionKind::Llm
    {
        results = run_parallel(binding, vars, input, slice, total)?;
    } else {
        for (index, item) in slice.iter().enumerate() {
            results.push(run_item(binding, vars, input, item, index, total, planned));
        }
    }
    if !binding.continue_on_error && results.iter().any(|item| item.status == "error") && !planned {
        return Err(Error::Invalid(
            results
                .iter()
                .find(|item| item.status == "error")
                .and_then(|item| item.error.clone())
                .unwrap_or_else(|| "loop item failed".into()),
        ));
    }
    write_output(base, binding, items_total, truncated, results, planned)
}

pub fn item_payload(
    binding: &LoopBinding,
    input: &Payload,
    item: &Value,
    index: usize,
    total: usize,
) -> Payload {
    let mut payload = input.clone();
    payload.insert(binding.item_var().to_owned(), item.clone());
    payload.insert("item".into(), item.clone());
    payload.insert("index".into(), json!(index));
    payload.insert("total".into(), json!(total));
    payload
}

pub fn resolve_items(binding: &LoopBinding, input: &Payload) -> Result<Vec<Value>> {
    if let Some(items) = lookup_items(input, &binding.items_path) {
        return Ok(items);
    }
    if let Some(fallback) = binding.fallback_items.as_ref().and_then(Value::as_array) {
        return Ok(fallback.clone());
    }
    Err(Error::Invalid(
        "loop items_path did not resolve to an array".into(),
    ))
}

fn lookup_items(input: &Payload, path: &str) -> Option<Vec<Value>> {
    if path.trim().is_empty() {
        if let Some(items) = input.get("items").and_then(Value::as_array) {
            return Some(items.clone());
        }
        let arrays: Vec<_> = input
            .values()
            .filter_map(Value::as_array)
            .cloned()
            .collect();
        if arrays.len() == 1 {
            return Some(arrays.into_iter().next().unwrap_or_default());
        }
        return None;
    }
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut current = input.get(first)?;
    for part in parts {
        current = current.as_object()?.get(part)?;
    }
    current.as_array().cloned()
}

fn run_parallel(
    binding: &LoopBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    items: &[Value],
    total: usize,
) -> Result<Vec<LoopItemResult>> {
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for (index, item) in items.iter().enumerate() {
            handles.push(
                scope.spawn(move || run_item(binding, vars, input, item, index, total, false)),
            );
        }
        let mut results = Vec::new();
        for handle in handles {
            results.push(
                handle
                    .join()
                    .map_err(|_| Error::Invalid("loop worker panicked".into()))?,
            );
        }
        Ok(results)
    })
}

pub fn run_item(
    binding: &LoopBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    item: &Value,
    index: usize,
    total: usize,
    planned: bool,
) -> LoopItemResult {
    let started = Instant::now();
    let payload = item_payload(binding, input, item, index, total);
    let outcome = if planned {
        Ok(json!({
            "planned": true,
            "index": index,
            "item": item,
            "action_kind": binding.action_kind.as_str(),
        }))
    } else {
        execute_local_action(binding, vars, &payload)
    };
    match outcome {
        Ok(output) => LoopItemResult {
            index,
            status: if planned {
                "planned".into()
            } else {
                "ok".into()
            },
            output: redact_value(output),
            error: None,
            duration_ms: started.elapsed().as_millis() as u64,
        },
        Err(error) => LoopItemResult {
            index,
            status: "error".into(),
            output: Value::Null,
            error: Some(redact_summary(&error.to_string())),
            duration_ms: started.elapsed().as_millis() as u64,
        },
    }
}

fn execute_local_action(
    binding: &LoopBinding,
    vars: &BTreeMap<String, String>,
    payload: &Payload,
) -> Result<Value> {
    match binding.action_kind {
        LoopActionKind::Template => {
            let template = binding.template.as_deref().unwrap_or("{{item}}");
            let rendered = interpolate_loop(template, vars, payload, binding.item_var())?;
            Ok(parse_rendered(&rendered))
        }
        LoopActionKind::Code => {
            let code = binding
                .code
                .as_ref()
                .ok_or_else(|| Error::Invalid("loop code actions require a code binding".into()))?;
            let output = workflow_code::apply_code(code, vars, payload, false)?;
            Ok(output.get("result").cloned().unwrap_or(Value::Null))
        }
        LoopActionKind::Llm | LoopActionKind::Router => Err(Error::Invalid(
            "loop llm and router actions require async dispatch".into(),
        )),
    }
}

pub fn interpolate_loop(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    item_var: &str,
) -> Result<String> {
    // The item, its position and the total are answered here, in the same
    // pass as every other token. They used to be pasted into the template
    // first, and the result rendered again: an item whose text held
    // `{{vars.NAME}}` or `{{input.field}}` had that evaluated.
    let roots = [item_var, "item", "index", "total"];
    interpolate_with(template, vars, input, |raw| {
        // A token with functions (`item.name | upper`) is left for the
        // template renderer, which reads the same fields.
        let own = !raw.contains('|')
            && roots.iter().any(|root| {
                raw == *root
                    || raw
                        .strip_prefix(root)
                        .is_some_and(|rest| rest.starts_with('.'))
            });
        own.then(|| lookup_text(input, raw))
    })
}

fn lookup_text(input: &Payload, path: &str) -> String {
    let mut parts = path.split('.');
    let Some(first) = parts.next() else {
        return String::new();
    };
    let Some(mut current) = input.get(first) else {
        return String::new();
    };
    for part in parts {
        let Some(next) = current.as_object().and_then(|object| object.get(part)) else {
            return String::new();
        };
        current = next;
    }
    match current {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn parse_rendered(rendered: &str) -> Value {
    crate::workflow_output_schema::extract_json(rendered)
        .unwrap_or_else(|| Value::String(rendered.to_owned()))
}

pub fn finish_provider_loop(
    input: &Payload,
    binding: &LoopBinding,
    items_total: usize,
    truncated: bool,
    results: Vec<LoopItemResult>,
) -> Result<Payload> {
    write_output(input, binding, items_total, truncated, results, false)
}

fn write_output(
    input: &Payload,
    binding: &LoopBinding,
    items_total: usize,
    truncated: bool,
    results: Vec<LoopItemResult>,
    planned: bool,
) -> Result<Payload> {
    let processed = results.len();
    let succeeded = results
        .iter()
        .filter(|item| item.status == "ok" || item.status == "planned")
        .count();
    let failed = results.iter().filter(|item| item.status == "error").count();
    let mut output = input.clone();
    output.insert("kind".into(), json!("loop"));
    output.insert("items_total".into(), json!(items_total));
    output.insert("processed".into(), json!(processed));
    output.insert("succeeded".into(), json!(succeeded));
    output.insert("failed".into(), json!(failed));
    output.insert("truncated".into(), json!(truncated));
    output.insert("mode".into(), json!(binding.mode.as_str()));
    output.insert("action_kind".into(), json!(binding.action_kind.as_str()));
    output.insert(
        "results".into(),
        serde_json::to_value(&results).unwrap_or(json!([])),
    );
    if planned {
        output.insert("planned".into(), Value::Bool(true));
    }
    let encoded = serde_json::to_string(&output).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "loop output cannot include secret material".into(),
        ));
    }
    crate::model::validate_payload(&output)?;
    Ok(output)
}

fn redact_value(value: Value) -> Value {
    crate::workflow_resilience::redact_output(value)
}

pub fn classifier_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 20,
        "id": "batch-item-classifier-summarizer-loop",
        "name": "Batch Item Classifier & Summarizer Loop",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":120}},
            {"id":"seed","kind":"set","fields":{
                "items":[
                    {"id":"a1","text":"Invoice 104 is overdue"},
                    {"id":"b2","text":"Customer asked for a refund"},
                    {"id":"c3","text":"Shipment left the warehouse"}
                ]
            },"position":{"x":260,"y":110}},
            {"id":"each","kind":"loop","loop":{
                "items_path":"items",
                "item_var":"item",
                "mode":"sequential",
                "max_iterations":25,
                "action_kind":"template",
                "continue_on_error":true,
                "template":"{\"id\":\"{{item.id}}\",\"label\":\"classified\",\"summary\":\"{{item.text}}\"}",
                "fallback_items":[{"id":"demo","text":"standalone item"}]
            },"position":{"x":500,"y":110}},
            {"id":"summarize","kind":"llm","model":{
                "provider_id":"llama-local",
                "prompt":"Summarize these classified items: {{results}}"
            },
            "output_schema":{"type":"object","required":["summary"],"properties":{"summary":{"type":"string"}}},
            "repair_on_invalid":true,
            "pin_enabled":true,
            "pinned_output":{"reply":"```json\n{\"summary\":\"Three inbox items classified for review.\"}\n```"},
            "position":{"x":760,"y":110}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"seed","to_port":"main"},
            {"from":"seed","from_port":"main","to":"each","to_port":"main"},
            {"from":"each","from_port":"main","to":"summarize","to_port":"main"}
        ]
    }))
    .expect("loop classifier template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "batch-item-classifier-summarizer-loop".into(),
        name: "Batch Item Classifier & Summarizer Loop".into(),
        summary: "Map over a list of items with a schema-20 for-each loop, then summarize the batch with structured JSON output.".into(),
        schema_version: 20,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template_binding() -> LoopBinding {
        LoopBinding {
            items_path: "items".into(),
            fallback_items: None,
            item_var: "item".into(),
            mode: LoopMode::Sequential,
            max_iterations: 25,
            action_kind: LoopActionKind::Template,
            continue_on_error: false,
            template: Some("{\"id\":\"{{item.id}}\",\"n\":{{index}}}".into()),
            code: None,
            provider_id: None,
            prompt: None,
            router: None,
        }
    }

    #[test]
    fn maps_template_items_and_caps() {
        let mut input = Payload::new();
        input.insert("items".into(), json!([{"id":"a"},{"id":"b"},{"id":"c"}]));
        let mut binding = template_binding();
        binding.max_iterations = 2;
        let output = apply_loop(&binding, &BTreeMap::new(), &input, false).unwrap();
        assert_eq!(output["items_total"], json!(3));
        assert_eq!(output["processed"], json!(2));
        assert_eq!(output["truncated"], json!(true));
        assert_eq!(output["results"][0]["output"]["id"], json!("a"));
    }

    #[test]
    fn item_text_is_never_read_as_a_template() {
        let vars = BTreeMap::from([("REGION".to_owned(), "eu-west".to_owned())]);
        let mut input = Payload::new();
        input.insert(
            "item".into(),
            json!({"name": "{{vars.REGION}} {{input.private}} {{index}}", "plain": "ok"}),
        );
        input.insert("row".into(), json!("{{total}}"));
        input.insert("index".into(), json!(3));
        input.insert("total".into(), json!(9));
        input.insert("private".into(), json!("kept out"));
        let rendered = interpolate_loop(
            "{{item.name}} / {{row}} / {{item.plain}} / {{index}} of {{total}} / {{vars.REGION}} / {{item.plain | upper}}",
            &vars,
            &input,
            "row",
        )
        .unwrap();
        assert_eq!(
            rendered,
            "{{vars.REGION}} {{input.private}} {{index}} / {{total}} / ok / 3 of 9 / eu-west / OK"
        );
        // A name that only starts like the item's is another token.
        assert_eq!(
            interpolate_loop("{{itemized}}|{{vars.REGION}}", &vars, &input, "item").unwrap(),
            "|eu-west"
        );
    }
}
