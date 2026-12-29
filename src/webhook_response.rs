//! What a webhook answers with. A `respond` step of a transform node writes a
//! `webhook_response` object into its output; a webhook whose trigger waits
//! for one turns that object into the HTTP reply. Nothing here touches the
//! network or the store.
use crate::model::{Error, Payload, Result, valid_text};
use crate::model_providers::contains_secret_material;
use crate::workspace_vars::interpolate;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The output key a `respond` step writes and a webhook reads.
pub const RESPONSE_KEY: &str = "webhook_response";
pub const MAX_HEADERS: usize = 16;
const MAX_HEADER_NAME: usize = 64;
const MAX_HEADER_TEMPLATE: usize = 512;
const MAX_HEADER_VALUE: usize = 1024;

/// When a webhook answers its caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseMode {
    /// When the run ends, with a summary of it. What every webhook did before.
    #[default]
    RunSummary,
    /// At once, with the id of the run that was queued.
    Immediately,
    /// When a `respond` step finishes, with what that step wrote.
    RespondNode,
    /// As server-sent events: the text of the answer while the model writes
    /// it, then the summary of the run.
    Stream,
}

impl ResponseMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunSummary => "run_summary",
            Self::Immediately => "immediately",
            Self::RespondNode => "respond_node",
            Self::Stream => "stream",
        }
    }
}

/// How the body of a reply is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseType {
    #[default]
    Json,
    Text,
    Html,
    /// A file of the workspace's File Vault, sent as it is stored.
    File,
}

impl ResponseType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Text => "text",
            Self::Html => "html",
            Self::File => "file",
        }
    }

    /// The type a body written by the step is sent as. A file is sent as the
    /// type it was stored with, which `file_headers` reads.
    pub fn mime(self) -> &'static str {
        match self {
            Self::Json => "application/json",
            Self::Text => "text/plain; charset=utf-8",
            Self::Html => "text/html; charset=utf-8",
            Self::File => OCTET_STREAM,
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "json" => Some(Self::Json),
            "text" => Some(Self::Text),
            "html" => Some(Self::Html),
            "file" => Some(Self::File),
            _ => None,
        }
    }
}

const OCTET_STREAM: &str = "application/octet-stream";

/// The types a browser is let show in place when the step asks for it. Any
/// other file is handed over as a download, whatever the step asks: a page,
/// an SVG or a script stored in the vault is never opened on this address.
const SHOWN_IN_PLACE: [&str; 6] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "application/pdf",
    "text/plain",
];

/// The file a `respond` step answers with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyFile {
    pub id: String,
    /// Asked to be shown in place and not saved; honoured for a few types.
    pub inline: bool,
}

/// `Content-Type` and `Content-Disposition` for a stored file.
pub fn file_headers(filename: &str, stored_type: &str, inline: bool) -> (String, String) {
    let token = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&byte))
    };
    // The type without its parameters, when it reads as one.
    let essence = stored_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let kind = match essence.split_once('/') {
        Some((major, minor)) if token(major) && token(minor) => essence,
        _ => OCTET_STREAM.to_owned(),
    };
    let shown = inline && SHOWN_IN_PLACE.contains(&kind.as_str());
    // A name every client reads, and the name as it is for the ones that
    // read the second form.
    let plain: String = filename
        .chars()
        .map(|character| match character {
            'a'..='z' | 'A'..='Z' | '0'..='9' | ' ' | '.' | '_' | '-' | '(' | ')' => character,
            _ => '_',
        })
        .collect();
    let plain = match plain.trim() {
        "" => "file",
        name => name,
    };
    let mut disposition = format!(
        "{}; filename=\"{plain}\"",
        if shown { "inline" } else { "attachment" }
    );
    if plain != filename && !filename.trim().is_empty() {
        disposition.push_str("; filename*=UTF-8''");
        for byte in filename.bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                    disposition.push(byte as char);
                }
                _ => disposition.push_str(&format!("%{byte:02X}")),
            }
        }
    }
    let kind = if kind == "text/plain" {
        "text/plain; charset=utf-8".to_owned()
    } else {
        kind
    };
    (kind, disposition)
}

