//! Published workflows as tools of a Model Context Protocol server.
//!
//! The rules of the protocol that do not need a request or a store: reading
//! one JSON-RPC message, choosing the protocol version, describing a
//! published workflow as a tool, and wording the result of a run. The HTTP
//! side (Streamable HTTP, answered with plain JSON) is in the server binary.
//!
//! Only tools are served. No resources, prompts, sampling, server-sent
//! stream or session: each POST is answered by itself.
use crate::model::{Error, Result, RunView};
use crate::published_apps::{PublishedApp, run_output_value, terminal_state};
use crate::sqlite::SqliteStore;
use serde_json::{Map, Value, json};

/// Protocol versions this server answers, newest first.
pub const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26"];
/// The tool that reads the result of a run a call did not wait out. A slug
/// has no underscore, so no published workflow can take the name.
pub const RUN_RESULT_TOOL: &str = "run_result";
/// What a run reference starts with; 32 hex digits follow.
const RUN_REF_PREFIX: &str = "mcp-";
/// The source recorded on a run a tool call started.
pub const RUN_SOURCE: &str = "mcp";
/// How many published workflows one endpoint lists.
pub const MAX_TOOLS: usize = 200;

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// A JSON-RPC error to send back.
#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// One message from a client.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// Wants an answer under `id`.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// Wants none.
    Notification { method: String },
    /// An answer to something this server asked. It asks nothing, so this is
    /// accepted and dropped.
    Response,
}

/// Reads the body of one POST. A batch is refused: the protocol dropped
/// batches in 2025-06-18, and a tool call is a run, not something to queue
/// by the dozen in one request.
pub fn parse(body: &[u8]) -> std::result::Result<Incoming, RpcError> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| RpcError::new(PARSE_ERROR, "the body is not JSON"))?;
    let Value::Object(mut message) = value else {
        let what = if value.is_array() {
            "batches are not supported; send one message per request"
        } else {
            "a message is a JSON object"
        };
        return Err(RpcError::new(INVALID_REQUEST, what));
    };
    if message.get("jsonrpc") != Some(&json!("2.0")) {
        return Err(RpcError::new(INVALID_REQUEST, "jsonrpc must be \"2.0\""));
    }
    let id = message.remove("id");
    match message.remove("method") {
        Some(Value::String(method)) => match id {
            None => Ok(Incoming::Notification { method }),
            Some(id) if id.is_string() || id.is_i64() || id.is_u64() => Ok(Incoming::Request {
                id,
                method,
                params: message.remove("params").unwrap_or(Value::Null),
            }),
            Some(_) => Err(RpcError::new(
                INVALID_REQUEST,
                "id must be a string or a whole number",
            )),
        },
        Some(_) => Err(RpcError::new(INVALID_REQUEST, "method must be a string")),
        None if message.contains_key("result") || message.contains_key("error") => {
            Ok(Incoming::Response)
        }
        None => Err(RpcError::new(INVALID_REQUEST, "the message has no method")),
    }
}

/// The answer to a request.
pub fn answer(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// The refusal of a request, or of a message that could not be read (`id`
/// is then null).
pub fn refusal(id: &Value, error: &RpcError) -> Value {
    json!({ "jsonrpc": "2.0", "id": id,
        "error": { "code": error.code, "message": error.message } })
}

/// Whether a request may go on under the `MCP-Protocol-Version` header it
/// carries. A client that sends none is taken at its word from `initialize`.
pub fn header_version_ok(header: Option<&str>) -> bool {
    header.is_none_or(|version| VERSIONS.contains(&version.trim()))
}

/// The result of `initialize`: the client's version if this server answers
/// it, the newest this server answers otherwise.
pub fn initialize(params: &Value, server_version: &str) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|version| VERSIONS.contains(version))
        .unwrap_or(VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "reddington", "title": "Reddington", "version": server_version },
        "instructions": "Each tool runs one published Reddington workflow and returns its output. \
    A call that outlasts the wait returns the run's id; read it later with the run_result tool.",
    })
}

