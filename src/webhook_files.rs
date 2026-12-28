//! Files that arrive on a webhook: a form with files, or a body that is one file.
//!
//! A webhook trigger with `options.files` takes a `multipart/form-data` body
//! (the text fields become the body's fields, the file parts become files)
//! and a body of another type that is not JSON, text or a form (the whole
//! body becomes one file). The files are put into the File Vault of the
//! workflow's workspace by the caller of this module; here the body is only
//! read. A trigger without the option reads its body as before.

use crate::file_receipts::{Hold, Origin};
use crate::model::{Error, Result};
use crate::workspace_files::{MAX_FILE_BYTES, sanitize_filename};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

/// How many files one call may bring.
pub const MAX_FILES: usize = 4;
/// How many parts a form may have, files and fields together.
pub const MAX_PARTS: usize = 32;
/// What a text field may hold.
pub const MAX_FIELD_BYTES: usize = 16 * 1024;
/// What the text fields of one form may hold together. A trigger's input
/// is a payload of up to 64 KiB and holds the body three times (its fields
/// at the top, under `input` and under `webhook`), so a form's text is a
/// quarter of that.
pub const MAX_FIELDS_BYTES: usize = 16 * 1024;
/// What the body of a call to a webhook that takes files may weigh: one
/// file at its largest and room for a form around it.
pub const BODY_LIMIT: usize = MAX_FILE_BYTES + 2 * 1024 * 1024;
/// What the body of any other webhook call may weigh, as before.
pub const PLAIN_BODY_LIMIT: usize = 64 * 1024;
/// The keys of the body the server writes when files arrive. A form field
/// of one of these names is not handed on: a caller cannot name a file.
pub const RESERVED: [&str; 2] = ["attachments", "file_id"];

/// Calls whose bodies are in memory now.
static IN_MEMORY: AtomicUsize = AtomicUsize::new(0);

/// Room in memory for the body of one call to a webhook that takes files,
/// held from before the body is read until its files are stored. A body is
/// up to [`BODY_LIMIT`] and is held about three times over while it is
/// read apart, so the calls held at once are counted.
#[derive(Debug)]
pub struct Room(());

