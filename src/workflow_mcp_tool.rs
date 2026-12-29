//! Real MCP `tools/call` / `tools/list` dispatch for `mcp_tool` nodes and connectors.
use crate::mcp_connectors::{ConnectorTransport, McpConnector, McpToolBinding};
use crate::model::{Error, Payload, Result};
use crate::ports::Failure;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

pub const DEFAULT_TIMEOUT_MS: u64 = 15_000;
pub const MAX_TIMEOUT_MS: u64 = 120_000;
/// Stdio connectors launch a local process, so the operator opts in per server.
pub const STDIO_ENV: &str = "REDDINGTON_MCP_STDIO";
const MAX_REPLY_BYTES: usize = 131_072;
const MAX_ARGUMENT_BYTES: usize = 32_768;

/// One resolved MCP request; the secret stays behind its env variable name.
#[derive(Clone, Debug, PartialEq)]
pub struct McpCall {
    pub transport: ConnectorTransport,
    pub endpoint: Option<String>,
    pub command: Option<String>,
    pub api_key_env: Option<String>,
    pub tool: Option<String>,
    pub arguments: Map<String, Value>,
    pub timeout_ms: u64,
}

/// The variables a stdio command asks for by name, as `{env:NAME}`.
pub fn env_references(command: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = command;
    while let Some(at) = rest.find("{env:") {
        rest = &rest[at + 5..];
        let Some(end) = rest.find('}') else { break };
        let name = &rest[..end];
        let plain = (1..=64).contains(&name.len())
            && name.starts_with(|first: char| first.is_ascii_uppercase())
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_');
        if plain && !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
        rest = &rest[end + 1..];
    }
    names
}

/// Why a call produced no MCP result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpFailure {
    pub kind: String,
    pub message: String,
}

impl McpFailure {
    fn new(kind: &str, message: &str) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }

    /// Timeouts and unreachable peers are worth a retry; contract errors are not.
    pub fn failure(&self) -> Failure {
        match self.kind.as_str() {
            "timeout" | "transport" => Failure::Transient,
            _ => Failure::InvalidOutput,
        }
    }
}

pub fn stdio_enabled() -> bool {
    std::env::var(STDIO_ENV).is_ok_and(|value| value == "1")
}

fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/mcp_call.py")
}

/// Builds the request for a connector, resolving `{{…}}` in the node arguments.
pub fn resolve(
    connector: &McpConnector,
    binding: Option<&McpToolBinding>,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<McpCall> {
    if !connector.enabled {
        return Err(Error::Invalid("MCP connector is disabled".into()));
    }
    let mut arguments = Map::new();
    if let Some(binding) = binding {
        if let Some(path) = &binding.arguments_path {
            match crate::model::payload_at_path(input, path) {
                Some(Value::Object(found)) => arguments.extend(found.clone()),
                Some(_) => {
                    return Err(Error::Invalid(
                        "MCP arguments_path must point at an object".into(),
                    ));
                }
                None => {}
            }
        }
        if let Some(fixed) = &binding.arguments {
            let resolved = crate::workspace_vars::interpolate_value(
                &Value::Object(fixed.clone()),
                vars,
                input,
            )?;
            if let Value::Object(resolved) = resolved {
                arguments.extend(resolved);
            }
        }
    }
    let encoded = serde_json::to_string(&arguments)
        .map_err(|_| Error::Invalid("invalid MCP arguments".into()))?;
    if encoded.len() > MAX_ARGUMENT_BYTES
        || crate::model_providers::contains_secret_material(&encoded)
    {
        return Err(Error::Invalid(
            "MCP arguments are too large or contain secret material".into(),
        ));
    }
    Ok(McpCall {
        transport: connector.transport,
        endpoint: connector.endpoint.clone(),
        command: connector.command.clone(),
        api_key_env: connector.api_key_env.clone(),
        tool: binding.and_then(|binding| binding.tool_name.clone()),
        arguments,
        timeout_ms: binding
            .and_then(|binding| binding.timeout_ms)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, MAX_TIMEOUT_MS),
    })
}

