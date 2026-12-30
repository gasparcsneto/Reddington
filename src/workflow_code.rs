//! Schema-19 sandboxed Python `code` nodes.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::workflow_resilience::redact_summary;
use crate::workflow_static_data::{self, Change, Data, Snapshot};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const IR_VERSION: u32 = 19;
pub const DEFAULT_TIMEOUT_MS: u64 = 2_000;
pub const MAX_TIMEOUT_MS: u64 = 5_000;
const MAX_SCRIPT: usize = 16_384;
const MAX_STDOUT: usize = 4_096;
const MAX_REPLY_BYTES: u64 = 256 * 1024;
const SANDBOX: &str = include_str!("../studio/code_sandbox.py");

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeBinding {
    #[serde(default = "default_language")]
    pub language: String,
    pub script: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub static_data: bool,
}

fn default_language() -> String {
    "python".into()
}

impl CodeBinding {
    pub fn timeout_ms(&self) -> u64 {
        self.timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, MAX_TIMEOUT_MS)
    }

    pub fn validate(&self) -> Result<()> {
        if self.language != "python" {
            return Err(Error::Invalid("code nodes currently support python".into()));
        }
        if !valid_text(&self.script, MAX_SCRIPT, true) {
            return Err(Error::Invalid(
                "code script must contain 1 to 16384 characters".into(),
            ));
        }
        if contains_secret_material(&self.script) {
            return Err(Error::Invalid(
                "code script cannot include raw secret material".into(),
            ));
        }
        if let Some(timeout) = self.timeout_ms
            && !(100..=MAX_TIMEOUT_MS).contains(&timeout)
        {
            return Err(Error::Invalid(
                "code timeout_ms must be between 100 and 5000".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodeTestRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub script: String,
    #[serde(default)]
    pub input: Payload,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub static_data: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct CodeTestResponse {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    pub duration_ms: u64,
    pub timeout_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SandboxReply {
    ok: bool,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    stdout: Option<String>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_kind: Option<String>,
    #[serde(default)]
    static_data: Option<Data>,
}

pub fn validate_script(script: &str, timeout_ms: u64) -> Result<()> {
    let reply = invoke_sandbox(json!({
        "mode": "validate",
        "script": script,
        "timeout_ms": timeout_ms,
    }))?;
    if reply.ok {
        Ok(())
    } else {
        Err(Error::Invalid(reply.error.unwrap_or_else(|| {
            "code script failed AST validation".into()
        })))
    }
}

pub fn test_snippet(store: &SqliteStore, request: &CodeTestRequest) -> Result<CodeTestResponse> {
    let binding = CodeBinding {
        language: "python".into(),
        script: request.script.clone(),
        timeout_ms: request.timeout_ms,
        static_data: request.static_data,
    };
    binding.validate()?;
    crate::model::validate_payload(&request.input)?;
    let workspace_id =
        crate::studio_workspaces::resolve_workspace_id(request.workspace_id.as_deref())?;
    store.require_workspace(&workspace_id)?;
    let vars = store.vars_for_workspace(&workspace_id)?;
    let scratch = binding.static_data.then(Data::default);
    Ok(run_or_error(
        &binding,
        &safe_vars(&vars),
        &request.input,
        scratch.as_ref(),
    )
    .0)
}

pub fn planned_code_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .code
        .as_ref()
        .ok_or_else(|| Error::Invalid("code nodes require a code binding".into()))?;
    binding.validate()?;
    validate_script(&binding.script, binding.timeout_ms())?;
    let _ = crate::workspace_vars::vars_for_run_tx(tx, run)?;
    let mut output = input;
    write_plan(&mut output, binding, &node.id)?;
    Ok(output)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_code(&self, workflow: &Workflow) -> Result<()> {
        crate::workflow_annotations::validate_workflow(workflow)?;
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Code || node.code.is_some())
            {
                return Err(Error::Invalid(
                    "code nodes require workflow schema_version 19".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Code {
                continue;
            }
            let binding = node
                .code
                .as_ref()
                .ok_or_else(|| Error::Invalid("code nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn vars_for_workspace(&self, workspace_id: &str) -> Result<BTreeMap<String, String>> {
        self.variable_map(workspace_id)
    }

    /// What a code step needs from the store, read once so that its script
    /// can run with the store free.
    pub fn prepare_code_claim(&self, claim: &crate::model::Claim) -> Result<CodeJob> {
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding = claim
            .node
            .code
            .clone()
            .ok_or_else(|| Error::Invalid("code nodes require a code binding".into()))?;
        let vars = safe_vars(&self.vars_for_run(claim.run_id)?);
        let static_data = if binding.static_data && !dry_run {
            workflow_static_data::snapshot(&self.connection, claim)?
        } else {
            None
        };
        Ok(CodeJob {
            binding,
            vars,
            dry_run,
            static_data,
            item_mode: claim.item_mode,
        })
    }

    /// Writes what the script gave. `outcome` is `None` when it could not be run at all.
    pub fn settle_code_claim(
        &mut self,
        claim: &crate::model::Claim,
        outcome: Option<Result<CodeOutput>>,
        now: i64,
    ) -> Result<()> {
        match outcome {
            Some(Ok(output)) => {
                self.finish_claim(claim, &output.payload, &|| now, output.static_data.as_ref())
            }
            Some(Err(Error::Invalid(detail) | Error::Conflict(detail))) => {
                self.fail_with_reason(claim, Failure::InvalidOutput, &detail, now)
            }
            Some(Err(_)) | None => self.fail(claim, Failure::InvalidOutput, now),
        }
    }

    pub fn execute_code_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let outcome = self
            .prepare_code_claim(claim)
            .and_then(|job| job.run(&claim.input));
        self.settle_code_claim(claim, Some(outcome), now)
    }
}

/// A code step ready to run: nothing in it reads the store.
pub struct CodeJob {
    binding: CodeBinding,
    vars: BTreeMap<String, String>,
    dry_run: bool,
    static_data: Option<Snapshot>,
    item_mode: bool,
}

pub struct CodeOutput {
    payload: Payload,
    static_data: Option<Change>,
}

impl CodeJob {
    pub fn run(self, input: &Payload) -> Result<CodeOutput> {
        if self.item_mode {
            self.binding.validate()?;
            let batch = crate::workflow_items::local_action_input(input)?;
            let (reply, _) = execute_script(&self.binding, &self.vars, &batch, None)?;
            let items = serde_json::from_value(reply.result.unwrap_or(Value::Null))
                .map_err(|_| Error::Invalid("item code must return a list of objects with json and optional source indexes".into()))?;
            return Ok(CodeOutput {
                payload: crate::workflow_items::finish_local_action(input, items)?,
                static_data: None,
            });
        }
        let scratch = self.binding.static_data.then(Data::default);
        let initial = self
            .static_data
            .as_ref()
            .map(|state| &state.data)
            .or(scratch.as_ref());
        let (payload, updated) = run_code(&self.binding, &self.vars, input, self.dry_run, initial)?;
        let static_data = self
            .static_data
            .zip(updated)
            .map(|(before, after)| Change { before, after });
        Ok(CodeOutput {
            payload,
            static_data,
        })
    }
}

pub fn apply_code(
    binding: &CodeBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    planned: bool,
) -> Result<Payload> {
    Ok(run_code(binding, vars, input, planned, None)?.0)
}

fn run_code(
    binding: &CodeBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    planned: bool,
    static_data: Option<&Data>,
) -> Result<(Payload, Option<Data>)> {
    binding.validate()?;
    if planned {
        validate_script(&binding.script, binding.timeout_ms())?;
        let mut output = input.clone();
        write_plan(&mut output, binding, "code")?;
        return Ok((output, None));
    }
    let (response, updated) = execute_script(binding, vars, input, static_data)?;
    let mut output = input.clone();
    output.insert("kind".into(), json!("code"));
    output.insert(
        "result".into(),
        redact_value(response.result.unwrap_or(Value::Null)),
    );
    output.insert("duration_ms".into(), json!(response.duration_ms));
    if let Some(stdout) = response.stdout.filter(|text| !text.is_empty()) {
        output.insert(
            "stdout".into(),
            Value::String(crate::workflow_resilience::redact_reply(
                &stdout, MAX_STDOUT,
            )),
        );
    }
    let encoded = serde_json::to_string(&output).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "code output cannot include secret material".into(),
        ));
    }
    crate::model::validate_payload(&output)?;
    Ok((output, updated))
}

fn execute_script(
    binding: &CodeBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    static_data: Option<&Data>,
) -> Result<(CodeTestResponse, Option<Data>)> {
    let (response, updated) = run_or_error(binding, vars, input, static_data);
    if !response.ok {
        return Err(Error::Invalid(
            response
                .error
                .unwrap_or_else(|| "code execution failed".into()),
        ));
    }
    if let Some(updated) = &updated {
        updated.validate()?;
    } else if static_data.is_some() {
        return Err(Error::Invalid("code sandbox omitted static data".into()));
    }
    Ok((response, updated))
}

fn write_plan(output: &mut Payload, binding: &CodeBinding, node_id: &str) -> Result<()> {
    output.insert("kind".into(), json!("code"));
    output.insert("planned".into(), Value::Bool(true));
    output.insert("language".into(), json!(binding.language));
    output.insert("timeout_ms".into(), json!(binding.timeout_ms()));
    output.insert("ast_ok".into(), Value::Bool(true));
    output.insert(
        "script_preview".into(),
        Value::String(redact_summary(&preview_script(&binding.script))),
    );
    output.insert("node_id".into(), Value::String(node_id.to_owned()));
    crate::model::validate_payload(output)
}

fn preview_script(script: &str) -> String {
    let compact = script.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.chars().count() <= 96 {
        compact
    } else {
        format!("{}…", compact.chars().take(96).collect::<String>())
    }
}

fn run_or_error(
    binding: &CodeBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    static_data: Option<&Data>,
) -> (CodeTestResponse, Option<Data>) {
    let timeout_ms = binding.timeout_ms();
    let started = Instant::now();
    match invoke_sandbox(json!({
        "mode": "execute",
        "script": binding.script,
        "input": input,
        "vars": vars,
        "timeout_ms": timeout_ms,
        "static_data": static_data,
    })) {
        Ok(reply) => (
            CodeTestResponse {
                ok: reply.ok,
                result: reply.result.map(redact_value),
                stdout: reply
                    .stdout
                    .map(|text| crate::workflow_resilience::redact_reply(&text, MAX_STDOUT)),
                duration_ms: reply
                    .duration_ms
                    .unwrap_or_else(|| started.elapsed().as_millis() as u64),
                timeout_ms: reply.timeout_ms.unwrap_or(timeout_ms),
                error: reply.error.map(|text| redact_summary(&text)),
                error_kind: reply.error_kind,
            },
            reply.static_data,
        ),
        Err(error) => (
            CodeTestResponse {
                ok: false,
                result: None,
                stdout: None,
                duration_ms: started.elapsed().as_millis() as u64,
                timeout_ms,
                error: Some(error.to_string()),
                error_kind: Some("runtime".into()),
            },
            None,
        ),
    }
}

fn invoke_sandbox(request: Value) -> Result<SandboxReply> {
    let timeout_ms = request
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .clamp(100, MAX_TIMEOUT_MS);
    // The script gets none of the server's environment: that is where the
    // keys of every provider and credential profile live.
    let mut command = Command::new("python3");
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let mut child = command
        .args(["-I", "-S", "-c", SANDBOX])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::Invalid("python3 is required for code nodes".into()))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(request.to_string().as_bytes())
            .map_err(|_| Error::Invalid("could not send code sandbox request".into()))?;
    }
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| Error::Invalid("code sandbox output failed".into()))?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout.take(MAX_REPLY_BYTES + 1).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.saturating_add(750));
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Ok(SandboxReply {
                    ok: false,
                    result: None,
                    stdout: None,
                    duration_ms: Some(timeout_ms),
                    timeout_ms: Some(timeout_ms),
                    error: Some(format!("code execution exceeded {timeout_ms} ms")),
                    error_kind: Some("timeout".into()),
                    static_data: None,
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => {
                return Err(Error::Invalid("code sandbox wait failed".into()));
            }
        }
    }
    let output = reader
        .join()
        .ok()
        .and_then(std::result::Result::ok)
        .filter(|bytes| bytes.len() as u64 <= MAX_REPLY_BYTES)
        .ok_or_else(|| Error::Invalid("code sandbox output failed".into()))?;
    serde_json::from_slice(&output)
        .map_err(|_| Error::Invalid("code sandbox returned invalid JSON".into()))
}

