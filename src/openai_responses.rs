//! The OpenAI Responses API shape for published workflows (`POST /v1/responses`).
//!
//! A published workflow answers a chat-completions request already. This is
//! the same run asked for in the newer shape: `input` and `instructions` in,
//! one `response` object with an assistant message out, or its typed events
//! when the caller asks for a stream.
//!
//! What a workflow cannot honour is refused instead of ignored when ignoring
//! it would change what the caller gets: tools of the caller's own, a stored
//! conversation to continue, a background response, anything but text in.
use crate::model::{Error, Result, RunView};
use crate::published_apps::{ChatMessage, PublishedApp, run_output_text};
use crate::run_limits::Spent;
use serde::Deserialize;
use serde_json::{Value, json};

/// How many input items one request may carry.
pub const MAX_ITEMS: usize = 200;

#[derive(Clone, Debug, Deserialize)]
pub struct ResponsesRequest {
    pub model: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub instructions: Option<String>,
    #[serde(default)]
    pub stream: Option<bool>,
    #[serde(default)]
    pub tools: Value,
    #[serde(default)]
    pub previous_response_id: Value,
    #[serde(default)]
    pub conversation: Value,
    #[serde(default)]
    pub prompt: Value,
    #[serde(default)]
    pub background: Option<bool>,
}

fn refused(what: &str) -> Error {
    Error::Invalid(what.into())
}

/// The text of one content part, or why it cannot be taken.
fn part_text(part: &Value) -> Result<String> {
    if let Some(text) = part.as_str() {
        return Ok(text.to_owned());
    }
    let kind = part.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "input_text" | "output_text" | "text" => part
            .get("text")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| refused("a text part of input needs a text")),
        "" => Err(refused("a content part of input needs a type")),
        other => Err(Error::Invalid(format!(
            "input part type {other} is not supported: a published workflow takes text"
        ))),
    }
}

/// One input item as a message, or why it cannot be taken.
fn item_message(item: &Value) -> Result<ChatMessage> {
    let Some(object) = item.as_object() else {
        return Err(refused("each item of input must be an object"));
    };
    match object.get("type").and_then(Value::as_str) {
        None | Some("message") => {}
        Some(other) => {
            return Err(Error::Invalid(format!(
                "input item type {other} is not supported: only messages"
            )));
        }
    }
    let role = object.get("role").and_then(Value::as_str).unwrap_or("");
    if !matches!(role, "user" | "assistant" | "system" | "developer") {
        return Err(refused(
            "an input message needs a role of user, assistant, system or developer",
        ));
    }
    let text = match object.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .map(part_text)
            .collect::<Result<Vec<_>>>()?
            .join("\n"),
        _ => return Err(refused("an input message needs content")),
    };
    Ok(ChatMessage {
        role: role.to_owned(),
        content: Value::String(text),
    })
}

fn set(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Array(items) => !items.is_empty(),
        _ => true,
    }
}

/// The request as the messages a published workflow takes, or why it is
/// refused. `instructions` leads as a system message.
pub fn messages(request: &ResponsesRequest) -> Result<Vec<ChatMessage>> {
    if set(&request.tools) {
        return Err(refused(
            "tools are not supported: a published workflow uses the tools it was built with",
        ));
    }
    if set(&request.previous_response_id) || set(&request.conversation) {
        return Err(refused(
            "previous_response_id and conversation are not supported: responses are not stored, send the earlier messages in input",
        ));
    }
    if set(&request.prompt) {
        return Err(refused("prompt templates are not supported"));
    }
    if request.background == Some(true) {
        return Err(refused("background responses are not supported"));
    }
    let mut messages = Vec::new();
    if let Some(instructions) = request.instructions.as_deref()
        && !instructions.trim().is_empty()
    {
        messages.push(ChatMessage {
            role: "system".into(),
            content: Value::String(instructions.to_owned()),
        });
    }
    match &request.input {
        Value::String(text) => messages.push(ChatMessage {
            role: "user".into(),
            content: Value::String(text.clone()),
        }),
        Value::Array(items) => {
            if items.len() > MAX_ITEMS {
                return Err(Error::Invalid(format!(
                    "input has more than {MAX_ITEMS} items"
                )));
            }
            for item in items {
                messages.push(item_message(item)?);
            }
        }
        _ => return Err(refused("input must be a text or a list of messages")),
    }
    let asked = messages.iter().any(|message| {
        message.role == "user"
            && message
                .content
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
    });
    if !asked {
        return Err(refused("input must include a user message with text"));
    }
    Ok(messages)
}