pub fn valid_status(code: u16) -> bool {
    (200..=599).contains(&code)
}

/// Headers the server sets itself, hop-by-hop headers, and the ones that would
/// let a reply act on the Studio's own origin.
fn reserved_header(lowered: &str) -> bool {
    matches!(
        lowered,
        "content-type"
            | "content-length"
            | "cache-control"
            | "content-security-policy"
            | "content-security-policy-report-only"
            | "x-content-type-options"
            | "set-cookie"
            | "set-cookie2"
            | "transfer-encoding"
            | "connection"
            | "keep-alive"
            | "upgrade"
            | "host"
            | "te"
            | "trailer"
            | "date"
            | "server"
            | "www-authenticate"
            | "access-control-allow-credentials"
            | "clear-site-data"
            | "service-worker-allowed"
    ) || lowered.starts_with("proxy-")
        || lowered.starts_with("sec-")
}

pub fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_HEADER_NAME
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !reserved_header(&name.to_ascii_lowercase())
}

/// The headers of a `respond` step as they are written in the workflow.
pub fn validate_headers(headers: &BTreeMap<String, String>) -> Result<()> {
    if headers.len() > MAX_HEADERS {
        return Err(Error::Invalid(format!(
            "respond takes at most {MAX_HEADERS} headers"
        )));
    }
    let mut seen = Vec::new();
    for (name, value) in headers {
        let lowered = name.to_ascii_lowercase();
        if !valid_header_name(name) || seen.contains(&lowered) {
            return Err(Error::Invalid(format!(
                "respond cannot set the header {name}"
            )));
        }
        seen.push(lowered);
        if !valid_text(value, MAX_HEADER_TEMPLATE, false) || contains_secret_material(value) {
            return Err(Error::Invalid(format!(
                "the value of header {name} is empty, too long, or contains secret material"
            )));
        }
    }
    Ok(())
}

fn header_value_ok(lowered_name: &str, value: &str) -> bool {
    let printable = !value.is_empty()
        && value.len() <= MAX_HEADER_VALUE
        && value.bytes().all(|byte| (0x20..0x7f).contains(&byte));
    // A redirect goes to a web address, never to a script or a local scheme.
    let target_ok =
        lowered_name != "location" || value.starts_with("https://") || value.starts_with("http://");
    printable && target_ok && !contains_secret_material(value)
}