/// A field of a published form as a JSON Schema property.
fn property(field: &Value) -> Option<(String, Value, bool)> {
    let name = field.get("name")?.as_str()?.trim();
    if name.is_empty() {
        return None;
    }
    let kind = match field.get("type").and_then(Value::as_str) {
        Some("number") => "number",
        Some("boolean") => "boolean",
        _ => "string",
    };
    let mut spec = Map::new();
    spec.insert("type".into(), json!(kind));
    if let Some(label) = field.get("label").and_then(Value::as_str)
        && !label.trim().is_empty()
        && label.trim() != name
    {
        spec.insert("title".into(), json!(label.trim()));
    }
    // The runner page asks for every field but a checkbox, unless told not to.
    let required = kind != "boolean" && field.get("required") != Some(&json!(false));
    Some((name.to_owned(), Value::Object(spec), required))
}

/// The input of a tool as JSON Schema, from the three forms a publication
/// may hold: a JSON Schema object, `{"fields": [...]}` or a bare list of
/// fields. With none of them the tool takes the one input every published
/// workflow understands, `prompt`.
pub fn input_schema(app: &PublishedApp) -> Value {
    let schema = &app.input_schema;
    if schema.get("properties").is_some_and(Value::is_object) {
        let mut schema = schema.as_object().cloned().unwrap_or_default();
        schema.insert("type".into(), json!("object"));
        return Value::Object(schema);
    }
    let fields = schema
        .get("fields")
        .and_then(Value::as_array)
        .or_else(|| schema.as_array());
    let listed: Vec<_> = fields
        .map(|fields| fields.iter().filter_map(property).collect())
        .unwrap_or_default();
    if listed.is_empty() {
        return json!({
            "type": "object",
            "properties": { "prompt": { "type": "string", "description": "What to send to the workflow." } },
            "required": ["prompt"],
        });
    }
    let required: Vec<&str> = listed
        .iter()
        .filter(|(_, _, required)| *required)
        .map(|(name, _, _)| name.as_str())
        .collect();
    let mut out = json!({ "type": "object", "required": required });
    out["properties"] = Value::Object(
        listed
            .iter()
            .map(|(name, spec, _)| (name.clone(), spec.clone()))
            .collect(),
    );
    out
}

/// A published workflow as a tool. Its name is its slug.
pub fn tool(app: &PublishedApp) -> Value {
    let description = if app.description.trim().is_empty() {
        format!("Runs the published workflow \"{}\".", app.title)
    } else {
        app.description.clone()
    };
    json!({
        "name": app.slug,
        "title": app.title,
        "description": description,
        "inputSchema": input_schema(app),
    })
}

/// The tool every endpoint has beside its workflows.
pub fn run_result_tool() -> Value {
    json!({
        "name": RUN_RESULT_TOOL,
        "title": "Result of a run",
        "description": "Reads the result of a run that a tool of this server started and that had not finished when the call returned.",
        "inputSchema": {
            "type": "object",
            "properties": { "run_ref": { "type": "string", "description": "The run_ref the earlier call gave." } },
            "required": ["run_ref"],
        },
        "annotations": { "readOnlyHint": true },
    })
}

/// The result of `tools/list`.
pub fn tool_list(apps: &[PublishedApp]) -> Value {
    let mut tools: Vec<Value> = apps.iter().take(MAX_TOOLS).map(tool).collect();
    tools.push(run_result_tool());
    json!({ "tools": tools })
}

fn text_result(text: String, error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": text }], "isError": error })
}

/// A tool result that is a failure of the tool, not of the protocol.
pub fn tool_error(text: impl Into<String>) -> Value {
    text_result(text.into(), true)
}

/// Whether a call should go on waiting for the run. A run that waits for a
/// person will not end by itself, so the call does not sit out its wait.
pub fn worth_waiting(state: &str) -> bool {
    !terminal_state(state) && state != "waiting_human"
}