/// Runs the MCP handshake plus `tools/call` (or `tools/list` without a tool name).
pub async fn dispatch(call: &McpCall) -> std::result::Result<Value, McpFailure> {
    match call.transport {
        ConnectorTransport::Builtin => {
            return Err(McpFailure::new(
                "invalid",
                "builtin MCP connectors have no remote tools",
            ));
        }
        ConnectorTransport::Stdio if !stdio_enabled() => {
            return Err(McpFailure::new(
                "disabled",
                "stdio MCP connectors are disabled; start the server with REDDINGTON_MCP_STDIO=1",
            ));
        }
        _ => {}
    }
    let payload = json!({
        "transport": call.transport.as_str(),
        "endpoint": call.endpoint,
        "command": call.command,
        "api_key_env": call.api_key_env,
        "method": if call.tool.is_some() { "tools/call" } else { "tools/list" },
        "tool": call.tool,
        "arguments": call.arguments,
        "timeout_ms": call.timeout_ms,
    });
    let transport = || McpFailure::new("transport", "MCP helper could not run");
    let encoded = serde_json::to_vec(&payload).map_err(|_| transport())?;
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-u"])
        .arg(helper_path())
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(name) = &call.api_key_env {
        // The bearer may be an OAuth2 connection's token (renewed on demand).
        crate::oauth_connections::refresh_for_env(name).await;
        if let Some(value) = crate::oauth_connections::secret_value(name) {
            command.env(name, value);
        }
    }
    // The helper starts with an empty environment. A stdio command that
    // names more variables (`{env:NAME}`) gets those, and no others.
    for name in env_references(call.command.as_deref().unwrap_or_default()) {
        if let Ok(value) = std::env::var(&name) {
            command.env(name, value);
        }
    }
    let mut child = command.spawn().map_err(|_| transport())?;
    let mut stdin = child.stdin.take().ok_or_else(transport)?;
    stdin.write_all(&encoded).await.map_err(|_| transport())?;
    drop(stdin);
    let mut stdout = child.stdout.take().ok_or_else(transport)?;
    let mut output = Vec::new();
    let wait = Duration::from_millis(call.timeout_ms.saturating_add(3_000));
    tokio::time::timeout(wait, async {
        stdout.read_to_end(&mut output).await?;
        child.wait().await
    })
    .await
    .map_err(|_| McpFailure::new("timeout", "MCP request timed out"))?
    .map_err(|_| transport())?;
    if output.len() > MAX_REPLY_BYTES {
        return Err(McpFailure::new("protocol", "MCP result is too large"));
    }
    let body: Value = serde_json::from_slice(&output)
        .map_err(|_| McpFailure::new("protocol", "MCP helper sent invalid JSON"))?;
    if body.get("ok_helper") != Some(&Value::Bool(true)) {
        return Err(McpFailure::new(
            body.get("kind")
                .and_then(Value::as_str)
                .unwrap_or("protocol"),
            body.get("error")
                .and_then(Value::as_str)
                .unwrap_or("MCP request failed"),
        ));
    }
    Ok(crate::workflow_nodes::redact_value(&body))
}