/// The `webhook_response` object of a `respond` step: status, type, headers
/// with their placeholders filled in, and the body when there is one.
pub fn build(
    status: u16,
    kind: ResponseType,
    headers: Option<&BTreeMap<String, String>>,
    body: Option<Value>,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Value> {
    let mut rendered = Map::new();
    for (name, template) in headers.into_iter().flatten() {
        let value = interpolate(template, vars, input)?;
        let value = value.trim();
        if !header_value_ok(&name.to_ascii_lowercase(), value) {
            return Err(Error::Invalid(format!(
                "respond could not write the header {name}"
            )));
        }
        rendered.insert(name.clone(), json!(value));
    }
    let mut response = Map::new();
    response.insert("status".into(), json!(status));
    response.insert("content_type".into(), json!(kind.as_str()));
    response.insert("headers".into(), Value::Object(rendered));
    if let Some(body) = body {
        response.insert("body".into(), body);
    }
    Ok(Value::Object(response))
}

/// What `build_file` says of a `file_id` that gave no id.
pub const NO_FILE_ID: &str = "respond with a file: file_id did not give the id of a file";

/// The `webhook_response` object of a `respond` step that answers with a
/// file: the file is named, not carried. Its bytes are read when the reply
/// is sent.
pub fn build_file(
    status: u16,
    headers: Option<&BTreeMap<String, String>>,
    file_id: &str,
    inline: bool,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Value> {
    let id = interpolate(file_id, vars, input)?;
    let id = id.trim();
    if !crate::model::valid_id(id) {
        return Err(Error::Invalid(NO_FILE_ID.into()));
    }
    let mut response = build(status, ResponseType::File, headers, None, vars, input)?;
    response["file"] = json!({ "id": id, "inline": inline });
    Ok(response)
}

/// Whether `id` stands, as a text of its own, in what the caller of a webhook
/// sent: its query, its headers or its body, at any depth. File ids are made
/// from the time and a count and can be guessed, so a step that answered with
/// whatever id its caller named would hand over any file of the workspace.
/// This catches an id passed along as it came, through any number of steps;
/// it does not catch one put together from parts.
pub fn named_by_caller(run_input: &Payload, id: &str) -> bool {
    fn holds(value: &Value, id: &str) -> bool {
        match value {
            Value::String(text) => text.trim() == id,
            Value::Array(items) => items.iter().any(|item| holds(item, id)),
            Value::Object(map) => map
                .iter()
                .any(|(key, item)| key.trim() == id || holds(item, id)),
            _ => false,
        }
    }
    run_input
        .get("webhook")
        .is_some_and(|request| holds(request, id))
}

/// The id of the file a step's output answers with, when it answers with one.
pub fn file_of(output: &Payload) -> Option<String> {
    reply_from(output)?.file.map(|file| file.id)
}

/// An HTTP reply ready to send.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub content_type: Option<&'static str>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The file to send in place of a body, read when the reply is sent.
    pub file: Option<ReplyFile>,
}

/// Reads the `webhook_response` object of a step's output. Everything is
/// checked again: the object was stored, and a pinned step can hold anything.
pub fn reply_from(output: &Payload) -> Option<Reply> {
    let response = output.get(RESPONSE_KEY)?.as_object()?;
    let status = response
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .filter(|code| valid_status(*code))?;
    let kind = match response.get("content_type") {
        None => ResponseType::Json,
        Some(value) => ResponseType::parse(value.as_str()?)?,
    };
    let mut headers = Vec::new();
    if let Some(Value::Object(map)) = response.get("headers") {
        if map.len() > MAX_HEADERS {
            return None;
        }
        for (name, value) in map {
            let value = value.as_str()?;
            if !valid_header_name(name) || !header_value_ok(&name.to_ascii_lowercase(), value) {
                return None;
            }
            headers.push((name.clone(), value.to_owned()));
        }
    }
    // 204 and 304 carry no body, whatever the step wrote.
    let bodiless = matches!(status, 204 | 304);
    if kind == ResponseType::File {
        // A file reply that names no file is not one.
        let named = response.get("file")?.as_object()?;
        let id = named
            .get("id")?
            .as_str()
            .filter(|id| crate::model::valid_id(id))?;
        let inline = match named.get("inline") {
            None => false,
            Some(value) => value.as_bool()?,
        };
        return Some(Reply {
            status,
            content_type: None,
            headers,
            body: Vec::new(),
            file: (!bodiless).then(|| ReplyFile {
                id: id.to_owned(),
                inline,
            }),
        });
    }
    let body = match response.get("body").filter(|_| !bodiless) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::String(text)) if kind != ResponseType::Json => text.clone().into_bytes(),
        Some(other) => serde_json::to_vec(other).ok()?,
    };
    Some(Reply {
        status,
        content_type: (!body.is_empty()).then(|| kind.mime()),
        headers,
        body,
        file: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn payload(value: Value) -> Payload {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_response_is_built_and_read_back() {
        let input = payload(json!({"order": {"id": "A-17", "url": "https://example.com/o/A-17"}}));
        let set = headers(&[
            ("Location", "{{input.order.url}}"),
            ("X-Order", "{{input.order.id}}"),
        ]);
        let built = build(
            303,
            ResponseType::Json,
            Some(&set),
            Some(json!({"id": "A-17"})),
            &BTreeMap::new(),
            &input,
        )
        .unwrap();
        assert_eq!(
            built,
            json!({"status": 303, "content_type": "json", "body": {"id": "A-17"},
                   "headers": {"Location": "https://example.com/o/A-17", "X-Order": "A-17"}})
        );
        let reply = reply_from(&payload(json!({ "webhook_response": built }))).unwrap();
        assert_eq!(reply.status, 303);
        assert_eq!(reply.content_type, Some("application/json"));
        assert_eq!(reply.body, br#"{"id":"A-17"}"#);
        assert_eq!(
            reply.headers,
            [
                (
                    "Location".to_owned(),
                    "https://example.com/o/A-17".to_owned()
                ),
                ("X-Order".to_owned(), "A-17".to_owned())
            ]
        );
    }

    #[test]
    fn text_and_html_are_sent_as_written_and_json_text_is_quoted() {
        let reply = |kind: &str, body: Value| {
            reply_from(&payload(
                json!({"webhook_response": {"status": 200, "content_type": kind, "body": body}}),
            ))
            .unwrap()
        };
        let text = reply("text", json!("olá"));
        assert_eq!(
            (text.content_type, text.body.as_slice()),
            (Some("text/plain; charset=utf-8"), "olá".as_bytes())
        );
        let html = reply("html", json!("<h1>ok</h1>"));
        assert_eq!(
            (html.content_type, html.body.as_slice()),
            (Some("text/html; charset=utf-8"), &b"<h1>ok</h1>"[..])
        );
        assert_eq!(reply("json", json!("olá")).body, "\"olá\"".as_bytes());
        // Something that is not text is written as JSON even in a text reply.
        assert_eq!(reply("text", json!([1, 2])).body, b"[1,2]");
        // No body: no content type either.
        let empty = reply_from(&payload(json!({"webhook_response": {"status": 202}}))).unwrap();
        assert_eq!(
            (empty.status, empty.content_type, empty.body.len()),
            (202, None, 0)
        );
        let gone = reply_from(&payload(
            json!({"webhook_response": {"status": 204, "body": {"a": 1}}}),
        ))
        .unwrap();
        assert_eq!((gone.content_type, gone.body.len()), (None, 0));
    }

    #[test]
    fn headers_that_act_on_the_studio_or_the_connection_are_refused() {
        for name in [
            "Set-Cookie",
            "set-cookie",
            "Content-Type",
            "Content-Length",
            "Content-Security-Policy",
            "X-Content-Type-Options",
            "Cache-Control",
            "Transfer-Encoding",
            "Connection",
            "Host",
            "Proxy-Authenticate",
            "Sec-Fetch-Site",
            "WWW-Authenticate",
            "Access-Control-Allow-Credentials",
            "Clear-Site-Data",
            "Service-Worker-Allowed",
            "",
            "X Bad",
            "X:Bad",
            "X\r\nInjected",
        ] {
            assert!(!valid_header_name(name), "{name}");
            assert!(
                validate_headers(&headers(&[(name, "v")])).is_err(),
                "{name}"
            );
        }
        for name in [
            "Location",
            "X-Request-Id",
            "Access-Control-Allow-Origin",
            "Retry-After",
        ] {
            assert!(valid_header_name(name), "{name}");
        }
        // The same header twice, in two spellings.
        assert!(validate_headers(&headers(&[("X-A", "1"), ("x-a", "2")])).is_err());
        let many: Vec<(String, String)> = (0..17)
            .map(|n| (format!("X-{n}"), "v".to_owned()))
            .collect();
        assert!(validate_headers(&many.into_iter().collect()).is_err());
        let key = format!("sk-{}", "a1B2".repeat(6));
        assert!(validate_headers(&headers(&[("X-Key", &key)])).is_err());
        assert!(validate_headers(&headers(&[("X-A", "")])).is_err());
        assert!(validate_headers(&headers(&[("X-A", "two\nlines")])).is_err());
    }

    #[test]
    fn a_header_filled_from_the_payload_is_checked_when_it_is_written() {
        let write = |template: &str, value: Value| {
            let input = payload(json!({ "v": value }));
            let name = if template.starts_with("loc:") {
                "Location"
            } else {
                "X-V"
            };
            let template = template.trim_start_matches("loc:");
            build(
                200,
                ResponseType::Json,
                Some(&headers(&[(name, template)])),
                None,
                &BTreeMap::new(),
                &input,
            )
        };
        assert!(write("{{input.v}}", json!("plain")).is_ok());
        // A line break would start another header.
        assert!(write("{{input.v}}", json!("a\r\nSet-Cookie: x=1")).is_err());
        assert!(write("{{input.v}}", json!("ação")).is_err());
        assert!(write("{{input.v}}", json!("")).is_err());
        assert!(write("{{input.v}}", json!("x".repeat(1025))).is_err());
        assert!(write("{{input.v}}", json!(format!("sk-{}", "a1B2".repeat(6)))).is_err());
        assert!(write("loc:{{input.v}}", json!("https://example.com/next")).is_ok());
        for target in [
            "javascript:alert(1)",
            "data:text/html,x",
            "//example.com",
            "/relative",
            "file:///etc/passwd",
        ] {
            assert!(write("loc:{{input.v}}", json!(target)).is_err(), "{target}");
        }
    }

    #[test]
    fn a_stored_response_that_is_not_one_is_not_sent() {
        let read = |response: Value| reply_from(&payload(json!({ "webhook_response": response })));
        assert!(reply_from(&payload(json!({"other": 1}))).is_none());
        for bad in [
            json!("text"),
            json!({}),
            json!({"status": 99}),
            json!({"status": 600}),
            json!({"status": "200"}),
            json!({"status": 200, "content_type": "xml"}),
            json!({"status": 200, "headers": {"Set-Cookie": "a=b"}}),
            json!({"status": 200, "headers": {"X-A": 5}}),
            json!({"status": 200, "headers": {"X-A": "a\r\nb"}}),
            json!({"status": 302, "headers": {"Location": "javascript:alert(1)"}}),
        ] {
            assert!(read(bad.clone()).is_none(), "{bad}");
        }
        assert!(read(json!({"status": 200})).is_some());
    }

    #[test]
    fn the_modes_have_the_names_a_document_uses() {
        for (mode, name) in [
            (ResponseMode::RunSummary, "run_summary"),
            (ResponseMode::Immediately, "immediately"),
            (ResponseMode::RespondNode, "respond_node"),
            (ResponseMode::Stream, "stream"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), json!(name));
            assert_eq!(mode.as_str(), name);
        }
        assert_eq!(ResponseMode::default(), ResponseMode::RunSummary);
        assert!(serde_json::from_value::<ResponseMode>(json!("last_node")).is_err());
        assert!(valid_status(200) && valid_status(599) && !valid_status(199) && !valid_status(600));
    }

    #[test]
    fn a_file_response_names_its_file_and_carries_no_body() {
        let input = payload(json!({"report": {"file_id": "file-9f2c"}, "name": "Q3"}));
        let set = headers(&[("X-Report", "{{input.name}}")]);
        let built = build_file(
            200,
            Some(&set),
            " {{input.report.file_id}} ",
            true,
            &BTreeMap::new(),
            &input,
        )
        .unwrap();
        assert_eq!(
            built,
            json!({"status": 200, "content_type": "file", "headers": {"X-Report": "Q3"},
                   "file": {"id": "file-9f2c", "inline": true}})
        );
        let output = payload(json!({ "webhook_response": built }));
        let reply = reply_from(&output).unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.content_type, None);
        assert!(reply.body.is_empty());
        assert_eq!(reply.headers, [("X-Report".to_owned(), "Q3".to_owned())]);
        assert_eq!(
            reply.file,
            Some(ReplyFile {
                id: "file-9f2c".into(),
                inline: true
            })
        );
        assert_eq!(file_of(&output).as_deref(), Some("file-9f2c"));
        // An id written as it is, and not shown in place unless asked.
        let plain = build_file(201, None, "abc_123", false, &BTreeMap::new(), &input).unwrap();
        assert_eq!(plain["file"], json!({"id": "abc_123", "inline": false}));
        // What gives no id is refused when the step runs.
        for nothing in [
            "{{input.missing}}",
            "",
            "  ",
            "a b",
            "../etc",
            "a/b",
            &"x".repeat(65),
        ] {
            let refused = build_file(200, None, nothing, false, &BTreeMap::new(), &input);
            assert!(
                matches!(&refused, Err(Error::Invalid(said)) if said == NO_FILE_ID),
                "{nothing:?}: {refused:?}"
            );
        }
        // A reply written by a step that sends text answers with no file.
        let text = build(
            200,
            ResponseType::Text,
            None,
            Some(json!("hello")),
            &BTreeMap::new(),
            &input,
        )
        .unwrap();
        assert_eq!(file_of(&payload(json!({ "webhook_response": text }))), None);
    }

    #[test]
    fn a_stored_file_response_that_names_no_file_is_not_sent() {
        let read = |response: Value| reply_from(&payload(json!({ "webhook_response": response })));
        for bad in [
            json!({"status": 200, "content_type": "file"}),
            json!({"status": 200, "content_type": "file", "file": "abc"}),
            json!({"status": 200, "content_type": "file", "file": {}}),
            json!({"status": 200, "content_type": "file", "file": {"id": 7}}),
            json!({"status": 200, "content_type": "file", "file": {"id": "../secret"}}),
            json!({"status": 200, "content_type": "file", "file": {"id": ""}}),
            json!({"status": 200, "content_type": "file", "file": {"id": "abc", "inline": "yes"}}),
        ] {
            assert!(read(bad.clone()).is_none(), "{bad}");
        }
        let file = json!({"id": "abc"});
        let sent = read(json!({"status": 200, "content_type": "file", "file": file})).unwrap();
        assert_eq!(
            sent.file,
            Some(ReplyFile {
                id: "abc".into(),
                inline: false
            })
        );
        // A body beside the file is not sent: the file is the answer.
        let both = read(json!({"status": 200, "content_type": "file", "file": file, "body": "x"}))
            .unwrap();
        assert!(both.body.is_empty() && both.file.is_some());
        // 204 and 304 carry nothing, a file included.
        for status in [204, 304] {
            let none =
                read(json!({"status": status, "content_type": "file", "file": file})).unwrap();
            assert_eq!((none.file, none.body.len()), (None, 0), "{status}");
        }
        // A file named beside another type is not read.
        let json =
            read(json!({"status": 200, "content_type": "json", "file": file, "body": 1})).unwrap();
        assert_eq!((json.file, json.body), (None, b"1".to_vec()));
    }

    #[test]
    fn a_file_is_handed_over_as_a_download_unless_it_is_safe_to_show() {
        let attachment = |name: &str| format!("attachment; filename=\"{name}\"");
        assert_eq!(
            file_headers("report.pdf", "application/pdf", false),
            ("application/pdf".to_owned(), attachment("report.pdf"))
        );
        // Asked to be shown in place: the few types a browser may show.
        for (kind, sent) in [
            ("image/png", "image/png"),
            ("IMAGE/JPEG", "image/jpeg"),
            ("image/gif", "image/gif"),
            ("image/webp", "image/webp"),
            ("application/pdf", "application/pdf"),
            ("text/plain; charset=latin1", "text/plain; charset=utf-8"),
        ] {
            let (content_type, disposition) = file_headers("a.bin", kind, true);
            assert_eq!(content_type, sent, "{kind}");
            assert_eq!(disposition, "inline; filename=\"a.bin\"", "{kind}");
        }
        // Anything a browser would run or lay out as a page is a download, asked or not.
        for kind in [
            "text/html",
            "text/html; charset=utf-8",
            "image/svg+xml",
            "application/xhtml+xml",
            "text/xml",
            "application/javascript",
            "text/css",
            "application/json",
            "text/csv",
            "application/zip",
        ] {
            let (content_type, disposition) = file_headers("page", kind, true);
            assert!(
                disposition.starts_with("attachment; "),
                "{kind}: {disposition}"
            );
            assert_eq!(content_type, kind.split(';').next().unwrap(), "{kind}");
        }
        // A stored type that does not read as one is sent as bytes.
        for kind in [
            "",
            "pdf",
            "text/",
            "/plain",
            "text/pl ain",
            "text/html\r\nX-A: b",
            "a/b/c d",
        ] {
            assert_eq!(
                file_headers("x", kind, true),
                ("application/octet-stream".to_owned(), attachment("x")),
                "{kind:?}"
            );
        }
        // The name: one every client reads, and the name as it is for the rest.
        assert_eq!(
            file_headers("relatório \"final\".pdf", "application/pdf", false).1,
            "attachment; filename=\"relat_rio _final_.pdf\"; filename*=UTF-8''relat%C3%B3rio%20%22final%22.pdf"
        );
        assert_eq!(
            file_headers("a\r\nSet-Cookie: x=1", "text/plain", false).1,
            "attachment; filename=\"a__Set-Cookie_ x_1\"; filename*=UTF-8''a%0D%0ASet-Cookie%3A%20x%3D1"
        );
        assert_eq!(file_headers("", "text/plain", false).1, attachment("file"));
        assert_eq!(
            file_headers("   ", "text/plain", false).1,
            attachment("file")
        );
        // Every header written is one a header may hold.
        for name in ["relatório.pdf", "a\"b", "a\\b", "\u{7f}\u{0}", "名前.png"] {
            let (kind, disposition) = file_headers(name, "image/png", true);
            assert!(
                kind.bytes()
                    .chain(disposition.bytes())
                    .all(|byte| (32..127).contains(&byte))
            );
        }
    }

    #[test]
    fn an_id_the_caller_wrote_is_told_from_one_the_workflow_found() {
        let run = payload(json!({
            "webhook": {"path": "report", "method": "POST",
                        "headers": {"x-file": " file-1-3 "},
                        "query": {"f": "file-1-4", "n": 7},
                        "body": {"a": {"b": [{"c": "file-1-5"}, "file-1-6", null, true]},
                                 "file-1-7": "as a key"}},
            "input": {"f": "file-1-4"},
            "f": "file-1-4",
            "found": "file-2-1"
        }));
        for sent in [
            "file-1-3", "file-1-4", "file-1-5", "file-1-6", "file-1-7", "POST", "report",
        ] {
            assert!(named_by_caller(&run, sent), "{sent}");
        }
        // Not sent: found by a step, part of what was sent, or another letter case.
        for found in ["file-2-1", "file-1", "file-1-44", "FILE-1-4", "7", ""] {
            assert!(!named_by_caller(&run, found), "{found:?}");
        }
        // A run that no webhook started has no caller.
        assert!(!named_by_caller(
            &payload(json!({"f": "file-1-4"})),
            "file-1-4"
        ));
        assert!(!named_by_caller(
            &payload(json!({"webhook": "file-1-4x"})),
            "file-1-4"
        ));
        assert!(named_by_caller(
            &payload(json!({"webhook": "file-1-4"})),
            "file-1-4"
        ));
    }

    #[test]
    fn the_file_type_has_the_name_a_document_uses() {
        assert_eq!(
            serde_json::to_value(ResponseType::File).unwrap(),
            json!("file")
        );
        assert_eq!(ResponseType::parse("file"), Some(ResponseType::File));
        assert_eq!(ResponseType::File.as_str(), "file");
    }
}