/// A new reference for a run a tool call starts: 128 random bits. The
/// result tool reads a run by this, never by its number, which anyone could
/// count up from: a publication without a key answers every caller, and one
/// caller must not read what another's run carried.
pub fn fresh_run_ref() -> Result<String> {
    use std::io::Read;
    let mut bytes = [0_u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|_| Error::Storage("no secure random source is available".into()))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{RUN_REF_PREFIX}{hex}"))
}

/// Whether a text has the form of a run reference.
pub fn is_run_ref(text: &str) -> bool {
    text.strip_prefix(RUN_REF_PREFIX).is_some_and(|hex| {
        hex.len() == 32
            && hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

/// The result of a tool call, from the run as it stands. `waited_s` is how
/// long the call waited, when it is the call that started the run.
///
/// A run that is not over is not reported as a failed call: a model that
/// reads a failure tends to call again, and each call is a new run. The
/// answer gives the reference to read the run by, and names the tool.
pub fn run_result(run: &RunView, run_ref: &str, waited_s: Option<u64>) -> Value {
    if !terminal_state(&run.state) {
        let later = format!(
            "Do not call again: read its result with the {RUN_RESULT_TOOL} tool and run_ref \"{run_ref}\""
        );
        let text = if run.state == "waiting_human" {
            format!(
                "Run {} is waiting for a person to answer in the Studio. {later}, once it has been answered.",
                run.id
            )
        } else if let Some(seconds) = waited_s {
            format!(
                "Run {} was still {} after {seconds} seconds and goes on. {later}.",
                run.id, run.state
            )
        } else {
            format!("Run {} is still {}.", run.id, run.state)
        };
        let mut result = text_result(text, false);
        result["structuredContent"] = json!({ "run_id": run.id, "run_ref": run_ref,
            "state": run.state, "finished": false });
        return result;
    }
    if run.expired_ms.is_some() {
        return tool_error(format!(
            "Run {} ended in {}, and what it carried is past its keep time.",
            run.id, run.state
        ));
    }
    if run.state != "succeeded" {
        return tool_error(format!("Run {} ended in {}.", run.id, run.state));
    }
    let output = run_output_value(run);
    let text = match &output {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let mut result = text_result(text, false);
    if output.is_object() {
        result["structuredContent"] = output;
    }
    result
}

/// The arguments of `tools/call`: the tool's name and what to send it.
pub fn call_params(params: &Value) -> std::result::Result<(String, Value), RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "tools/call needs the name of a tool"))?;
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => json!({}),
        Some(arguments) if arguments.is_object() => arguments.clone(),
        Some(_) => {
            return Err(RpcError::new(
                INVALID_PARAMS,
                "arguments must be a JSON object",
            ));
        }
    };
    Ok((name.to_owned(), arguments))
}

/// The `run_ref` argument of the result tool.
pub fn run_ref_argument(arguments: &Value) -> std::result::Result<String, RpcError> {
    arguments
        .get("run_ref")
        .and_then(Value::as_str)
        .filter(|text| is_run_ref(text))
        .map(ToOwned::to_owned)
        .ok_or_else(|| {
            RpcError::new(
                INVALID_PARAMS,
                "run_ref must be the run_ref an earlier call gave",
            )
        })
}

impl SqliteStore {
    /// Starts the run of a tool call. The run is an ordinary run of the
    /// publication, marked with where it came from, and carries the
    /// reference as its idempotency key: the one place a run already keeps
    /// a caller's own name for it, so nothing new is stored.
    pub fn submit_mcp_run(
        &mut self,
        app: &PublishedApp,
        input: crate::model::Payload,
        now: i64,
        run_ref: &str,
    ) -> Result<crate::model::Admission> {
        if !is_run_ref(run_ref) {
            return Err(Error::Invalid("not a run reference".into()));
        }
        let revision = self.published_revision(app)?;
        let admission = crate::ports::ExecutionQueue::submit(
            self,
            crate::model::StartRun {
                stop_after: None,
                workflow_id: app.workflow_id.clone(),
                input,
                idempotency_key: Some(run_ref.to_owned()),
                revision,
            },
            now,
        )?;
        self.set_run_trigger_source(admission.run_id, RUN_SOURCE)?;
        Ok(admission)
    }