/// Joins the text blocks of an MCP tool result.
fn text_of(result: &Value) -> String {
    result
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Base fields every `mcp_tool` step records, with or without a live call.
pub fn describe(mut output: Payload, connector: &McpConnector, tool: Option<&str>) -> Payload {
    output.insert("mcp_connector".into(), json!(connector.id));
    output.insert("mcp_transport".into(), json!(connector.transport.as_str()));
    if let Some(tool) = tool {
        output.insert("mcp_tool".into(), json!(tool));
    }
    output
}

/// Merges a live reply into the step output. `Err` carries a tool-level error
/// when the node asked to fail on it.
pub fn apply_reply(
    mut output: Payload,
    call: &McpCall,
    reply: &Value,
    fail_on_error: bool,
) -> std::result::Result<Payload, McpFailure> {
    let result = reply.get("result").cloned().unwrap_or(Value::Null);
    output.insert("mcp_status".into(), json!("called"));
    output.insert(
        "mcp_duration_ms".into(),
        reply.get("duration_ms").cloned().unwrap_or(json!(0)),
    );
    if let Some(server) = reply.get("server") {
        output.insert("mcp_server".into(), server.clone());
    }
    if call.tool.is_none() {
        let tools: Vec<Value> = result
            .get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .map(|tool| {
                        json!({
                            "name": tool.get("name").cloned().unwrap_or(Value::Null),
                            "description": tool.get("description").cloned().unwrap_or(Value::Null),
                            "input_schema": tool.get("inputSchema").cloned().unwrap_or(Value::Null),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        output.insert("mcp_tools".into(), Value::Array(tools));
        return Ok(output);
    }
    let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
    let text = text_of(&result);
    if is_error && fail_on_error {
        return Err(McpFailure::new("tool_error", &text));
    }
    output.insert("mcp_is_error".into(), json!(is_error));
    output.insert(
        "mcp_arguments".into(),
        Value::Object(call.arguments.clone()),
    );
    output.insert("mcp_text".into(), json!(text));
    if let Some(structured) = result.get("structuredContent") {
        output.insert("mcp_structured".into(), structured.clone());
    }
    output.insert(
        "mcp_content".into(),
        result.get("content").cloned().unwrap_or(json!([])),
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_connectors::HealthStatus;

    // The runtime invokes the Python helper; exercise its real process group,
    // not a simulated connector. Linux process state distinguishes stopped
    // execution from a zombie awaiting the host's reaper.
    #[cfg(target_os = "linux")]
    #[test]
    fn stdio_helper_cleans_group_after_leader_exit() {
        exercise_stdio_fixture("StdioGroupCleanupTests.test_success_and_timeout_clean_the_group");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stdio_helper_write_obeys_deadline() {
        exercise_stdio_fixture(
            "StdioGroupCleanupTests.test_unread_pipe_respects_the_helper_deadline",
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stdio_group_guard_survives_helper_sigkill() {
        exercise_stdio_fixture(
            "StdioGroupCleanupTests.test_helper_sigkill_stops_the_independent_group",
        );
    }

    #[cfg(target_os = "linux")]
    fn exercise_stdio_fixture(case: &str) {
        let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/test_mcp_stdio_cleanup.py");
        let output = std::process::Command::new("/usr/bin/python3")
            .arg("-I")
            .arg(script)
            .arg(case)
            .output()
            .expect("run stdio process cleanup fixture");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn connector(transport: ConnectorTransport) -> McpConnector {
        McpConnector {
            id: "files".into(),
            name: "Files".into(),
            transport,
            endpoint: Some("http://127.0.0.1:9/mcp".into()),
            command: None,
            api_key_env: Some("FILES_TOKEN".into()),
            secret_required: true,
            secret_configured: false,
            tags: Vec::new(),
            enabled: true,
            health_status: HealthStatus::Unknown,
            last_check_ms: None,
            updated_at: 0,
        }
    }

    fn binding(arguments: Value) -> McpToolBinding {
        serde_json::from_value(json!({
            "connector_id": "files",
            "tool_name": "search",
            "arguments": arguments,
            "arguments_path": ["extra"],
        }))
        .unwrap()
    }

    #[test]
    fn arguments_merge_input_object_and_interpolated_template() {
        let input: Payload =
            serde_json::from_value(json!({"topic": "rust", "extra": {"limit": 3, "query": "old"}}))
                .unwrap();
        let call = resolve(
            &connector(ConnectorTransport::Http),
            Some(&binding(json!({"query": "{{input.topic}}"}))),
            &BTreeMap::new(),
            &input,
        )
        .unwrap();
        assert_eq!(
            call.arguments,
            *json!({"limit": 3, "query": "rust"}).as_object().unwrap()
        );
        assert_eq!(call.api_key_env.as_deref(), Some("FILES_TOKEN"));
        assert_eq!(call.timeout_ms, DEFAULT_TIMEOUT_MS);
    }

    #[test]
    fn arguments_reject_secret_material_and_disabled_connectors() {
        let input = Payload::new();
        let secret = binding(json!({"token": "sk-abcdefghijklmnopqrstuvwxyz123456"}));
        assert!(
            resolve(
                &connector(ConnectorTransport::Http),
                Some(&secret),
                &BTreeMap::new(),
                &input
            )
            .is_err()
        );
        let mut disabled = connector(ConnectorTransport::Http);
        disabled.enabled = false;
        assert!(resolve(&disabled, None, &BTreeMap::new(), &input).is_err());
    }

    #[test]
    fn replies_become_structured_step_output() {
        let call = resolve(
            &connector(ConnectorTransport::Http),
            Some(&binding(json!({}))),
            &BTreeMap::new(),
            &Payload::new(),
        )
        .unwrap();
        let reply = json!({"duration_ms": 4, "server": {"name": "demo"}, "result": {
            "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}],
            "structuredContent": {"n": 2}, "isError": false}});
        let output = apply_reply(Payload::new(), &call, &reply, false).unwrap();
        assert_eq!(output["mcp_text"], json!("a\nb"));
        assert_eq!(output["mcp_structured"], json!({"n": 2}));
        assert_eq!(output["mcp_is_error"], json!(false));
        let failed =
            json!({"result": {"content": [{"type": "text", "text": "boom"}], "isError": true}});
        assert_eq!(
            apply_reply(Payload::new(), &call, &failed, false).unwrap()["mcp_is_error"],
            json!(true)
        );
        let error = apply_reply(Payload::new(), &call, &failed, true).unwrap_err();
        assert_eq!(
            (error.kind.as_str(), error.message.as_str()),
            ("tool_error", "boom")
        );
        assert!(!error.failure().retryable());
        assert!(McpFailure::new("timeout", "").failure().retryable());
    }

    #[tokio::test]
    async fn builtin_and_gated_stdio_never_spawn_a_process() {
        let mut call = resolve(
            &connector(ConnectorTransport::Builtin),
            None,
            &BTreeMap::new(),
            &Payload::new(),
        )
        .unwrap();
        assert_eq!(dispatch(&call).await.unwrap_err().kind, "invalid");
        call.transport = ConnectorTransport::Stdio;
        if !stdio_enabled() {
            assert_eq!(dispatch(&call).await.unwrap_err().kind, "disabled");
        }
    }

    #[test]
    fn a_command_names_the_variables_it_is_given() {
        assert_eq!(
            env_references("TEAM={env:TEAM_ID} npx server --dsn {env:DATABASE_URL} {env:TEAM_ID}"),
            vec!["TEAM_ID".to_string(), "DATABASE_URL".to_string()]
        );
        // Not names: lower case, empty, unclosed.
        assert!(env_references("run {env:path} {env:} {env:OPEN").is_empty());
        assert!(env_references("npx -y some-server").is_empty());
    }
}
