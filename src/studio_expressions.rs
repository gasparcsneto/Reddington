//! Expression preview and upstream field discovery for the Studio data mapper.
use crate::model::{Error, Payload, Result, Workflow, valid_id};
use crate::ports::{ExecutionQueue, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_pin::is_pinned;
use crate::workspace_vars::{
    collect_tokens, interpolate, looks_like_secret_key, looks_like_secret_value, token_is_resolved,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

const MASK: &str = "***";
const SAMPLE_BYTES: usize = 16 * 1024;
const SAMPLE_NODES: usize = 128;
const SAMPLE_DEPTH: usize = 6;
const SAMPLE_ITEMS: usize = 16;

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PreviewRequest {
    pub template: String,
    #[serde(default)]
    pub context: Value,
    #[serde(default)]
    pub workflow_id: Option<String>,
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreviewResponse {
    pub rendered: String,
    pub resolved_tokens: Vec<String>,
    pub unresolved_tokens: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct FieldToken {
    pub path: String,
    pub token: String,
    pub preview: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpstreamNodeFields {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub source: String,
    pub fields: Vec<FieldToken>,
}

#[derive(Clone, Debug, Serialize)]
pub struct VariableToken {
    pub key: String,
    pub token: String,
    pub preview: String,
    pub secret: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct UpstreamFields {
    pub workflow_id: String,
    pub node_id: String,
    pub workspace_id: String,
    pub upstream_nodes: Vec<UpstreamNodeFields>,
    pub workspace_variables: Vec<VariableToken>,
    pub trigger: Vec<FieldToken>,
    pub input: Vec<FieldToken>,
}

/// An opt-in, bounded projection of one recorded input source. Not the raw
/// payload, and never part of the passive field-catalog response.
#[derive(Clone, Debug, Serialize)]
pub struct UpstreamSample {
    pub workflow_id: String,
    pub node_id: String,
    pub workspace_id: String,
    pub source_node: Option<String>,
    pub source: String,
    pub sample: Option<Value>,
    pub redacted: bool,
    pub truncated: bool,
}

impl SqliteStore {
    /// What a running step's expressions may read: the run's own trigger
    /// input and the outputs of its own steps, under the revision the run is
    /// pinned to. Nothing comes from another run: a node that has produced
    /// nothing in this run reads as missing, never as what it produced for
    /// someone else last time.
    pub fn scoped_input_for_run(&self, run_id: i64, input: &Payload) -> Payload {
        match self.run(run_id) {
            Ok(view) => self.scope(
                &view.workflow_id,
                Some(view.revision),
                Some(run_id),
                input,
                false,
            ),
            Err(_) => input.clone(),
        }
    }

    pub fn scoped_input_for_workflow(&self, workflow_id: &str, input: &Payload) -> Payload {
        let run_id = self.latest_run_id_for_workflow(workflow_id).ok().flatten();
        self.enrich_expression_input(workflow_id, run_id, input)
    }

    pub fn latest_run_id_for_workflow(&self, workflow_id: &str) -> Result<Option<i64>> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM runs WHERE workflow_id=?1 ORDER BY id DESC LIMIT 1",
                [workflow_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The scope the editor previews an expression in: as at run time, and
    /// where a node has no output in the run looked at, its latest output
    /// from any run, so that a field can be picked before the workflow ran.
    pub fn enrich_expression_input(
        &self,
        workflow_id: &str,
        run_id: Option<i64>,
        input: &Payload,
    ) -> Payload {
        self.scope(workflow_id, None, run_id, input, true)
    }

    fn scope(
        &self,
        workflow_id: &str,
        revision: Option<i64>,
        run_id: Option<i64>,
        input: &Payload,
        from_earlier_runs: bool,
    ) -> Payload {
        let mut scoped = input.clone();
        let workflow = WorkflowStore::revision(self, workflow_id, revision)
            .ok()
            .map(|revision| revision.workflow);
        if !scoped.contains_key("trigger") {
            let trigger = run_id
                .and_then(|id| self.run(id).ok())
                .map(|view| view.input)
                .unwrap_or_else(|| input.clone());
            scoped.insert("trigger".into(), Value::Object(trigger));
        }
        let mut nodes = Map::new();
        if let Some(workflow) = &workflow {
            for node in &workflow.nodes {
                if is_pinned(node)
                    && let Some(value) = &node.pinned_output
                {
                    let payload = value_as_payload(value);
                    nodes.insert(node.id.clone(), Value::Object(payload.clone()));
                    scoped
                        .entry(node.id.clone())
                        .or_insert_with(|| Value::Object(payload));
                }
            }
        }
        if let Some(run_id) = run_id
            && let Ok(view) = self.run(run_id)
        {
            for step in view.steps {
                if let Some(output) = step.output {
                    nodes.insert(step.node_id.clone(), Value::Object(output.clone()));
                    scoped
                        .entry(step.node_id.clone())
                        .or_insert(Value::Object(output));
                }
            }
        }
        if let Some(workflow) = workflow.filter(|_| from_earlier_runs) {
            for node in workflow.nodes {
                if nodes.contains_key(&node.id) {
                    continue;
                }
                if let Ok(Some(output)) = self.latest_node_output(workflow_id, &node.id) {
                    nodes.insert(node.id.clone(), Value::Object(output.clone()));
                    scoped.entry(node.id).or_insert(Value::Object(output));
                }
            }
        }
        scoped.insert("$node".into(), Value::Object(nodes));
        scoped
    }

    pub fn preview_expression(&self, request: &PreviewRequest) -> Result<PreviewResponse> {
        if request.template.len() > 16_384 {
            return Err(Error::Invalid("template exceeds 16 KiB".into()));
        }
        let requested = request
            .workspace_id
            .as_deref()
            .map(|id| resolve_workspace_id(Some(id)))
            .transpose()?;
        let linked = match request.workflow_id.as_deref() {
            Some(id) => match self.workflow_workspace_id(id) {
                Ok(workspace) => Some(workspace),
                // The editor can preview a new, not yet published workflow.
                Err(Error::NotFound) => {
                    self.workspace_for_workflow(id)?;
                    None
                }
                Err(error) => return Err(error),
            },
            None => None,
        };
        if let (Some(requested), Some(linked)) = (&requested, &linked)
            && requested != linked
        {
            return Err(Error::Invalid(
                "workflow belongs to another workspace".into(),
            ));
        }
        let saved_workflow = linked.is_some();
        let workspace_id = requested
            .or(linked)
            .unwrap_or_else(|| crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
        self.require_workspace(&workspace_id)?;
        let (vars, input) = self.expression_context(request, &workspace_id, saved_workflow)?;
        let rendered_raw = interpolate(&request.template, &vars, &input)?;
        let mut resolved_tokens = Vec::new();
        let mut unresolved_tokens = Vec::new();
        for token in collect_tokens(&request.template) {
            let masked = mask_preview_text(&token, &vars);
            if token_is_resolved(&token, &vars, &input) {
                resolved_tokens.push(masked);
            } else {
                unresolved_tokens.push(masked);
            }
        }
        Ok(PreviewResponse {
            rendered: mask_preview_text(&rendered_raw, &vars),
            resolved_tokens,
            unresolved_tokens,
        })
    }

    pub fn upstream_fields(
        &self,
        workflow_id: &str,
        node_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<UpstreamFields> {
        let (workflow, workspace_id) = self.upstream_context(workflow_id, node_id, workspace_id)?;
        let run_id = self.latest_run_id_for_workflow(workflow_id)?;
        let run = run_id.and_then(|id| self.run(id).ok());
        let input = run
            .as_ref()
            .map(|view| view.input.clone())
            .unwrap_or_default();
        let scoped = self.enrich_expression_input(workflow_id, run_id, &input);
        let vars = self.variable_map(&workspace_id)?;
        let secrets = catalog_secrets(&vars);
        let upstream_ids = upstream_node_ids(&workflow, node_id);
        let mut upstream_nodes = Vec::new();
        for upstream_id in upstream_ids {
            let Some(node) = workflow.node(&upstream_id) else {
                continue;
            };
            let (source, payload) = node_payload(self, &workflow, run.as_ref(), &upstream_id);
            upstream_nodes.push(UpstreamNodeFields {
                id: node.id.clone(),
                label: node.id.clone(),
                kind: format!("{:?}", node.kind).to_ascii_lowercase(),
                source,
                fields: flatten_fields(&payload, Some(&node.id), &secrets),
            });
        }
        let mut workspace_variables = Vec::new();
        for (key, value) in &vars {
            let token = format!("{{{{vars.{key}}}}}");
            if contains_catalog_secret(key, &secrets) || contains_catalog_secret(&token, &secrets) {
                continue;
            }
            let secret = looks_like_secret_key(key)
                || looks_like_secret_value(value)
                || contains_catalog_secret(value, &secrets);
            workspace_variables.push(VariableToken {
                token,
                preview: if secret {
                    MASK.into()
                } else {
                    clip_preview(value)
                },
                secret,
                key: key.clone(),
            });
        }
        let trigger_source = if input.is_empty() { &scoped } else { &input };
        Ok(UpstreamFields {
            workflow_id: workflow_id.to_owned(),
            node_id: node_id.to_owned(),
            workspace_id,
            upstream_nodes,
            workspace_variables,
            trigger: flatten_prefixed(trigger_source, "trigger", &secrets),
            input: flatten_prefixed(trigger_source, "input", &secrets),
        })
    }

    fn upstream_context(
        &self,
        workflow_id: &str,
        node_id: &str,
        workspace_id: Option<&str>,
    ) -> Result<(Workflow, String)> {
        if !valid_id(workflow_id) || !valid_id(node_id) {
            return Err(Error::Invalid("invalid workflow or node id".into()));
        }
        let workflow = WorkflowStore::revision(self, workflow_id, None)?.workflow;
        if workflow.node(node_id).is_none() {
            return Err(Error::NotFound);
        }
        let workspace_id = {
            let linked = self.workspace_for_workflow(workflow_id)?;
            if let Some(requested) = workspace_id {
                let requested = resolve_workspace_id(Some(requested))?;
                if requested != linked {
                    return Err(Error::Invalid(
                        "workflow belongs to another workspace".into(),
                    ));
                }
            }
            linked
        };
        self.require_workspace(&workspace_id)?;
        Ok((workflow, workspace_id))
    }

    pub fn upstream_sample(
        &self,
        workflow_id: &str,
        node_id: &str,
        workspace_id: Option<&str>,
        source_node: Option<&str>,
    ) -> Result<UpstreamSample> {
        let (workflow, workspace_id) = self.upstream_context(workflow_id, node_id, workspace_id)?;
        if let Some(source) = source_node
            && (!valid_id(source)
                || source == node_id
                || !upstream_node_ids(&workflow, node_id)
                    .iter()
                    .any(|id| id == source))
        {
            return Err(Error::NotFound);
        }
        let run = self
            .latest_run_id_for_workflow(workflow_id)?
            .and_then(|id| self.run(id).ok());
        let (source, payload) = match source_node {
            Some(source) => node_payload(self, &workflow, run.as_ref(), source),
            None => match run.filter(|view| view.expired_ms.is_none()) {
                Some(view) => ("run".into(), view.input),
                None => ("none".into(), Payload::new()),
            },
        };
        let vars = self.variable_map(&workspace_id)?;
        let mut budget = SampleBudget::new();
        let sample = if source == "none" {
            None
        } else {
            budget.project(&Value::Object(payload), &vars, 0)
        };
        Ok(UpstreamSample {
            workflow_id: workflow_id.to_owned(),
            node_id: node_id.to_owned(),
            workspace_id,
            source_node: source_node.map(str::to_owned),
            source,
            sample,
            redacted: budget.redacted,
            truncated: budget.truncated,
        })
    }

    fn expression_context(
        &self,
        request: &PreviewRequest,
        workspace_id: &str,
        saved_workflow: bool,
    ) -> Result<(BTreeMap<String, String>, Payload)> {
        let mut vars = self.variable_map(workspace_id)?;
        let mut input = Payload::new();
        let mut zone = None;
        if saved_workflow && let Some(workflow_id) = request.workflow_id.as_deref() {
            let run_id = self.latest_run_id_for_workflow(workflow_id)?;
            if let Some(run_id) = run_id
                && let Ok(view) = self.run(run_id)
            {
                input = view.input;
            }
            input = self.enrich_expression_input(workflow_id, run_id, &input);
            zone = crate::workflow_zone::newest(&self.connection, workflow_id)?;
        }
        merge_context(&mut vars, &mut input, &request.context);
        // No run is in hand here: the data shown is borrowed from the
        // workflow's latest run, but what is previewed is the workflow as
        // saved. Its clock is the newest revision's, the one a run started
        // now would read; a request does not bring its own.
        vars.remove(crate::workflow_zone::VARS_KEY);
        crate::workflow_zone::carry(&mut vars, zone)?;
        Ok((vars, input))
    }
}

fn merge_context(vars: &mut BTreeMap<String, String>, input: &mut Payload, context: &Value) {
    let Some(map) = context.as_object() else {
        return;
    };
    if let Some(Value::Object(var_map)) = map.get("vars") {
        for (key, value) in var_map {
            vars.insert(key.clone(), stringify_value(value));
        }
    }
    if let Some(Value::Object(input_map)) = map.get("input") {
        for (key, value) in input_map {
            input.insert(key.clone(), value.clone());
        }
    }
    if let Some(trigger) = map.get("trigger") {
        input.insert("trigger".into(), trigger.clone());
    }
    if let Some(Value::Object(nodes)) = map.get("nodes").or_else(|| map.get("$node")) {
        input.insert("$node".into(), Value::Object(nodes.clone()));
        for (key, value) in nodes {
            input.entry(key.clone()).or_insert(value.clone());
        }
    }
    for (key, value) in map {
        if matches!(
            key.as_str(),
            "vars" | "input" | "trigger" | "nodes" | "$node"
        ) {
            continue;
        }
        input.entry(key.clone()).or_insert(value.clone());
    }
}

fn node_payload(
    store: &SqliteStore,
    workflow: &Workflow,
    run: Option<&crate::model::RunView>,
    node_id: &str,
) -> (String, Payload) {
    if let Some(node) = workflow.node(node_id)
        && is_pinned(node)
        && let Some(value) = &node.pinned_output
    {
        return ("pinned".into(), value_as_payload(value));
    }
    if let Some(run) = run
        && let Some(step) = run.steps.iter().find(|step| step.node_id == node_id)
        && let Some(output) = &step.output
    {
        return ("run".into(), output.clone());
    }
    if let Ok(Some(output)) = store.latest_node_output(&workflow.id, node_id) {
        return ("run".into(), output);
    }
    ("none".into(), Payload::new())
}

fn upstream_node_ids(workflow: &Workflow, node_id: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![node_id.to_owned()];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(current) = pending.pop() {
        for edge in workflow.edges.iter().filter(|edge| edge.to == current) {
            if seen.insert(edge.from.clone()) {
                found.push(edge.from.clone());
                pending.push(edge.from.clone());
            }
        }
    }
    found
}

fn catalog_secrets(vars: &BTreeMap<String, String>) -> Vec<&str> {
    vars.iter()
        .filter(|(key, value)| {
            !value.is_empty() && (looks_like_secret_key(key) || looks_like_secret_value(value))
        })
        .map(|(_, value)| value.as_str())
        .collect()
}

fn contains_catalog_secret(text: &str, secrets: &[&str]) -> bool {
    secrets.iter().any(|secret| text.contains(*secret))
}

fn flatten_prefixed(payload: &Payload, prefix: &str, secrets: &[&str]) -> Vec<FieldToken> {
    let mut fields = Vec::new();
    if payload.is_empty() {
        let token = format!("{{{{{prefix}}}}}");
        if !contains_catalog_secret(prefix, secrets) && !contains_catalog_secret(&token, secrets) {
            fields.push(FieldToken {
                path: prefix.into(),
                token,
                preview: String::new(),
            });
        }
        return fields;
    }
    for (key, value) in payload {
        if !looks_like_secret_value(key) {
            push_field(&mut fields, &format!("{prefix}.{key}"), value, secrets);
        }
    }
    omit_known_catalog_paths(&mut fields, secrets);
    fields
}

fn flatten_fields(payload: &Payload, node_id: Option<&str>, secrets: &[&str]) -> Vec<FieldToken> {
    let mut fields = Vec::new();
    if let Some(node_id) = node_id
        && !contains_catalog_secret(node_id, secrets)
    {
        fields.push(FieldToken {
            path: format!("{node_id}.output"),
            token: format!("{{{{$node.{node_id}}}}}"),
            preview: preview_value(&Value::Object(payload.clone()), secrets),
        });
    }
    let mut remaining_descendants = 256;
    for (key, value) in payload {
        // A payload can use arbitrary strings as object keys, including
        // credential-shaped material. Do not publish such keys as tokens.
        if looks_like_secret_value(key) || contains_catalog_secret(key, secrets) {
            continue;
        }
        let path = match node_id {
            Some(node_id) => format!("{node_id}.{key}"),
            None => key.clone(),
        };
        push_field(&mut fields, &path, value, secrets);
        if node_id.is_some()
            && explicit_catalog_segment(key)
            && !contains_catalog_secret(&path, secrets)
        {
            let explicit = format!("$node.{path}");
            fields.push(FieldToken {
                path: explicit.clone(),
                token: format!("{{{{{explicit}}}}}"),
                preview: preview_field(&explicit, value, secrets),
            });
            push_explicit_descendants(
                &mut fields,
                &explicit,
                value,
                &mut remaining_descendants,
                0,
                secrets,
            );
        }
        let path = format!("input.{key}");
        if !contains_catalog_secret(&path, secrets) {
            fields.push(FieldToken {
                token: format!("{{{{{path}}}}}"),
                path,
                preview: preview_field(key, value, secrets),
            });
        }
    }
    omit_known_catalog_paths(&mut fields, secrets);
    fields
}

fn omit_known_catalog_paths(fields: &mut Vec<FieldToken>, secrets: &[&str]) {
    fields.retain(|field| {
        !contains_catalog_secret(&field.path, secrets)
            && !contains_catalog_secret(&field.token, secrets)
    });
}

fn explicit_catalog_segment(key: &str) -> bool {
    !key.is_empty()
        && !looks_like_secret_value(key)
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

// The editor's explicit path syntax cannot address dotted or empty keys.
// Limit extra descendants independently of the existing top-level catalog;
// added entries are references only, not additional excerpts of payload data.
fn push_explicit_descendants(
    fields: &mut Vec<FieldToken>,
    path: &str,
    value: &Value,
    remaining: &mut usize,
    depth: usize,
    secrets: &[&str],
) {
    if depth >= 6 || *remaining == 0 {
        return;
    }
    let mut push = |segment: &str, child: &Value| {
        if *remaining == 0 {
            return false;
        }
        if !explicit_catalog_segment(segment) {
            return true;
        }
        let path = format!("{path}.{segment}");
        if path.len() > 512 || contains_catalog_secret(&path, secrets) {
            return true;
        }
        fields.push(FieldToken {
            token: format!("{{{{{path}}}}}"),
            path: path.clone(),
            preview: String::new(),
        });
        *remaining -= 1;
        push_explicit_descendants(fields, &path, child, remaining, depth + 1, secrets);
        true
    };
    match value {
        Value::Object(children) => {
            for (key, child) in children {
                if !push(key, child) {
                    break;
                }
            }
        }
        Value::Array(children) => {
            for (index, child) in children.iter().take(16).enumerate() {
                if !push(&index.to_string(), child) {
                    break;
                }
            }
        }
        _ => {}
    }
}

fn push_field(fields: &mut Vec<FieldToken>, path: &str, value: &Value, secrets: &[&str]) {
    if contains_catalog_secret(path, secrets) {
        return;
    }
    fields.push(FieldToken {
        path: path.to_owned(),
        token: format!("{{{{{path}}}}}"),
        preview: preview_field(path, value, secrets),
    });
    if let Some(object) = value.as_object() {
        for (key, child) in object {
            if !looks_like_secret_value(key) {
                push_field(fields, &format!("{path}.{key}"), child, secrets);
            }
        }
    }
}

fn sensitive_catalog_name(name: &str) -> bool {
    looks_like_secret_key(name)
        || name.split('.').any(|segment| {
            segment.eq_ignore_ascii_case("credential")
                || segment.eq_ignore_ascii_case("credentials")
        })
}

fn has_sensitive_catalog_field(value: &Value, secrets: &[&str]) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            sensitive_catalog_name(key)
                || looks_like_secret_value(key)
                || contains_catalog_secret(key, secrets)
                || has_sensitive_catalog_field(value, secrets)
        }),
        Value::Array(items) => items
            .iter()
            .any(|item| has_sensitive_catalog_field(item, secrets)),
        Value::String(text) => contains_catalog_secret(text, secrets),
        _ => false,
    }
}

struct SampleBudget {
    bytes: usize,
    nodes: usize,
    redacted: bool,
    truncated: bool,
}

impl SampleBudget {
    fn new() -> Self {
        Self {
            bytes: SAMPLE_BYTES,
            nodes: SAMPLE_NODES,
            redacted: false,
            truncated: false,
        }
    }

    fn charge(&mut self, bytes: usize) -> bool {
        if bytes > self.bytes {
            self.truncated = true;
            return false;
        }
        self.bytes -= bytes;
        true
    }

    fn take_node(&mut self) -> bool {
        if self.nodes == 0 {
            self.truncated = true;
            return false;
        }
        self.nodes -= 1;
        true
    }

    fn scalar(&mut self, value: Value) -> Option<Value> {
        let bytes = serde_json::to_vec(&value).map_or(usize::MAX, |encoded| encoded.len());
        self.charge(bytes).then_some(value)
    }

    fn project(
        &mut self,
        value: &Value,
        vars: &BTreeMap<String, String>,
        depth: usize,
    ) -> Option<Value> {
        if !self.take_node() {
            return None;
        }
        match value {
            Value::Object(fields) => {
                if !self.charge(2) {
                    return None;
                }
                let mut projected = Map::new();
                if depth >= SAMPLE_DEPTH {
                    self.truncated |= !fields.is_empty();
                    return Some(Value::Object(projected));
                }
                for (key, child) in fields {
                    if looks_like_secret_value(key) || mask_preview_text(key, vars) != *key {
                        self.redacted = true;
                        continue;
                    }
                    if key.len() > 128 {
                        self.truncated = true;
                        continue;
                    }
                    let key_bytes = serde_json::to_vec(key).map_or(usize::MAX, |v| v.len());
                    // Reserve a colon and comma (including for the first field).
                    if !self.charge(key_bytes.saturating_add(2)) {
                        break;
                    }
                    let value = if sensitive_catalog_name(key) {
                        self.redacted = true;
                        if !self.take_node() {
                            break;
                        }
                        self.scalar(Value::String(MASK.into()))
                    } else {
                        self.project(child, vars, depth + 1)
                    };
                    let Some(value) = value else { break };
                    projected.insert(key.clone(), value);
                }
                Some(Value::Object(projected))
            }
            Value::Array(items) => {
                if !self.charge(2) {
                    return None;
                }
                let mut projected = Vec::new();
                if depth >= SAMPLE_DEPTH {
                    self.truncated |= !items.is_empty();
                    return Some(Value::Array(projected));
                }
                self.truncated |= items.len() > SAMPLE_ITEMS;
                for item in items.iter().take(SAMPLE_ITEMS) {
                    if !self.charge(1) {
                        break;
                    }
                    let Some(value) = self.project(item, vars, depth + 1) else {
                        break;
                    };
                    projected.push(value);
                }
                Some(Value::Array(projected))
            }
            Value::String(text) => {
                let masked = mask_preview_text(text, vars);
                self.redacted |= masked != *text;
                let clipped = clip_preview(&masked);
                self.truncated |= clipped.len() < masked.len();
                self.scalar(Value::String(clipped))
            }
            _ => self.scalar(value.clone()),
        }
    }
}

fn preview_field(path: &str, value: &Value, secrets: &[&str]) -> String {
    if path.split('.').any(sensitive_catalog_name) {
        MASK.into()
    } else {
        preview_value(value, secrets)
    }
}

fn preview_value(value: &Value, secrets: &[&str]) -> String {
    if has_sensitive_catalog_field(value, secrets) {
        return MASK.into();
    }
    let text = stringify_value(value);
    if looks_like_secret_value(&text) || contains_catalog_secret(&text, secrets) {
        MASK.into()
    } else {
        clip_preview(&text)
    }
}

fn clip_preview(text: &str) -> String {
    text.chars().take(160).collect()
}

fn stringify_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn value_as_payload(value: &Value) -> Payload {
    match value {
        Value::Object(map) => map.clone(),
        other => {
            let mut map = Map::new();
            map.insert("value".into(), other.clone());
            map
        }
    }
}

fn mask_preview_text(rendered: &str, vars: &BTreeMap<String, String>) -> String {
    let mut masked = rendered.to_owned();
    for (key, value) in vars {
        if (looks_like_secret_key(key) || looks_like_secret_value(value)) && !value.is_empty() {
            masked = masked.replace(value, MASK);
        }
    }
    if looks_like_secret_value(&masked) {
        MASK.into()
    } else {
        masked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_sample_preserves_safe_types_and_bounds_projection() {
        use serde_json::json;
        let opaque = format!("opaque{}", "aB3d".repeat(8));
        let vars = BTreeMap::from([("LEGACY_SECRET".into(), "buried-value".into())]);
        let value = json!({
            "safe": {"count": 3, "ok": true, "missing": null, "names": ["Ana", "Bo"]},
            "password": {"inner": "private"},
            "opaque": opaque.clone(),
            (opaque.clone()): "hidden-data",
            "embedded": "prefix buried-value suffix",
            "items": (0..40).collect::<Vec<_>>(),
            "long": "x".repeat(1000)
        });
        let mut budget = SampleBudget::new();
        let projected = budget.project(&value, &vars, 0).unwrap();
        assert_eq!(projected["safe"], value["safe"]);
        assert_eq!(projected["password"], MASK);
        assert_eq!(projected["opaque"], MASK);
        assert_eq!(projected["embedded"], "prefix *** suffix");
        assert!(projected.get(&opaque).is_none());
        assert_eq!(projected["items"].as_array().unwrap().len(), SAMPLE_ITEMS);
        assert_eq!(projected["long"].as_str().unwrap().len(), 160);
        assert!(budget.redacted && budget.truncated);
        let encoded = serde_json::to_vec(&projected).unwrap();
        assert!(encoded.len() <= SAMPLE_BYTES);
        let mut budget = SampleBudget::new();
        let heavy = json!(vec![vec!["🌿".repeat(160); 16]; 16]);
        let limited = budget.project(&heavy, &BTreeMap::new(), 0).unwrap();
        assert!(budget.truncated);
        assert!(serde_json::to_vec(&limited).unwrap().len() <= SAMPLE_BYTES);
    }

    #[test]
    fn record_sample_preserves_null_and_absence_without_exposing_passwords() {
        use serde_json::json;
        let value = json!({
            "records": [
                {"id": 1, "optional": null, "password": "bluebird"},
                {"id": 2, "password": "violet"}
            ]
        });
        let mut budget = SampleBudget::new();
        let projected = budget.project(&value, &BTreeMap::new(), 0).unwrap();
        assert_eq!(
            projected,
            json!({"records": [
                {"id": 1, "optional": null, "password": "***"},
                {"id": 2, "password": "***"}
            ]})
        );
        assert!(projected["records"][1].get("optional").is_none());
        assert!(budget.redacted && !budget.truncated);
    }

    #[test]
    fn preview_and_upstream_use_only_the_linked_workspace() {
        use serde_json::json;
        let mut db = SqliteStore::open(":memory:").unwrap();
        db.create_studio_workspace(
            serde_json::from_value(json!({"id": "other-space", "name": "Other space"})).unwrap(),
            1,
        )
        .unwrap();
        for (workspace, value) in [("default", "local"), ("other-space", "foreign")] {
            db.create_workspace_variable(
                crate::workspace_vars::VariableDraft {
                    id: format!("var-{workspace}"),
                    workspace_id: Some(workspace.into()),
                    key: "REGION".into(),
                    value: value.into(),
                    description: String::new(),
                },
                2,
            )
            .unwrap();
        }
        let workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": "expression-scope", "name": "Expression scope",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "answer", "kind": "set", "fields": {"done": true}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "answer", "to_port": "main"}]
        }))
        .unwrap();
        db.publish(crate::model::Publication {
            workflow,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
        db.assign_workflow_workspace("expression-scope", "other-space")
            .unwrap();
        let request = |workspace: Option<&str>, workflow: &str| PreviewRequest {
            template: "{{vars.REGION}} / {{input.sample}}".into(),
            context: json!({"input": {"sample": "typed"}}),
            workflow_id: Some(workflow.into()),
            workspace_id: workspace.map(str::to_owned),
            ..Default::default()
        };
        for workspace in [None, Some("other-space")] {
            assert_eq!(
                db.preview_expression(&request(workspace, "expression-scope"))
                    .unwrap()
                    .rendered,
                "foreign / typed"
            );
            let fields = db
                .upstream_fields("expression-scope", "answer", workspace)
                .unwrap();
            assert_eq!(fields.workspace_id, "other-space");
            assert_eq!(fields.workspace_variables[0].preview, "foreign");
        }
        assert!(
            db.preview_expression(&request(Some("default"), "expression-scope"))
                .is_err()
        );
        assert!(
            db.upstream_fields("expression-scope", "answer", Some("default"))
                .is_err()
        );
        assert_eq!(
            db.preview_expression(&request(Some("default"), "new-workflow"))
                .unwrap()
                .rendered,
            "local / typed"
        );
    }

    #[test]
    fn input_catalog_offers_exact_node_and_input_tokens() {
        let payload = Payload::from_iter([
            ("customer".into(), Value::String("Alice".into())),
            ("region".into(), Value::String("BR".into())),
        ]);
        let fields = flatten_fields(&payload, Some("produce"), &[]);
        for (token, expected) in [
            ("{{$node.produce.customer}}", "Alice"),
            ("{{$node.produce.region}}", "BR"),
            ("{{input.region}}", "BR"),
        ] {
            let matching: Vec<_> = fields.iter().filter(|field| field.token == token).collect();
            assert_eq!(matching.len(), 1);
            assert_eq!(matching[0].preview, expected);
        }
    }

    #[test]
    fn explicit_catalog_token_previews_the_node_not_a_same_named_input() {
        use serde_json::json;
        let payload = Payload::from_iter([("customer".into(), Value::String("Alice".into()))]);
        let fields = flatten_fields(&payload, Some("produce"), &[]);
        let token = fields
            .iter()
            .find(|field| field.token == "{{$node.produce.customer}}")
            .unwrap();
        let db = SqliteStore::open(":memory:").unwrap();
        let result = db
            .preview_expression(&PreviewRequest {
                template: format!("Hello {}", token.token),
                context: json!({
                    "nodes": {"produce": {"customer": "Alice"}},
                    "input": {"produce": {"customer": "Wrong"}}
                }),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(result.rendered, "Hello Alice");
        assert!(result.unresolved_tokens.is_empty());
    }

    #[test]
    fn bounded_explicit_descendants_are_addressable_and_have_no_previews() {
        use serde_json::json;
        let payload = Payload::from_iter([
            (
                "customer".into(),
                json!({"name": "Alice", "bad.key": "not addressable"}),
            ),
            ("items".into(), json!(vec![json!({"sku": "A"}); 20])),
            ("literal.dot".into(), json!("not addressable")),
        ]);
        let fields = flatten_fields(&payload, Some("produce"), &[]);
        for token in [
            "{{$node.produce.customer.name}}",
            "{{$node.produce.items.0.sku}}",
            "{{$node.produce.items.15.sku}}",
        ] {
            let field = fields.iter().find(|field| field.token == token).unwrap();
            assert!(field.preview.is_empty());
        }
        for missing in [
            "{{$node.produce.customer.bad.key}}",
            "{{$node.produce.items.16.sku}}",
            "{{$node.produce.literal.dot}}",
        ] {
            assert!(!fields.iter().any(|field| field.token == missing));
        }
        let many = Value::Object(
            (0..300)
                .map(|index| (format!("key-{index:03}"), json!(index)))
                .collect(),
        );
        let crowded = flatten_fields(
            &Payload::from_iter([("many".into(), many)]),
            Some("produce"),
            &[],
        );
        assert_eq!(
            crowded
                .iter()
                .filter(|field| field.path.starts_with("$node.produce.many."))
                .count(),
            256
        );
    }

    #[test]
    fn passive_catalog_masks_opaque_values_under_sensitive_names() {
        use serde_json::json;
        let payload = Payload::from_iter([
            ("customer".into(), json!("Alice")),
            ("password".into(), json!("bluebird")),
            ("nested".into(), json!({"credentials": {"value": "violet"}})),
            ("items".into(), json!([{"api_key": "yellow"}])),
        ]);
        let fields = flatten_fields(&payload, Some("produce"), &[]);
        for token in [
            "{{$node.produce}}",
            "{{$node.produce.password}}",
            "{{input.password}}",
            "{{produce.nested.credentials.value}}",
            "{{$node.produce.items}}",
        ] {
            let field = fields.iter().find(|field| field.token == token).unwrap();
            assert_eq!(field.preview, MASK, "{token}");
        }
        assert!(fields.iter().all(|field| {
            !["bluebird", "violet", "yellow"]
                .iter()
                .any(|value| field.preview.contains(*value))
        }));
        let customer = fields
            .iter()
            .find(|field| field.token == "{{$node.produce.customer}}")
            .unwrap();
        assert_eq!(customer.preview, "Alice");
    }

    #[test]
    fn catalog_omits_credential_shaped_keys_and_masks_their_parents() {
        use serde_json::json;
        // Ordinary synthetic data exercising the existing opaque-value
        // heuristic, not a real provider token.
        let key = format!("opaque{}", "aB3d".repeat(8));
        let payload = Payload::from_iter([
            (key.clone(), json!("top-private")),
            (
                "nested".into(),
                json!({(key.clone()): {"inner": "nested-private"}}),
            ),
            ("items".into(), json!([{(key.clone()): "array-private"}])),
            ("customer".into(), json!("Alice")),
        ]);
        for fields in [
            flatten_fields(&payload, Some("produce"), &[]),
            flatten_prefixed(&payload, "trigger", &[]),
            flatten_prefixed(&payload, "input", &[]),
        ] {
            let encoded = serde_json::to_string(&fields).unwrap();
            for hidden in [&key[..], "top-private", "nested-private", "array-private"] {
                assert!(!encoded.contains(hidden), "{hidden}");
            }
            assert!(fields.iter().any(|field| field.preview == "Alice"));
            assert!(fields.iter().any(|field| field.preview == MASK));
        }
    }

    #[test]
    fn passive_catalog_masks_known_legacy_variable_values_before_clipping() {
        use serde_json::json;
        let vars = BTreeMap::from([
            ("LEGACY_SECRET".into(), "buried-value".into()),
            ("PUBLIC_LABEL".into(), "Alice".into()),
        ]);
        let secrets = catalog_secrets(&vars);
        let partial = format!("{}buried-value", "x".repeat(155));
        let payload = Payload::from_iter([
            ("customer".into(), json!("Alice")),
            ("buried-value".into(), json!("hidden")),
            ("note".into(), json!(partial)),
            (
                "nested".into(),
                json!({"other": "prefix buried-value suffix"}),
            ),
            ("items".into(), json!([{"buried-value": "hidden"}])),
        ]);
        for fields in [
            flatten_fields(&payload, Some("produce"), &secrets),
            flatten_prefixed(&payload, "trigger", &secrets),
            flatten_prefixed(&payload, "input", &secrets),
        ] {
            let encoded = serde_json::to_string(&fields).unwrap();
            assert!(!encoded.contains("buried-value"));
            assert!(fields.iter().any(|field| field.preview == "Alice"));
            for suffix in [".note", ".nested"] {
                let field = fields
                    .iter()
                    .find(|field| field.path.ends_with(suffix))
                    .unwrap();
                assert_eq!(field.preview, MASK);
            }
        }
    }

    #[test]
    fn catalog_json_contains_only_reference_metadata_and_masked_preview() {
        use serde_json::json;
        let payload = Payload::from_iter([("password".into(), json!("bluebird"))]);
        let fields = flatten_fields(&payload, Some("produce"), &[]);
        let field = fields
            .iter()
            .find(|field| field.token == "{{$node.produce.password}}")
            .unwrap();
        assert_eq!(
            serde_json::to_value(field).unwrap(),
            json!({
                "path": "$node.produce.password",
                "token": "{{$node.produce.password}}",
                "preview": "***"
            })
        );
    }

    #[test]
    fn expression_previews_are_request_local() {
        use serde_json::json;
        let db = SqliteStore::open(":memory:").unwrap();
        for (sample, expected) in [("first", "Hello first"), ("next", "Hello next")] {
            let response = db
                .preview_expression(&PreviewRequest {
                    template: "Hello {{input.sample}}".into(),
                    context: json!({"input": {"sample": sample}}),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(response.rendered, expected);
            assert_eq!(response.resolved_tokens, vec!["input.sample".to_owned()]);
            assert!(response.unresolved_tokens.is_empty());
        }
    }

    #[test]
    fn changed_preview_template_does_not_reuse_previous_tokens() {
        use serde_json::json;
        let db = SqliteStore::open(":memory:").unwrap();
        for (template, rendered, token) in [
            ("Old {{input.first}}", "Old Alice", "input.first"),
            ("New {{input.next}}", "New Bob", "input.next"),
        ] {
            let result = db
                .preview_expression(&PreviewRequest {
                    template: template.into(),
                    context: json!({"input": {"first": "Alice", "next": "Bob"}}),
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(result.rendered, rendered);
            assert_eq!(result.resolved_tokens, vec![token.to_owned()]);
            assert!(result.unresolved_tokens.is_empty());
        }
    }

    #[test]
    fn whole_node_and_leaf_previews_mask_secret_material() {
        let secret = format!("sk-{}", "aB3d".repeat(8));
        let payload = Payload::from_iter([
            ("customer".into(), Value::String("Alice".into())),
            ("credential".into(), Value::String(secret.clone())),
        ]);
        let fields = flatten_fields(&payload, Some("source"), &[]);
        let preview = |token: &str| {
            fields
                .iter()
                .find(|field| field.token == token)
                .unwrap()
                .preview
                .as_str()
        };
        assert_eq!(preview("{{$node.source}}"), MASK);
        assert_eq!(preview("{{$node.source.credential}}"), MASK);
        assert_eq!(preview("{{input.credential}}"), MASK);
        assert_eq!(preview("{{$node.source.customer}}"), "Alice");
        assert!(fields.iter().all(|field| !field.preview.contains(&secret)));
    }
}