impl Room {
    /// Room for one more call, unless `at_once` are held already.
    pub fn take(at_once: usize) -> Option<Self> {
        IN_MEMORY
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
                (held < at_once).then_some(held + 1)
            })
            .ok()
            .map(|_| Self(()))
    }

    /// How many calls hold room now.
    pub fn held() -> usize {
        IN_MEMORY.load(Ordering::SeqCst)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        IN_MEMORY.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A file as it arrived, before it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incoming {
    /// The form field it came in, or `data` for a body that is one file.
    pub field: String,
    pub filename: String,
    /// The type the caller gave, when it reads as one.
    pub content_type: Option<String>,
    pub bytes: Vec<u8>,
}

/// What a body was read as.
#[derive(Clone, Debug, PartialEq)]
pub enum Read {
    /// Not a body with files: it is read as any webhook body.
    Plain,
    /// The text fields of a form, or nothing for a body that is one file,
    /// and the files.
    Files(Map<String, Value>, Vec<Incoming>),
}

fn refused(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// The media type of a `Content-Type` header, lowercased, without parameters.
fn media(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// A parameter of a header value (`boundary`, `name`, `filename`), quoted or not.
fn parameter(header: &str, key: &str) -> Option<String> {
    let mut rest = header;
    while let Some(at) = rest.find(';') {
        rest = rest[at + 1..].trim_start();
        let Some((name, value)) = rest.split_once('=') else {
            break;
        };
        if !name.trim().eq_ignore_ascii_case(key) {
            continue;
        }
        let value = value.trim_start();
        return Some(match value.strip_prefix('"') {
            Some(quoted) => {
                // A backslash is part of the value (a Windows path in a file
                // name) unless it stands before a quote.
                let mut text = String::new();
                let mut chars = quoted.chars().peekable();
                while let Some(ch) = chars.next() {
                    match ch {
                        '\\' if chars.peek() == Some(&'"') => {
                            text.push('"');
                            chars.next();
                        }
                        '"' => break,
                        _ => text.push(ch),
                    }
                }
                text
            }
            None => value.split(';').next().unwrap_or("").trim().to_owned(),
        });
    }
    None
}

/// A type as the File Vault takes one, or none.
fn file_type(content_type: Option<&str>) -> Option<String> {
    let kind = media(content_type?);
    let token = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-'))
    };
    (kind.len() <= 100
        && kind
            .split_once('/')
            .is_some_and(|(left, right)| token(left) && token(right)))
    .then_some(kind)
}

/// The name a file is stored under: the last piece of what the caller sent,
/// as a file name; `upload` when that is not one.
fn file_name(sent: &str) -> String {
    let last = sent
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .replace("..", "_");
    sanitize_filename(&last).unwrap_or_else(|_| "upload".into())
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| at + from)
}

/// Reads the body of a call to a webhook that takes files.
///
/// `content_type` and `disposition` are the call's own headers. A form is
/// split into its parts; a body of a type that is not JSON, text or a form
/// is one file, named by `Content-Disposition` when that names it.
pub fn read(content_type: Option<&str>, disposition: Option<&str>, body: &[u8]) -> Result<Read> {
    let kind = content_type.map(media).unwrap_or_default();
    if kind == "multipart/form-data" {
        let boundary = content_type
            .and_then(|header| parameter(header, "boundary"))
            .filter(|boundary| {
                !boundary.is_empty()
                    && boundary.len() <= 70
                    && boundary
                        .bytes()
                        .all(|byte| byte.is_ascii_graphic() || byte == b' ')
            })
            .ok_or_else(|| refused("the form names no boundary"))?;
        return form(&boundary, body);
    }
    if body.is_empty()
        || kind.is_empty()
        || kind.starts_with("text/")
        || kind.contains("json")
        || kind.contains("xml")
        || kind == "application/x-www-form-urlencoded"
    {
        return Ok(Read::Plain);
    }
    if body.len() > MAX_FILE_BYTES {
        return Err(refused("the file is larger than 10 MiB"));
    }
    let named = disposition
        .and_then(|header| parameter(&format!(";{header}"), "filename"))
        .unwrap_or_default();
    Ok(Read::Files(
        Map::new(),
        vec![Incoming {
            field: "data".into(),
            filename: file_name(&named),
            content_type: file_type(content_type),
            bytes: body.to_vec(),
        }],
    ))
}

fn form(boundary: &str, body: &[u8]) -> Result<Read> {
    let open = format!("--{boundary}").into_bytes();
    let next = format!("\r\n--{boundary}").into_bytes();
    let mut at = find(body, &open, 0).ok_or_else(|| refused("the form has no parts"))? + open.len();
    let mut fields = Map::new();
    let mut files = Vec::new();
    let mut parts = 0;
    let mut text_bytes = 0;
    loop {
        // After a boundary: `--` ends the form, a line break starts a part.
        if body[at..].starts_with(b"--") {
            break;
        }
        at += match &body[at..] {
            rest if rest.starts_with(b"\r\n") => 2,
            rest if rest.starts_with(b"\n") => 1,
            _ => return Err(refused("the form is not well formed")),
        };
        parts += 1;
        if parts > MAX_PARTS {
            return Err(refused(format!("a form has up to {MAX_PARTS} parts")));
        }
        let (head_end, skip) = match (find(body, b"\r\n\r\n", at), find(body, b"\n\n", at)) {
            (Some(crlf), Some(lf)) if lf < crlf => (lf, 2),
            (Some(crlf), _) => (crlf, 4),
            (None, Some(lf)) => (lf, 2),
            (None, None) => return Err(refused("the form is not well formed")),
        };
        let end = find(body, &next, head_end + skip - 2)
            .ok_or_else(|| refused("the form is not closed"))?;
        let content = if end >= head_end + skip {
            &body[head_end + skip..end]
        } else {
            &body[0..0]
        };
        let head = String::from_utf8_lossy(&body[at..head_end]);
        let mut name = None;
        let mut filename = None;
        let mut part_type = None;
        for line in head.lines() {
            let Some((header, value)) = line.split_once(':') else {
                continue;
            };
            if header.trim().eq_ignore_ascii_case("content-disposition") {
                let value = format!(";{}", value.trim());
                name = parameter(&value, "name");
                filename = parameter(&value, "filename");
            } else if header.trim().eq_ignore_ascii_case("content-type") {
                part_type = Some(value.trim().to_owned());
            }
        }
        let name = name
            .filter(|name| {
                !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            })
            .ok_or_else(|| refused("a part of the form has no name"))?;
        match filename {
            // A file field of a browser form that was left empty.
            Some(sent) if sent.is_empty() && content.is_empty() => {}
            Some(sent) => {
                if files.len() == MAX_FILES {
                    return Err(refused(format!("a call brings up to {MAX_FILES} files")));
                }
                if content.is_empty() {
                    return Err(refused(format!("the file in {name:?} is empty")));
                }
                if content.len() > MAX_FILE_BYTES {
                    return Err(refused(format!(
                        "the file in {name:?} is larger than 10 MiB"
                    )));
                }
                files.push(Incoming {
                    field: name,
                    filename: file_name(&sent),
                    content_type: file_type(part_type.as_deref()),
                    bytes: content.to_vec(),
                });
            }
            None => {
                text_bytes += content.len();
                if content.len() > MAX_FIELD_BYTES || text_bytes > MAX_FIELDS_BYTES {
                    return Err(refused("the text fields of the form are too large"));
                }
                if RESERVED.contains(&name.as_str()) {
                    // Written by the server when files arrive, never by a caller.
                } else {
                    let value = json!(String::from_utf8_lossy(content));
                    // A field sent more than once is a list, in the order sent.
                    match fields.get_mut(&name) {
                        Some(Value::Array(list)) => list.push(value),
                        Some(first) => *first = json!([first.take(), value]),
                        None => {
                            fields.insert(name, value);
                        }
                    }
                }
            }
        }
        at = end + next.len();
    }
    Ok(Read::Files(fields, files))
}

/// Writes what was stored into the body the workflow is handed: the files
/// as `attachments` and the first one's id as `file_id`, where a `media`
/// step and a multipart part of an HTTP node look for them. With no file
/// neither key is written, whatever the caller sent.
pub fn with_stored(mut fields: Map<String, Value>, stored: Vec<Value>) -> Value {
    for key in RESERVED {
        fields.remove(key);
    }
    if let Some(first) = stored.first().and_then(|file| file.get("file_id")) {
        fields.insert("file_id".into(), first.clone());
        fields.insert("attachments".into(), Value::Array(stored));
    }
    Value::Object(fields)
}

/// The body of a call that brought no file to a webhook that takes files,
/// without the keys the server writes: a caller cannot name a file in JSON
/// either. A body that is not an object has no keys.
pub fn without_reserved(body: Value) -> Value {
    match body {
        Value::Object(fields) => with_stored(fields, Vec::new()),
        other => other,
    }
}

impl crate::sqlite::SqliteStore {
    /// Stores the files of a webhook call in the File Vault of the workspace
    /// it is told, which is the workflow's: a workflow whose workspace
    /// cannot be read, or is another by now, stores nothing anywhere. Writes
    /// the files into the body the workflow is handed. The text fields are
    /// read as any webhook body is: what reads as a credential is blanked
    /// out. Each file is held by a receipt until its run is queued; the
    /// files are said back so that they can be taken back if it is not.
    pub fn keep_webhook_files(
        &mut self,
        workflow_id: &str,
        workspace_id: &str,
        fields: Map<String, Value>,
        files: Vec<Incoming>,
    ) -> Result<(Value, Kept)> {
        if self.workflow_workspace_id(workflow_id)? != workspace_id {
            return Err(Error::Conflict(
                crate::studio_triggers::WEBHOOK_CHANGED.into(),
            ));
        }
        let hold = Hold {
            origin: Origin::Webhook,
            workflow_id: workflow_id.to_owned(),
            run_id: None,
            node_id: None,
        };
        let mut kept = Kept {
            workspace_id: workspace_id.to_owned(),
            file_ids: Vec::new(),
        };
        let mut stored = Vec::new();
        for file in files {
            let uploaded = self.upload_held_file(
                &kept.workspace_id,
                &file.filename,
                file.content_type.as_deref(),
                &file.bytes,
                &hold,
            );
            match uploaded {
                Ok(uploaded) => {
                    let file_ref = uploaded.file;
                    kept.file_ids.push(file_ref.id.clone());
                    stored.push(json!({
                        "field": file.field,
                        "file_id": file_ref.id,
                        "filename": file_ref.filename,
                        "mime_type": file_ref.mime_type,
                        "size_bytes": file_ref.size_bytes,
                        "sha256": file_ref.sha256,
                        "kind": file_ref.kind,
                    }));
                }
                Err(error) => {
                    self.discard_webhook_files(&kept);
                    return Err(match error {
                        Error::Invalid(message) => refused(format!("files: {message}")),
                        other => other,
                    });
                }
            }
        }
        let encoded = serde_json::to_vec(&Value::Object(fields)).unwrap_or_default();
        let fields = match crate::studio_triggers::parse_body(&encoded) {
            Value::Object(fields) => fields,
            _ => Map::new(),
        };
        Ok((with_stored(fields, stored), kept))
    }

    /// Takes back the files of a call that did not become a run. A file a
    /// run has taken is left alone; one that cannot be deleted now keeps
    /// its receipt, and recovery deletes it later.
    pub fn discard_webhook_files(&mut self, kept: &Kept) {
        self.take_back_held_files(&kept.workspace_id, &kept.file_ids);
    }
}

/// The files one call stored, and the workspace they are in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    pub workspace_id: String,
    pub file_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A part of a form: its name, file name, type and content.
    type Part<'a> = (&'a str, Option<&'a str>, Option<&'a str>, &'a [u8]);

    fn multipart(boundary: &str, parts: &[Part]) -> Vec<u8> {
        let mut body = Vec::new();
        for (name, filename, kind, content) in parts {
            body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            let mut line = format!("Content-Disposition: form-data; name=\"{name}\"");
            if let Some(filename) = filename {
                line.push_str(&format!("; filename=\"{filename}\""));
            }
            body.extend_from_slice(line.as_bytes());
            body.extend_from_slice(b"\r\n");
            if let Some(kind) = kind {
                body.extend_from_slice(format!("Content-Type: {kind}\r\n").as_bytes());
            }
            body.extend_from_slice(b"\r\n");
            body.extend_from_slice(content);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        body
    }

    fn files(read: Read) -> (Map<String, Value>, Vec<Incoming>) {
        match read {
            Read::Files(fields, files) => (fields, files),
            Read::Plain => panic!("read as a plain body"),
        }
    }

    #[test]
    fn a_form_is_fields_and_files() {
        // Every byte value, and a line that looks like a boundary of another form.
        let mut blob: Vec<u8> = (0..=255).collect();
        blob.extend_from_slice(b"\r\n--other\r\n");
        let body = multipart(
            "XyZ",
            &[
                ("title", None, None, b"Invoice \xc3\xa7"),
                ("tag", None, None, b"a"),
                ("tag", None, None, b"b"),
                ("tag", None, None, b"c"),
                (
                    "scan",
                    Some("C:\\docs\\in voice.pdf"),
                    Some("application/pdf; x=1"),
                    &blob,
                ),
                (
                    "photo",
                    Some("../../etc/passwd"),
                    Some("not a type"),
                    b"png",
                ),
                ("none", Some(""), Some("application/octet-stream"), b""),
                ("empty", None, None, b""),
            ],
        );
        let (fields, got) =
            files(read(Some("multipart/form-data; boundary=XyZ"), None, &body).unwrap());
        assert_eq!(
            Value::Object(fields),
            json!({"title": "Invoice ç", "tag": ["a", "b", "c"], "empty": ""})
        );
        assert_eq!(got.len(), 2);
        assert_eq!(
            (
                got[0].field.as_str(),
                got[0].filename.as_str(),
                got[0].content_type.as_deref()
            ),
            ("scan", "in voice.pdf", Some("application/pdf"))
        );
        assert_eq!(got[0].bytes, blob);
        // A name is only ever a file name, and a type that is not one is not kept.
        assert_eq!(
            (
                got[1].filename.as_str(),
                got[1].content_type.as_deref(),
                got[1].bytes.as_slice()
            ),
            ("passwd", None, b"png".as_slice())
        );
        // A quote inside a quoted value is written with a backslash; any other backslash is kept.
        assert_eq!(
            parameter(r#"; name="a\"b\c"; filename=x.bin; other"#, "name").as_deref(),
            Some(r#"a"b\c"#)
        );
        assert_eq!(
            parameter("; name=\"a\"; FileName=x.bin; other", "filename").as_deref(),
            Some("x.bin")
        );
        // A quoted boundary, and line breaks without carriage returns in the heads.
        let quoted = String::from_utf8(multipart("a b", &[("x", None, None, b"1")]))
            .unwrap()
            .replace("\"x\"\r\n\r\n", "\"x\"\n\n");
        let (fields, got) = files(
            read(
                Some("Multipart/Form-Data; charset=utf-8; boundary=\"a b\""),
                None,
                quoted.as_bytes(),
            )
            .unwrap(),
        );
        assert_eq!((Value::Object(fields), got.len()), (json!({"x": "1"}), 0));
    }

    #[test]
    fn a_caller_cannot_name_a_file_of_the_vault() {
        let body = multipart(
            "b",
            &[
                ("file_id", None, None, b"file-1-1"),
                ("attachments", None, None, b"[]"),
                ("note", None, None, b"n"),
            ],
        );
        let (fields, got) =
            files(read(Some("multipart/form-data; boundary=b"), None, &body).unwrap());
        assert!(got.is_empty());
        assert_eq!(Value::Object(fields.clone()), json!({"note": "n"}));
        // With no file stored neither key is written; with files, the server's own.
        let mut spoofed = fields.clone();
        spoofed.insert("file_id".into(), json!("file-1-1"));
        assert_eq!(with_stored(spoofed, Vec::new()), json!({"note": "n"}));
        let stored = vec![
            json!({"file_id": "file-9-1", "field": "scan"}),
            json!({"file_id": "file-9-2"}),
        ];
        assert_eq!(
            with_stored(fields, stored.clone()),
            json!({"note": "n", "file_id": "file-9-1", "attachments": stored})
        );
    }

    #[test]
    fn what_is_refused() {
        let form = |parts: &[Part]| {
            read(
                Some("multipart/form-data; boundary=b"),
                None,
                &multipart("b", parts),
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
        };
        let big = vec![7u8; MAX_FILE_BYTES + 1];
        assert!(
            form(&[("f", Some("a.bin"), None, &big)])
                .unwrap_err()
                .contains("larger than 10 MiB")
        );
        assert!(
            form(&[("f", Some("a.bin"), None, b"")])
                .unwrap_err()
                .contains("is empty")
        );
        let five: Vec<Part> = (0..5)
            .map(|_| ("f", Some("a.bin"), None, b"x".as_slice()))
            .collect();
        assert!(form(&five).unwrap_err().contains("up to 4 files"));
        let many: Vec<Part> = (0..33)
            .map(|_| ("t", None, None, b"x".as_slice()))
            .collect();
        assert!(form(&many).unwrap_err().contains("up to 32 parts"));
        let long = vec![b'a'; MAX_FIELD_BYTES + 1];
        assert!(
            form(&[("t", None, None, &long)])
                .unwrap_err()
                .contains("too large")
        );
        assert!(
            form(&[("", None, None, b"x")])
                .unwrap_err()
                .contains("no name")
        );
        for (kind, body) in [
            ("multipart/form-data", b"--b--".as_slice()),
            ("multipart/form-data; boundary=", b"--b--".as_slice()),
            (
                "multipart/form-data; boundary=b",
                b"nothing here".as_slice(),
            ),
            (
                "multipart/form-data; boundary=b",
                b"--b\r\nContent-Disposition: form-data; name=\"x\"\r\n\r\nnever closed".as_slice(),
            ),
            ("multipart/form-data; boundary=b", b"--bX".as_slice()),
        ] {
            assert!(read(Some(kind), None, body).is_err(), "{kind} {body:?}");
        }
        // A form with nothing in it is a form.
        assert_eq!(
            read(Some("multipart/form-data; boundary=b"), None, b"--b--\r\n").unwrap(),
            Read::Files(Map::new(), Vec::new())
        );
    }

    #[test]
    fn a_body_that_is_one_file() {
        let pdf = b"%PDF-1.4 \x00\x01\x02";
        let (fields, got) = files(
            read(
                Some("application/pdf"),
                Some("attachment; filename=\"../re port.pdf\""),
                pdf,
            )
            .unwrap(),
        );
        assert!(fields.is_empty());
        assert_eq!(
            got,
            vec![Incoming {
                field: "data".into(),
                filename: "re port.pdf".into(),
                content_type: Some("application/pdf".into()),
                bytes: pdf.to_vec(),
            }]
        );
        let (_, got) = files(read(Some("image/png"), None, b"\x89PNG").unwrap());
        assert_eq!(got[0].filename, "upload");
        // What a webhook always read as data is still read as data.
        for kind in [
            Some("application/json"),
            Some("application/vnd.api+json; charset=utf-8"),
            Some("text/plain"),
            Some("application/xml"),
            Some("application/x-www-form-urlencoded"),
            None,
        ] {
            assert_eq!(
                read(kind, None, b"{\"a\":1}").unwrap(),
                Read::Plain,
                "{kind:?}"
            );
        }
        assert_eq!(
            read(Some("application/pdf"), None, b"").unwrap(),
            Read::Plain
        );
        let big = vec![0u8; MAX_FILE_BYTES + 1];
        assert!(read(Some("application/octet-stream"), None, &big).is_err());
    }

    use crate::file_receipts::testing::{bytes_on_disk, files as in_vault, store};
    use crate::model::Publication;
    use crate::ports::WorkflowStore;
    use crate::sqlite::SqliteStore;
    use crate::studio_triggers::WEBHOOK_CHANGED;

    fn hook(options: Value, secret: Option<&str>) -> crate::model::Workflow {
        let mut trigger = json!({
            "trigger_type": "webhook", "path": "in", "method": "POST", "options": options});
        if let Some(name) = secret {
            trigger["secret_env"] = json!(name);
        }
        serde_json::from_value(json!({
            "schema_version": 32, "id": "hook", "name": "Hook",
            "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": trigger},
                {"id": "keep", "kind": "set", "fields": {"seen": true}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "keep", "to_port": "main"}]
        }))
        .unwrap()
    }

    fn saved(store: &mut SqliteStore, workflow: crate::model::Workflow, revision: Option<i64>) {
        store
            .publish(Publication {
                workflow: workflow.clone(),
                expected_revision: revision,
                version_note: None,
            })
            .unwrap();
        store
            .sync_workflow_triggers("default", &workflow, 1_000)
            .unwrap();
    }

    fn one_file() -> Vec<Incoming> {
        vec![Incoming {
            field: "file".into(),
            filename: "a.txt".into(),
            content_type: Some("text/plain".into()),
            bytes: b"private".to_vec(),
        }]
    }

    #[test]
    fn a_workflow_whose_workspace_cannot_be_read_stores_nothing_anywhere() {
        let (_home, mut store) = store("hook-unread");
        saved(
            &mut store,
            hook(json!({"files": true}), Some("HOOK_SECRET")),
            None,
        );
        let refused =
            store.keep_webhook_files("no-such-workflow", "default", Map::new(), one_file());
        assert!(matches!(refused, Err(Error::NotFound)), "{refused:?}");
        // Not in the workflow's workspace and not in the default one.
        assert!(in_vault(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_workflow_in_another_workspace_by_now_stores_nothing_anywhere() {
        let (_home, mut store) = store("hook-moved");
        saved(
            &mut store,
            hook(json!({"files": true}), Some("HOOK_SECRET")),
            None,
        );
        let draft = serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap();
        store.create_studio_workspace(draft, 1_000).unwrap();
        store.assign_workflow_workspace("hook", "other").unwrap();
        // The caller was let in while the workflow was in `default`.
        let refused = store.keep_webhook_files("hook", "default", Map::new(), one_file());
        assert!(
            matches!(&refused, Err(Error::Conflict(why)) if why == WEBHOOK_CHANGED),
            "{refused:?}"
        );
        assert!(in_vault(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
    }

    #[test]
    fn stored_files_are_held_until_a_run_takes_them_and_taken_back_if_none_does() {
        let (_home, mut store) = store("hook-held");
        saved(
            &mut store,
            hook(json!({"files": true}), Some("HOOK_SECRET")),
            None,
        );
        let (body, kept) = store
            .keep_webhook_files("hook", "default", Map::new(), one_file())
            .unwrap();
        assert_eq!(kept.workspace_id, "default");
        assert_eq!(body["file_id"], json!(kept.file_ids[0]));
        assert_eq!(store.held_file_count().unwrap(), 1);
        // The call did not become a run.
        store.discard_webhook_files(&kept);
        assert!(in_vault(&store).is_empty());
        assert_eq!(store.held_file_count().unwrap(), 0);

        // A second call's file is taken by its run: a discard that comes
        // late (the caller hung up, say) does not touch it.
        let (_, kept) = store
            .keep_webhook_files("hook", "default", Map::new(), one_file())
            .unwrap();
        store.release_file_receipts(&kept.file_ids).unwrap();
        store.discard_webhook_files(&kept);
        assert_eq!(in_vault(&store).len(), 1);

        // A form with one file too many: the files before it are not left.
        let mut many = one_file();
        many.push(Incoming {
            field: "bad".into(),
            filename: "empty.bin".into(),
            content_type: None,
            bytes: Vec::new(),
        });
        assert!(
            store
                .keep_webhook_files("hook", "default", Map::new(), many)
                .is_err()
        );
        assert_eq!(in_vault(&store).len(), 1);
        assert_eq!(bytes_on_disk(&store), 1);
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_webhook_that_is_not_what_the_caller_was_let_into_is_refused() {
        let (_home, mut store) = store("hook-changed");
        let options = json!({"files": true});
        saved(&mut store, hook(options.clone(), Some("HOOK_SECRET")), None);
        let let_in = store.trigger_registration_by_path("in").unwrap();
        let asked = store.webhook_options(&let_in).unwrap();
        let still =
            |store: &SqliteStore| store.webhook_still_admitted("in", &let_in, &asked, "default");
        let changed = |outcome: Result<()>| {
            assert!(
                matches!(&outcome, Err(Error::Conflict(why)) if why == WEBHOOK_CHANGED),
                "{outcome:?}"
            );
        };
        still(&store).unwrap();
        // Saved again as it was: still the same webhook.
        saved(
            &mut store,
            hook(options.clone(), Some("HOOK_SECRET")),
            Some(1),
        );
        still(&store).unwrap();
        // Its options changed while the body was on its way.
        let opened = json!({"files": true, "allowed_ips": ["10.0.0.0/8"]});
        saved(&mut store, hook(opened, Some("HOOK_SECRET")), Some(2));
        changed(still(&store));
        saved(
            &mut store,
            hook(options.clone(), Some("HOOK_SECRET")),
            Some(3),
        );
        still(&store).unwrap();
        // It asks for another secret, or for none.
        saved(
            &mut store,
            hook(options.clone(), Some("OTHER_SECRET")),
            Some(4),
        );
        changed(still(&store));
        let listed = json!({"files": true, "allowed_ips": ["10.0.0.0/8"]});
        saved(&mut store, hook(listed, None), Some(5));
        changed(still(&store));
        saved(
            &mut store,
            hook(options.clone(), Some("HOOK_SECRET")),
            Some(6),
        );
        still(&store).unwrap();
        // Its workflow is in another workspace by now.
        let draft = serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap();
        store.create_studio_workspace(draft, 1_000).unwrap();
        store.assign_workflow_workspace("hook", "other").unwrap();
        changed(still(&store));
        store.assign_workflow_workspace("hook", "default").unwrap();
        still(&store).unwrap();
        // The address belongs to no webhook any more.
        store
            .connection
            .execute("DELETE FROM trigger_registrations", [])
            .unwrap();
        changed(still(&store));
    }

    #[test]
    fn the_keys_the_server_writes_are_taken_out_of_a_json_body_too() {
        let sent = json!({
            "file_id": "file-1-1", "attachments": [{"file_id": "file-1-1"}], "note": "kept"});
        assert_eq!(without_reserved(sent), json!({"note": "kept"}));
        // What is not an object has no keys, and stays what it was.
        assert_eq!(without_reserved(json!("file_id")), json!("file_id"));
        assert_eq!(
            without_reserved(json!([{"file_id": "x"}])),
            json!([{"file_id": "x"}])
        );
        assert_eq!(without_reserved(Value::Null), Value::Null);
    }

    #[test]
    fn only_so_many_calls_hold_room_at_once() {
        // The count is the process's own, and this is its only test.
        let first = Room::take(2).unwrap();
        let second = Room::take(2).unwrap();
        assert!(Room::take(2).is_none());
        assert_eq!(Room::held(), 2);
        drop(first);
        let third = Room::take(2).unwrap();
        assert!(Room::take(2).is_none());
        drop((second, third));
        assert_eq!(Room::held(), 0);
        assert!(Room::take(1).is_some());
        assert_eq!(Room::held(), 0);
    }
}