/// What the run's model calls came to, in this API's names. Cached and
/// reasoning tokens are not counted apart here, so both read 0.
pub fn usage(spent: &Spent) -> Value {
    json!({
        "input_tokens": spent.prompt_tokens,
        "input_tokens_details": { "cached_tokens": 0 },
        "output_tokens": spent.completion_tokens,
        "output_tokens_details": { "reasoning_tokens": 0 },
        "total_tokens": spent.prompt_tokens.saturating_add(spent.completion_tokens),
    })
}

/// The fixed part of every object and event of one response.
#[derive(Clone, Debug)]
pub struct Shape {
    slug: String,
    run_id: i64,
    created_s: i64,
    instructions: Option<String>,
}

impl Shape {
    pub fn new(
        app: &PublishedApp,
        run_id: i64,
        started_ms: i64,
        instructions: Option<String>,
    ) -> Self {
        Self {
            slug: app.slug.clone(),
            run_id,
            created_s: started_ms / 1000,
            instructions,
        }
    }

    fn message_id(&self) -> String {
        format!("msg_reddington_{}", self.run_id)
    }

    fn part(text: &str) -> Value {
        json!({ "type": "output_text", "text": text, "annotations": [] })
    }

    /// The assistant message. Without a text it has no content yet.
    fn message(&self, status: &str, text: Option<&str>) -> Value {
        json!({
            "id": self.message_id(),
            "type": "message",
            "status": status,
            "role": "assistant",
            "content": text.map(|text| vec![Self::part(text)]).unwrap_or_default(),
        })
    }

    fn response(&self, status: &str, output: Vec<Value>, usage: Value, error: Value) -> Value {
        json!({
            "id": format!("resp_reddington_{}", self.run_id),
            "object": "response",
            "created_at": self.created_s,
            "status": status,
            "error": error,
            "incomplete_details": null,
            "instructions": self.instructions,
            "model": format!("reddington/{}", self.slug),
            "output": output,
            // The workflow's own tools are not the caller's to choose.
            "parallel_tool_calls": false,
            "tool_choice": "none",
            "tools": [],
            "store": false,
            "metadata": {},
            "usage": usage,
            "reddington_run_id": self.run_id,
        })
    }

    /// The whole response of a run that succeeded.
    pub fn completed(&self, run: &RunView, spent: &Spent) -> Value {
        self.completed_with(&run_output_text(run), usage(spent))
    }

    fn completed_with(&self, text: &str, usage: Value) -> Value {
        self.response(
            "completed",
            vec![self.message("completed", Some(text))],
            usage,
            Value::Null,
        )
    }
}