    /// A run for the result tool: one that a tool call started under this
    /// reference, of one of the workflows the endpoint serves. Anything
    /// else reads as not found, so an endpoint is not a way to read the
    /// runs of the instance.
    pub fn mcp_started_run(&mut self, run_ref: &str, workflows: &[String]) -> Result<RunView> {
        if !is_run_ref(run_ref) {
            return Err(Error::NotFound);
        }
        let found: Vec<(i64, String)> = {
            let mut statement = self.connection.prepare_cached(
                "SELECT id, workflow_id FROM runs WHERE idempotency_key=?1 AND trigger_source=?2",
            )?;
            statement
                .query_map([run_ref, RUN_SOURCE], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?
        };
        match found
            .into_iter()
            .find(|(_, workflow)| workflows.contains(workflow))
        {
            Some((run_id, _)) => crate::ports::ExecutionQueue::run(self, run_id),
            None => Err(Error::NotFound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "mcp-0123456789abcdef0123456789abcdef";

    fn run(state: &str, output: Value) -> RunView {
        serde_json::from_value(json!({
            "id": 41, "workflow_id": "flow", "revision": 1, "state": state, "created_ms": 1,
            "finished_ms": if terminal_state(state) { json!(2) } else { Value::Null },
            "replay_of": null, "input": {}, "output": output, "steps": [],
        }))
        .unwrap()
    }

    #[test]
    fn the_result_of_a_call_says_how_the_run_stands() {
        // Text out: the text. An object out: the object too, for a program.
        let said = run_result(
            &run("succeeded", json!({"label": {"reply": "Hello, Ada!"}})),
            REF,
            Some(50),
        );
        assert_eq!(said["isError"], json!(false));
        assert_eq!(
            said["content"],
            json!([{"type": "text", "text": "Hello, Ada!"}])
        );
        assert!(said.get("structuredContent").is_none(), "{said}");
        let data = run_result(
            &run("succeeded", json!({"label": {"total": 3, "items": ["a"]}})),
            REF,
            None,
        );
        assert_eq!(data["isError"], json!(false));
        assert_eq!(
            data["structuredContent"],
            json!({"total": 3, "items": ["a"]})
        );
        assert_eq!(
            serde_json::from_str::<Value>(data["content"][0]["text"].as_str().unwrap()).unwrap(),
            json!({"total": 3, "items": ["a"]})
        );
        // Ended another way: the tool failed, and says how.
        for state in ["dead_letter", "cancelled"] {
            let failed = run_result(&run(state, json!({})), REF, Some(50));
            assert!(!failed.to_string().contains(REF), "{failed}");
            assert_eq!(failed["isError"], json!(true));
            assert_eq!(
                failed["content"][0]["text"],
                json!(format!("Run 41 ended in {state}."))
            );
        }
        // Not over: not a failure to try again, and the run is named.
        for state in ["queued", "running"] {
            let going = run_result(&run(state, json!({})), REF, Some(50));
            assert_eq!(going["isError"], json!(false), "{state}");
            let text = going["content"][0]["text"].as_str().unwrap();
            assert!(
                text.contains("Run 41") && text.contains("after 50 seconds"),
                "{text}"
            );
            assert!(
                text.contains("Do not call again") && text.contains(RUN_RESULT_TOOL),
                "{text}"
            );
            assert_eq!(
                going["structuredContent"],
                json!({"run_id": 41, "run_ref": REF, "state": state, "finished": false})
            );
            assert!(text.contains(&format!("run_ref \"{REF}\"")), "{text}");
            assert!(worth_waiting(state));
            // Asked again later through the result tool.
            let asked = run_result(&run(state, json!({})), REF, None);
            assert_eq!(
                asked["content"][0]["text"],
                json!(format!("Run 41 is still {state}."))
            );
            assert_eq!(asked["isError"], json!(false));
        }
        // Waiting for a person: no point in sitting out the wait.
        assert!(!worth_waiting("waiting_human"));
        for waited in [Some(50), None] {
            let person = run_result(&run("waiting_human", json!({})), REF, waited);
            let text = person["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("waiting for a person"), "{text}");
            assert!(!text.contains("seconds"), "{text}");
            assert_eq!(person["structuredContent"]["finished"], json!(false));
            assert_eq!(person["structuredContent"]["run_ref"], json!(REF));
        }
        for done in ["succeeded", "dead_letter", "cancelled"] {
            assert!(!worth_waiting(done));
        }
        // Past its keep time: said, not answered with an empty text.
        let mut old = run("succeeded", json!({}));
        old.expired_ms = Some(9);
        let gone = run_result(&old, REF, None);
        assert_eq!(gone["isError"], json!(true));
        assert!(
            gone["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("past its keep time")
        );
    }

    fn app(schema: Value, description: &str) -> PublishedApp {
        PublishedApp {
            id: "app".into(),
            workflow_id: "flow".into(),
            workspace_id: "default".into(),
            slug: "order-lookup".into(),
            title: "Order lookup".into(),
            description: description.into(),
            mode: "form".into(),
            input_schema: schema,
            auth_env_var: None,
            auth_required: false,
            enabled: true,
            require_tests: false,
            invocation_count: 0,
            last_invoked_at: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn one_message_is_a_request_a_notification_or_an_answer() {
        assert_eq!(
            parse(br#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#).unwrap(),
            Incoming::Request {
                id: json!(7),
                method: "tools/list".into(),
                params: Value::Null
            }
        );
        assert_eq!(
            parse(br#"{"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"x"}}"#)
                .unwrap(),
            Incoming::Request {
                id: json!("a"),
                method: "tools/call".into(),
                params: json!({"name": "x"})
            }
        );
        assert_eq!(
            parse(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap(),
            Incoming::Notification {
                method: "notifications/initialized".into()
            }
        );
        assert_eq!(
            parse(br#"{"jsonrpc":"2.0","id":1,"result":{}}"#).unwrap(),
            Incoming::Response
        );
        for (body, code) in [
            (&b"{not json"[..], PARSE_ERROR),
            (b"[]", INVALID_REQUEST),
            (
                br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
                INVALID_REQUEST,
            ),
            (b"7", INVALID_REQUEST),
            (br#"{"id":1,"method":"ping"}"#, INVALID_REQUEST),
            (
                br#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
                INVALID_REQUEST,
            ),
            (
                br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
                INVALID_REQUEST,
            ),
            (
                br#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
                INVALID_REQUEST,
            ),
            (br#"{"jsonrpc":"2.0","id":1,"method":7}"#, INVALID_REQUEST),
            (br#"{"jsonrpc":"2.0","id":1}"#, INVALID_REQUEST),
        ] {
            assert_eq!(
                parse(body).unwrap_err().code,
                code,
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn the_version_is_the_clients_if_known_and_the_newest_otherwise() {
        for version in VERSIONS {
            let result = initialize(&json!({ "protocolVersion": version }), "1.2.3");
            assert_eq!(result["protocolVersion"], json!(version));
        }
        for unknown in [
            json!({"protocolVersion": "2024-11-05"}),
            json!({"protocolVersion": "2099-01-01"}),
            json!({"protocolVersion": 7}),
            json!({}),
            Value::Null,
        ] {
            assert_eq!(
                initialize(&unknown, "1.2.3")["protocolVersion"],
                json!(VERSIONS[0]),
                "{unknown}"
            );
        }
        let result = initialize(&json!({}), "1.2.3");
        // Tools and nothing else: no capability is claimed that is not served.
        assert_eq!(
            result["capabilities"],
            json!({ "tools": { "listChanged": false } })
        );
        assert_eq!(result["serverInfo"]["version"], json!("1.2.3"));
        assert!(header_version_ok(None));
        assert!(header_version_ok(Some("2025-06-18")));
        assert!(!header_version_ok(Some("2024-11-05")));
        assert!(!header_version_ok(Some("")));
    }

    #[test]
    fn a_published_workflow_is_a_tool_named_by_its_slug() {
        // No schema: the one input every published workflow understands.
        let plain = tool(&app(json!({}), ""));
        assert_eq!(plain["name"], json!("order-lookup"));
        assert_eq!(plain["title"], json!("Order lookup"));
        assert_eq!(
            plain["description"],
            json!("Runs the published workflow \"Order lookup\".")
        );
        assert_eq!(plain["inputSchema"]["required"], json!(["prompt"]));
        assert_eq!(
            plain["inputSchema"]["properties"]["prompt"]["type"],
            json!("string")
        );
        // A list of form fields, bare or under `fields`.
        let fields = json!([
            {"name": "order", "label": "Order number", "type": "number"},
            {"name": "note", "required": false},
            {"name": "urgent", "type": "boolean"},
            {"name": "  "},
            {"label": "nameless"},
        ]);
        for schema in [fields.clone(), json!({ "fields": fields })] {
            let input = input_schema(&app(schema, ""));
            assert_eq!(input["type"], json!("object"));
            assert_eq!(input["required"], json!(["order"]));
            assert_eq!(
                input["properties"],
                json!({
                    "order": {"type": "number", "title": "Order number"},
                    "note": {"type": "string"},
                    "urgent": {"type": "boolean"},
                })
            );
        }
        // A JSON Schema is passed on, as an object.
        let given = json!({"properties": {"q": {"type": "string"}}, "required": ["q"]});
        let input = input_schema(&app(given, "Looks an order up."));
        assert_eq!(
            input,
            json!({"type": "object", "properties": {"q": {"type": "string"}}, "required": ["q"]})
        );
        assert_eq!(
            tool(&app(json!({}), "Looks an order up."))["description"],
            json!("Looks an order up.")
        );
        // The result tool is always there, and no slug can be its name.
        let listed = tool_list(&[app(json!({}), "")]);
        let names: Vec<_> = listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["order-lookup", RUN_RESULT_TOOL]);
        assert!(!crate::published_apps::valid_slug(RUN_RESULT_TOOL));
    }

    #[test]
    fn the_arguments_of_a_call_are_checked() {
        assert_eq!(
            call_params(&json!({"name": "a", "arguments": {"prompt": "hi"}})).unwrap(),
            ("a".to_owned(), json!({"prompt": "hi"}))
        );
        assert_eq!(
            call_params(&json!({"name": "a"})).unwrap(),
            ("a".to_owned(), json!({}))
        );
        for bad in [
            json!({}),
            json!({"name": ""}),
            json!({"name": 7}),
            json!({"name": "a", "arguments": "hi"}),
            json!({"name": "a", "arguments": [1]}),
            Value::Null,
        ] {
            assert_eq!(call_params(&bad).unwrap_err().code, INVALID_PARAMS, "{bad}");
        }
        // A reference is 128 random bits, and a run's number is not one.
        let made = fresh_run_ref().unwrap();
        assert!(is_run_ref(&made) && made.len() == 36, "{made}");
        assert_ne!(made, fresh_run_ref().unwrap());
        assert!(crate::model::valid_id(&made));
        assert_eq!(run_ref_argument(&json!({ "run_ref": made })).unwrap(), made);
        for bad in [
            json!({}),
            json!({"run_id": 12}),
            json!({"run_ref": 12}),
            json!({"run_ref": "12"}),
            json!({"run_ref": "mcp-12"}),
            json!({"run_ref": "mcp-0123456789ABCDEF0123456789abcdef"}),
            json!({"run_ref": "mcp-0123456789abcdef0123456789abcdef0"}),
            json!({"run_ref": "run-0123456789abcdef0123456789abcdef"}),
        ] {
            assert_eq!(
                run_ref_argument(&bad).unwrap_err().code,
                INVALID_PARAMS,
                "{bad}"
            );
        }
    }
}