fn safe_vars(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    vars.iter()
        // A script is handed variables, not what travels with them.
        .filter(|(key, _)| crate::workspace_vars::valid_variable_key(key))
        .filter(|(_, value)| !contains_secret_material(value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

fn redact_value(value: Value) -> Value {
    crate::workflow_resilience::redact_output(value)
}

pub fn data_pipeline_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 19,
        "id": "data-pipeline-code-transform-router",
        "name": "Data Pipeline: Code Transform → Smart Router",
        "permission_mode": "full_access",
        "annotations": [{
            "id": "note-pipeline",
            "kind": "sticky",
            "title": "Code transform",
            "body": "The sandboxed Python node reshapes upstream JSON, then the smart router picks a model.",
            "color": "amber",
            "x": 40,
            "y": 280,
            "width": 280,
            "height": 150
        }],
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":120}},
            {"id":"shape","kind":"code","code":{
                "language":"python",
                "timeout_ms":2000,
                "script":"payload = dict(input)\ncount = len(str(payload.get('prompt', payload)))\nresult = {\n    'prompt': payload.get('prompt', ''),\n    'chars': count,\n    'label': vars.get('PIPELINE', 'code-transform')\n}\n"
            },"position":{"x":280,"y":110}},
            {"id":"route","kind":"router","router":{
                "strategy":"fallback_chain",
                "provider_chain":["llama-local"],
                "fallback_on_refusal":true,
                "prompt":"Summarize {{result.prompt}} in one sentence."
            },"position":{"x":540,"y":110}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"shape","to_port":"main"},
            {"from":"shape","from_port":"main","to":"route","to_port":"main"}
        ]
    }))
    .expect("code pipeline template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "data-pipeline-code-transform-router".into(),
        name: "Data Pipeline: Code Transform → Smart Router".into(),
        summary: "Transform upstream JSON in a sandboxed Python code node, then route the result through the smart model router.".into(),
        schema_version: 19,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_script_assigns_result() {
        let binding = CodeBinding {
            language: "python".into(),
            script: "result = {'n': input.get('n', 0) + 1, 'pi': math.floor(math.pi)}".into(),
            timeout_ms: Some(2_000),
            static_data: false,
        };
        let mut input = Payload::new();
        input.insert("n".into(), json!(2));
        let output = apply_code(&binding, &BTreeMap::new(), &input, false).unwrap();
        assert_eq!(output["result"]["n"], json!(3));
        assert_eq!(output["kind"], json!("code"));
    }

    #[test]
    fn blocks_os_import_and_eval() {
        assert!(validate_script("import os\nresult = 1", 2_000).is_err());
        assert!(validate_script("result = eval('1')", 2_000).is_err());
        assert!(validate_script("result = ().__class__", 2_000).is_err());
        assert!(validate_script("open('x')\nresult = 1", 2_000).is_err());
    }

    #[test]
    fn a_script_preview_is_cut_between_characters() {
        let script = format!("result = 'x{}'", "\u{e1}".repeat(120));
        let preview = preview_script(&script);
        assert!(preview.ends_with('\u{2026}'));
        assert_eq!(preview.chars().count(), 97);
        assert_eq!(preview_script("result = 1"), "result = 1");
    }
}