/// One event of a streamed response: its name and its data.
pub type Event = (&'static str, Value);

/// The events of one streamed response, in order, each numbered.
#[derive(Debug)]
pub struct Events {
    shape: Shape,
    sequence: u64,
    text: String,
}

impl Events {
    pub fn new(shape: Shape) -> Self {
        Self {
            shape,
            sequence: 0,
            text: String::new(),
        }
    }

    fn event(&mut self, kind: &'static str, mut body: Value) -> Event {
        body["type"] = json!(kind);
        body["sequence_number"] = json!(self.sequence);
        self.sequence += 1;
        (kind, body)
    }

    fn place(&self) -> Value {
        json!({ "item_id": self.shape.message_id(), "output_index": 0, "content_index": 0 })
    }

    /// What opens the stream, before any text.
    pub fn open(&mut self) -> Vec<Event> {
        let begun = self
            .shape
            .response("in_progress", Vec::new(), Value::Null, Value::Null);
        let item = self.shape.message("in_progress", None);
        let mut part = self.place();
        part["part"] = Shape::part("");
        vec![
            self.event("response.created", json!({ "response": begun })),
            self.event("response.in_progress", json!({ "response": begun })),
            self.event(
                "response.output_item.added",
                json!({ "output_index": 0, "item": item }),
            ),
            self.event("response.content_part.added", part),
        ]
    }

    /// More text of the answer.
    pub fn delta(&mut self, text: &str) -> Event {
        self.text.push_str(text);
        let mut body = self.place();
        body["delta"] = json!(text);
        body["logprobs"] = json!([]);
        self.event("response.output_text.delta", body)
    }

    /// The answer is whole: what was sent is what the run stored.
    pub fn completed(&mut self, spent: &Spent) -> Vec<Event> {
        let text = self.text.clone();
        let mut done = self.place();
        done["text"] = json!(text);
        done["logprobs"] = json!([]);
        let mut part = self.place();
        part["part"] = Shape::part(&text);
        let item = self.shape.message("completed", Some(&text));
        let whole = self.shape.completed_with(&text, usage(spent));
        vec![
            self.event("response.output_text.done", done),
            self.event("response.content_part.done", part),
            self.event(
                "response.output_item.done",
                json!({ "output_index": 0, "item": item }),
            ),
            self.event("response.completed", json!({ "response": whole })),
        ]
    }

    /// The run gave no answer, or not the one that was being sent. Whatever
    /// text went out is not offered again as output.
    pub fn failed(&mut self, message: &str) -> Event {
        let failed = self.shape.response(
            "failed",
            Vec::new(),
            Value::Null,
            json!({ "code": "server_error", "message": message }),
        );
        self.event("response.failed", json!({ "response": failed }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(body: Value) -> ResponsesRequest {
        serde_json::from_value(body).unwrap()
    }

    fn roles_and_texts(body: Value) -> Vec<(String, String)> {
        messages(&request(body))
            .unwrap()
            .into_iter()
            .map(|message| (message.role, message.content.as_str().unwrap().to_owned()))
            .collect()
    }

    fn why(body: Value) -> String {
        match messages(&request(body)) {
            Err(Error::Invalid(message)) => message,
            other => panic!("{other:?}"),
        }
    }

    fn app() -> PublishedApp {
        PublishedApp {
            id: "app".into(),
            workflow_id: "w".into(),
            workspace_id: "default".into(),
            slug: "desk".into(),
            title: "Desk".into(),
            description: String::new(),
            mode: "chat".into(),
            input_schema: json!({}),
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

    fn spent() -> Spent {
        Spent {
            prompt_tokens: 12,
            completion_tokens: 5,
            ..Spent::default()
        }
    }

    #[test]
    fn input_becomes_the_messages_a_workflow_takes() {
        assert_eq!(
            roles_and_texts(json!({"model": "desk", "input": "Hello"})),
            [("user".to_owned(), "Hello".to_owned())]
        );
        // Instructions lead, as the system's word.
        assert_eq!(
            roles_and_texts(
                json!({"model": "desk", "instructions": "Be brief.", "input": [
                    {"role": "user", "content": "First"},
                    {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Reply"}]},
                    {"role": "developer", "content": [{"type": "input_text", "text": "a"}, {"type": "input_text", "text": "b"}]},
                    {"role": "user", "content": [{"type": "input_text", "text": "Second"}]},
                ]})
            ),
            [
                ("system".to_owned(), "Be brief.".to_owned()),
                ("user".to_owned(), "First".to_owned()),
                ("assistant".to_owned(), "Reply".to_owned()),
                ("developer".to_owned(), "a\nb".to_owned()),
                ("user".to_owned(), "Second".to_owned()),
            ]
        );
        // Blank instructions and empty lists of what is not offered are as if absent.
        assert_eq!(
            roles_and_texts(json!({"model": "desk", "instructions": "  ", "input": "Hi",
                "tools": [], "previous_response_id": null, "conversation": null,
                "background": false, "temperature": 0.2, "store": true, "metadata": {"a": "b"}})),
            [("user".to_owned(), "Hi".to_owned())]
        );
    }

    #[test]
    fn what_a_workflow_cannot_honour_is_refused() {
        for (body, word) in [
            (json!({"model": "desk"}), "input must be"),
            (json!({"model": "desk", "input": 7}), "input must be"),
            (
                json!({"model": "desk", "input": ""}),
                "user message with text",
            ),
            (
                json!({"model": "desk", "input": []}),
                "user message with text",
            ),
            (
                json!({"model": "desk", "input": [{"role": "assistant", "content": "x"}]}),
                "user message with text",
            ),
            (
                json!({"model": "desk", "input": ["hi"]}),
                "must be an object",
            ),
            (
                json!({"model": "desk", "input": [{"role": "tool", "content": "x"}]}),
                "needs a role",
            ),
            (
                json!({"model": "desk", "input": [{"role": "user"}]}),
                "needs content",
            ),
            (
                json!({"model": "desk", "input": [{"type": "function_call_output", "call_id": "c", "output": "x"}]}),
                "input item type function_call_output is not supported",
            ),
            (
                json!({"model": "desk", "input": [{"role": "user", "content": [{"type": "input_image", "image_url": "data:x"}]}]}),
                "input part type input_image is not supported",
            ),
            (
                json!({"model": "desk", "input": [{"role": "user", "content": [{"text": "x"}]}]}),
                "needs a type",
            ),
            (
                json!({"model": "desk", "input": [{"role": "user", "content": [{"type": "input_text"}]}]}),
                "needs a text",
            ),
            (
                json!({"model": "desk", "input": "x", "tools": [{"type": "web_search"}]}),
                "tools are not supported",
            ),
            (
                json!({"model": "desk", "input": "x", "previous_response_id": "resp_1"}),
                "responses are not stored",
            ),
            (
                json!({"model": "desk", "input": "x", "conversation": {"id": "conv_1"}}),
                "responses are not stored",
            ),
            (
                json!({"model": "desk", "input": "x", "prompt": {"id": "pmpt_1"}}),
                "prompt templates",
            ),
            (
                json!({"model": "desk", "input": "x", "background": true}),
                "background",
            ),
        ] {
            let said = why(body.clone());
            assert!(said.contains(word), "{body}: {said}");
        }
        let many: Vec<Value> = (0..=MAX_ITEMS)
            .map(|_| json!({"role": "user", "content": "x"}))
            .collect();
        assert!(why(json!({"model": "desk", "input": many})).contains("more than 200 items"));
    }

    fn run(text: &str) -> RunView {
        serde_json::from_value(json!({
            "id": 41, "workflow_id": "w", "revision": 1, "state": "succeeded", "created_ms": 1,
            "finished_ms": 2, "replay_of": null, "input": {}, "output": {"answer": {"reply": text}}, "steps": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_finished_run_is_one_response_with_one_message() {
        let shape = Shape::new(&app(), 41, 1_700_000_123_456, Some("Be brief.".into()));
        let whole = shape.completed(&run("Hello there."), &spent());
        assert_eq!(whole["id"], json!("resp_reddington_41"));
        assert_eq!(whole["object"], json!("response"));
        assert_eq!(whole["created_at"], json!(1_700_000_123_i64));
        assert_eq!(whole["status"], json!("completed"));
        assert_eq!(whole["model"], json!("reddington/desk"));
        assert_eq!(whole["instructions"], json!("Be brief."));
        assert_eq!(whole["error"], Value::Null);
        assert_eq!(whole["reddington_run_id"], json!(41));
        assert_eq!(
            whole["output"],
            json!([{"id": "msg_reddington_41", "type": "message", "status": "completed", "role": "assistant",
                "content": [{"type": "output_text", "text": "Hello there.", "annotations": []}]}])
        );
        assert_eq!(
            whole["usage"],
            json!({"input_tokens": 12, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 5,
                "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 17})
        );
        // Nothing of the caller's to choose, and nothing kept to come back to.
        assert_eq!(whole["tools"], json!([]));
        assert_eq!(whole["tool_choice"], json!("none"));
        assert_eq!(whole["store"], json!(false));
    }

    #[test]
    fn a_stream_is_numbered_and_ends_with_the_whole_response() {
        let mut events = Events::new(Shape::new(&app(), 41, 1_700_000_123_456, None));
        let mut all = events.open();
        all.push(events.delta("Hello"));
        all.push(events.delta(" there."));
        all.extend(events.completed(&spent()));
        let kinds: Vec<&str> = all.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [
                "response.created",
                "response.in_progress",
                "response.output_item.added",
                "response.content_part.added",
                "response.output_text.delta",
                "response.output_text.delta",
                "response.output_text.done",
                "response.content_part.done",
                "response.output_item.done",
                "response.completed",
            ]
        );
        for (at, (kind, body)) in all.iter().enumerate() {
            assert_eq!(body["type"], json!(kind));
            assert_eq!(body["sequence_number"], json!(at));
        }
        assert_eq!(all[0].1["response"]["status"], json!("in_progress"));
        assert_eq!(all[0].1["response"]["output"], json!([]));
        assert_eq!(all[0].1["response"]["usage"], Value::Null);
        assert_eq!(all[2].1["item"]["content"], json!([]));
        assert_eq!(all[2].1["item"]["status"], json!("in_progress"));
        assert_eq!(all[3].1["part"]["text"], json!(""));
        for delta in &all[4..6] {
            assert_eq!(delta.1["item_id"], json!("msg_reddington_41"));
            assert_eq!(delta.1["output_index"], json!(0));
            assert_eq!(delta.1["content_index"], json!(0));
            assert_eq!(delta.1["logprobs"], json!([]));
        }
        assert_eq!(all[4].1["delta"], json!("Hello"));
        assert_eq!(all[6].1["text"], json!("Hello there."));
        assert_eq!(all[7].1["part"]["text"], json!("Hello there."));
        assert_eq!(all[8].1["item"]["status"], json!("completed"));
        // The last event carries what the plain answer would have been.
        let shape = Shape::new(&app(), 41, 1_700_000_123_456, None);
        assert_eq!(
            all[9].1["response"],
            shape.completed(&run("Hello there."), &spent())
        );
    }

    #[test]
    fn a_stream_that_fails_does_not_offer_what_it_sent_as_the_answer() {
        let mut events = Events::new(Shape::new(&app(), 41, 0, None));
        events.open();
        events.delta("Half an ans");
        let (kind, body) = events.failed("run 41 ended in dead_letter");
        assert_eq!(kind, "response.failed");
        assert_eq!(body["sequence_number"], json!(5));
        assert_eq!(body["response"]["status"], json!("failed"));
        assert_eq!(body["response"]["output"], json!([]));
        assert_eq!(
            body["response"]["error"],
            json!({"code": "server_error", "message": "run 41 ended in dead_letter"})
        );
        assert_eq!(body["response"]["reddington_run_id"], json!(41));
    }
}
