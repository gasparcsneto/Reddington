//! Workspace file vault, lightweight extraction, and path-safe storage.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::{DEFAULT_WORKSPACE, resolve_workspace_id};
use crate::workspace_knowledge::{DocumentDraft, redact_secrets};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA_VERSION: i64 = 43;
const _: () = assert!(SCHEMA_VERSION > crate::studio_triggers::SCHEMA_VERSION);

pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_FILES: i64 = 256;
const MAX_FILENAME: usize = 180;
const MAX_EXTRACTED: usize = 48_000;
const MAX_PREVIEW: usize = 480;
const MAX_PREVIEW_ROWS: usize = 8;
/// The most room a file's rows take where they are stored and listed.
const MAX_RECORD_BYTES: usize = 131_072;
const MAX_PREVIEW_BYTES: usize = 16_384;
const MAX_RECORDS: usize = 200;
static ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspace_files (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    filename TEXT NOT NULL,
    safe_relpath TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    size_bytes INTEGER NOT NULL CHECK(size_bytes >= 0),
    sha256 TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('document','image','data','other')),
    extracted_text TEXT NOT NULL,
    extracted_meta_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workspace_files_workspace
    ON workspace_files(workspace_id, created_at DESC, id);
CREATE INDEX IF NOT EXISTS workspace_files_kind
    ON workspace_files(workspace_id, kind, created_at DESC);
PRAGMA user_version=43;
";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceFile {
    pub id: String,
    pub workspace_id: String,
    pub filename: String,
    pub safe_relpath: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub kind: String,
    pub extracted_text: String,
    pub extracted_meta: Value,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceFileSummary {
    pub id: String,
    pub workspace_id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub kind: String,
    pub preview: String,
    pub extracted_meta: Value,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub filename: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    pub content_base64: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct UploadResponse {
    pub file: WorkspaceFile,
    pub preview: String,
}

const FILE_SELECT: &str = "SELECT id,workspace_id,filename,safe_relpath,mime_type,size_bytes,sha256,kind,extracted_text,extracted_meta_json,created_at FROM workspace_files";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

pub fn files_root_for_db(db_path: &Path) -> PathBuf {
    if db_path == Path::new(":memory:") {
        return std::env::temp_dir().join(format!("reddington-files-{}", std::process::id()));
    }
    db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("workspace-files")
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id() -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("file-{}-{seq}", now_ms())
}

pub fn sanitize_filename(name: &str) -> Result<String> {
    let trimmed = name.trim().replace('\\', "/");
    if trimmed.contains("..") || trimmed.contains('\0') {
        return Err(Error::Invalid(
            "filename cannot contain path traversal".into(),
        ));
    }
    let base = Path::new(&trimmed)
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .trim();
    if base.is_empty() || base == "." || base == ".." {
        return Err(Error::Invalid("filename is required".into()));
    }
    let mut cleaned = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_' | ' ') {
            cleaned.push(ch);
        } else {
            cleaned.push('_');
        }
    }
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() || cleaned.len() > MAX_FILENAME {
        return Err(Error::Invalid("filename is invalid or too long".into()));
    }
    if contains_secret_material(&cleaned) {
        return Err(Error::Invalid(
            "filename cannot include secret material".into(),
        ));
    }
    Ok(cleaned)
}

fn extension_of(filename: &str) -> String {
    Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn classify_kind(filename: &str, mime: &str) -> &'static str {
    let ext = extension_of(filename);
    let mime = mime.to_ascii_lowercase();
    if mime.starts_with("image/") || matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif")
    {
        "image"
    } else if matches!(ext.as_str(), "json" | "csv")
        || mime.contains("json")
        || mime.contains("csv")
    {
        "data"
    } else if matches!(
        ext.as_str(),
        "txt" | "md" | "html" | "htm" | "py" | "rs" | "js" | "ts" | "yaml" | "yml" | "log" | "pdf"
    ) || mime.starts_with("text/")
        || mime == "application/pdf"
    {
        "document"
    } else {
        "other"
    }
}

fn guess_mime(filename: &str, provided: Option<&str>) -> String {
    if let Some(mime) = provided.map(str::trim).filter(|value| !value.is_empty())
        && mime.len() <= 120
        && mime
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'+' | b'-'))
    {
        return mime.to_ascii_lowercase();
    }
    match extension_of(filename).as_str() {
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "html" | "htm" => "text/html",
        "py" => "text/x-python",
        "rs" => "text/x-rust",
        "js" => "text/javascript",
        "ts" => "text/typescript",
        "yaml" | "yml" => "text/yaml",
        "json" => "application/json",
        "csv" => "text/csv",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => "application/octet-stream",
    }
    .into()
}

fn decode_base64(input: &str) -> Result<Vec<u8>> {
    let cleaned: String = input
        .chars()
        .filter(|ch| !ch.is_ascii_whitespace())
        .collect();
    let cleaned = cleaned
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(',').map(|(_, data)| data.to_owned()))
        .unwrap_or(cleaned);
    if cleaned.is_empty() {
        return Err(Error::Invalid("content_base64 is required".into()));
    }
    fn val(byte: u8) -> Option<u8> {
        match byte {
            b'A'..=b'Z' => Some(byte - b'A'),
            b'a'..=b'z' => Some(byte - b'a' + 26),
            b'0'..=b'9' => Some(byte - b'0' + 52),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    }
    let bytes = cleaned.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut index = 0;
    while index < bytes.len() {
        let a = val(bytes[index]).ok_or_else(|| Error::Invalid("invalid base64 content".into()))?;
        let b = if index + 1 < bytes.len() && bytes[index + 1] != b'=' {
            val(bytes[index + 1]).ok_or_else(|| Error::Invalid("invalid base64 content".into()))?
        } else {
            0
        };
        let c = if index + 2 < bytes.len() && bytes[index + 2] != b'=' {
            val(bytes[index + 2]).ok_or_else(|| Error::Invalid("invalid base64 content".into()))?
        } else {
            0
        };
        let d = if index + 3 < bytes.len() && bytes[index + 3] != b'=' {
            val(bytes[index + 3]).ok_or_else(|| Error::Invalid("invalid base64 content".into()))?
        } else {
            0
        };
        out.push((a << 2) | (b >> 4));
        if index + 2 < bytes.len() && bytes[index + 2] != b'=' {
            out.push((b << 4) | (c >> 2));
        }
        if index + 3 < bytes.len() && bytes[index + 3] != b'=' {
            out.push((c << 6) | d);
        }
        index += 4;
        if out.len() > MAX_FILE_BYTES {
            return Err(Error::Invalid("file exceeds 10 MB".into()));
        }
    }
    Ok(out)
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = if chunk.len() > 1 { chunk[1] } else { 0 };
        let c = if chunk.len() > 2 { chunk[2] } else { 0 };
        out.push(TABLE[(a >> 2) as usize] as char);
        out.push(TABLE[(((a & 0x03) << 4) | (b >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b & 0x0f) << 2) | (c >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(c & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn decode_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\0', "")
}

fn parse_csv(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut rows = Vec::new();
    let mut current = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                field.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                current.push(std::mem::take(&mut field));
            }
            '\n' if !quoted => {
                current.push(std::mem::take(&mut field));
                if current.iter().any(|value| !value.is_empty()) {
                    rows.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
            '\r' if !quoted => {}
            other => field.push(other),
        }
    }
    if !field.is_empty() || !current.is_empty() {
        current.push(field);
        rows.push(current);
    }
    if rows.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let headers = rows.remove(0);
    (headers, rows)
}

/// Whether a PDF string literal is text a person could read: it has a
/// letter or digit, nothing that failed to decode, no control characters,
/// and is made almost entirely of letters, digits, spaces and punctuation.
fn readable_literal(literal: &str) -> bool {
    let total = literal.chars().count();
    let plain = literal
        .chars()
        .filter(|item| item.is_alphanumeric() || *item == ' ' || item.is_ascii_punctuation())
        .count();
    literal.chars().any(char::is_alphanumeric)
        && !literal.contains('\u{fffd}')
        && !literal
            .chars()
            .any(|item| item.is_control() && item != '\n' && item != '\t')
        && plain * 10 >= total * 9
}

fn extract_pdf_text(bytes: &[u8]) -> String {
    if let Ok(output) = std::process::Command::new("pdftotext")
        .args(["-q", "-enc", "UTF-8", "-", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut child| {
            use std::io::Write;
            if let Some(stdin) = child.stdin.as_mut() {
                let _ = stdin.write_all(bytes);
            }
            child.wait_with_output()
        })
        && output.status.success()
    {
        let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !text.is_empty() {
            return text;
        }
    }
    let raw = String::from_utf8_lossy(bytes);
    let mut extracted = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '(' {
            let mut literal = String::new();
            let mut escaped = false;
            for next in chars.by_ref() {
                if escaped {
                    literal.push(next);
                    escaped = false;
                    continue;
                }
                if next == '\\' {
                    escaped = true;
                    continue;
                }
                if next == ')' {
                    break;
                }
                literal.push(next);
            }
            // Most PDFs compress their text, and what sits between two
            // parentheses in a compressed stream is bytes, not words. Only
            // a literal that reads as text is kept: the rest used to be
            // handed to models and search as the document's content.
            if readable_literal(&literal) {
                if !extracted.is_empty() {
                    extracted.push(' ');
                }
                extracted.push_str(&literal);
            }
        }
    }
    if extracted.trim().is_empty() {
        "PDF uploaded. No embedded text extractor was available; attach a text export or install pdftotext for richer extraction.".into()
    } else {
        extracted
    }
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 29
        && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
        && &bytes[8..16] == b"\0\0\0\rIHDR"
    {
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((width, height));
    }
    None
}

fn gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 13 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let width = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let height = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return Some((width, height));
    }
    None
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut index = 2;
    while index + 9 < bytes.len() {
        if bytes[index] != 0xff {
            index += 1;
            continue;
        }
        let marker = bytes[index + 1];
        if marker == 0xd8 || marker == 0xd9 {
            index += 2;
            continue;
        }
        if index + 3 >= bytes.len() {
            break;
        }
        let length = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]) as usize;
        if length < 2 || index + 2 + length > bytes.len() {
            break;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) && length >= 8
            && index + 8 < bytes.len()
        {
            let height = u16::from_be_bytes([bytes[index + 5], bytes[index + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[index + 7], bytes[index + 8]]) as u32;
            return Some((width, height));
        }
        index += 2 + length;
    }
    None
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 25 || !bytes.starts_with(b"RIFF") || &bytes[8..12] != b"WEBP" {
        return None;
    }
    if &bytes[12..16] == b"VP8X" && bytes.len() >= 30 {
        let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
        let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
        return Some((width, height));
    }
    if &bytes[12..16] == b"VP8 " && bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] {
        let width = u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3fff;
        let height = u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3fff;
        return Some((width, height));
    }
    if &bytes[12..16] == b"VP8L" && bytes[20] == 0x2f {
        let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
        let width = (bits & 0x3fff) + 1;
        let height = ((bits >> 14) & 0x3fff) + 1;
        return Some((width, height));
    }
    None
}

/// Recognize a supported raster header consistent with its MIME. This is
/// not a complete decoder or proof of model-provider support.
pub fn image_dimensions(bytes: &[u8], mime: &str) -> Option<(u32, u32)> {
    match mime {
        "image/png" => png_dimensions(bytes),
        "image/jpeg" | "image/jpg" => jpeg_dimensions(bytes),
        "image/gif" => gif_dimensions(bytes),
        "image/webp" => webp_dimensions(bytes),
        _ => None,
    }
    .filter(|(width, height)| *width > 0 && *height > 0)
}

pub struct Extraction {
    pub text: String,
    pub meta: Value,
    pub kind: String,
}

pub fn extract_bytes(filename: &str, mime: &str, bytes: &[u8]) -> Extraction {
    let kind = classify_kind(filename, mime).to_owned();
    let ext = extension_of(filename);
    if kind == "image" {
        let dimensions = image_dimensions(bytes, mime);
        let (width, height) = dimensions.unwrap_or((0, 0));
        let text = format!(
            "Image {filename} ({mime}, {} bytes, {width}x{height})",
            bytes.len()
        );
        return Extraction {
            text,
            meta: json!({
                "width": width,
                "height": height,
                "mime_type": mime,
                "size_bytes": bytes.len(),
                "vision_ready": dimensions.is_some(),
                "image_validation": if dimensions.is_some() { "header_only" } else { "unrecognized" }
            }),
            kind,
        };
    }
    if ext == "pdf" || mime == "application/pdf" {
        let text = truncate_chars(&extract_pdf_text(bytes), MAX_EXTRACTED);
        let lines = text.lines().count();
        return Extraction {
            text: text.clone(),
            meta: json!({
                "chars": text.chars().count(),
                "lines": lines,
                "extractor": "pdf"
            }),
            kind: "document".into(),
        };
    }
    if ext == "json" || mime.contains("json") {
        let decoded = decode_text(bytes);
        match serde_json::from_str::<Value>(&decoded) {
            Ok(value) => {
                let records = match &value {
                    Value::Array(items) => items.clone(),
                    Value::Object(map) if map.len() == 1 => map
                        .values()
                        .next()
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_else(|| vec![value.clone()]),
                    other => vec![other.clone()],
                };
                let preview: Vec<Value> = records.iter().take(MAX_PREVIEW_ROWS).cloned().collect();
                let text = truncate_chars(&decoded, MAX_EXTRACTED);
                return Extraction {
                    text,
                    meta: json!({
                        "format": "json",
                        "row_count": records.len(),
                        "preview_rows": preview,
                        "records": records.into_iter().take(MAX_RECORDS).collect::<Vec<_>>()
                    }),
                    kind: "data".into(),
                };
            }
            Err(_) => {
                let text = truncate_chars(&decoded, MAX_EXTRACTED);
                return Extraction {
                    text: text.clone(),
                    meta: json!({"format":"json","parse_error": true, "chars": text.chars().count()}),
                    kind: "data".into(),
                };
            }
        }
    }
    if ext == "csv" || mime.contains("csv") {
        let decoded = decode_text(bytes);
        let (headers, rows) = parse_csv(&decoded);
        let records: Vec<Value> = rows
            .iter()
            .take(MAX_RECORDS)
            .map(|row| {
                let mut object = serde_json::Map::new();
                for (index, header) in headers.iter().enumerate() {
                    object.insert(
                        header.clone(),
                        Value::String(row.get(index).cloned().unwrap_or_default()),
                    );
                }
                Value::Object(object)
            })
            .collect();
        let preview: Vec<Value> = records.iter().take(MAX_PREVIEW_ROWS).cloned().collect();
        let text = truncate_chars(&decoded, MAX_EXTRACTED);
        return Extraction {
            text,
            meta: json!({
                "format": "csv",
                "headers": headers,
                "row_count": rows.len(),
                "preview_rows": preview,
                "records": records
            }),
            kind: "data".into(),
        };
    }
    let decoded = decode_text(bytes);
    let text = truncate_chars(&decoded, MAX_EXTRACTED);
    Extraction {
        text: text.clone(),
        meta: json!({
            "chars": text.chars().count(),
            "lines": text.lines().count(),
            "format": if ext.is_empty() { "text" } else { ext.as_str() }
        }),
        kind,
    }
}

fn safe_join(root: &Path, relpath: &str) -> Result<PathBuf> {
    if relpath.contains('\0') {
        return Err(Error::Invalid("invalid storage path".into()));
    }
    let relative = Path::new(relpath);
    if relative.is_absolute()
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(Error::Invalid("path traversal is not allowed".into()));
    }
    let joined = root.join(relative);
    let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if let Ok(canon) = fs::canonicalize(&joined)
        && !canon.starts_with(&root_canon)
    {
        return Err(Error::Invalid("path traversal is not allowed".into()));
    }
    Ok(joined)
}

fn row_file(row: &Row<'_>) -> rusqlite::Result<WorkspaceFile> {
    let meta_json: String = row.get(9)?;
    let kind: String = row.get(7)?;
    let mut extracted_meta: Value = serde_json::from_str(&meta_json).unwrap_or(json!({}));
    // Legacy metadata asserted readiness from name/MIME alone; check bytes on use.
    if kind == "image" && extracted_meta.get("image_validation").is_none() {
        if !extracted_meta.is_object() {
            extracted_meta = json!({});
        }
        extracted_meta["vision_ready"] = json!(false);
        extracted_meta["image_validation"] = json!("not_checked");
    }
    Ok(WorkspaceFile {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        filename: row.get(2)?,
        safe_relpath: row.get(3)?,
        mime_type: row.get(4)?,
        size_bytes: row.get(5)?,
        sha256: row.get(6)?,
        kind,
        extracted_text: row.get(8)?,
        extracted_meta,
        created_at: row.get(10)?,
    })
}

fn summary_of(file: &WorkspaceFile) -> WorkspaceFileSummary {
    WorkspaceFileSummary {
        id: file.id.clone(),
        workspace_id: file.workspace_id.clone(),
        filename: file.filename.clone(),
        mime_type: file.mime_type.clone(),
        size_bytes: file.size_bytes,
        sha256: file.sha256.clone(),
        kind: file.kind.clone(),
        preview: truncate_chars(&file.extracted_text, MAX_PREVIEW),
        extracted_meta: file.extracted_meta.clone(),
        created_at: file.created_at,
    }
}

impl SqliteStore {
    pub fn files_root(&self) -> &Path {
        &self.files_root
    }

    pub fn upload_workspace_file(
        &mut self,
        workspace_id: Option<&str>,
        filename: &str,
        mime_type: Option<&str>,
        bytes: &[u8],
    ) -> Result<UploadResponse> {
        self.store_workspace_file(workspace_id, filename, mime_type, bytes, None)
    }

    /// Stores a file for a run that does not hold it yet: its row and its
    /// receipt are written in one transaction, so there is no moment at
    /// which the file is in the vault with nothing that answers for it.
    pub fn upload_held_file(
        &mut self,
        workspace_id: &str,
        filename: &str,
        mime_type: Option<&str>,
        bytes: &[u8],
        hold: &crate::file_receipts::Hold,
    ) -> Result<UploadResponse> {
        self.store_workspace_file(Some(workspace_id), filename, mime_type, bytes, Some(hold))
    }

    fn store_workspace_file(
        &mut self,
        workspace_id: Option<&str>,
        filename: &str,
        mime_type: Option<&str>,
        bytes: &[u8],
        hold: Option<&crate::file_receipts::Hold>,
    ) -> Result<UploadResponse> {
        validate_upload_bytes(bytes)?;
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let filename = sanitize_filename(filename)?;
        let mime_type = guess_mime(&filename, mime_type);
        let extraction = extract_bytes(&filename, &mime_type, bytes);
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workspace_files WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_FILES {
            return Err(Error::Invalid("workspace file vault is full".into()));
        }
        let id = next_id();
        if !valid_id(&id) {
            return Err(Error::Invalid("invalid file id".into()));
        }
        let safe_relpath = format!("{workspace_id}/{id}");
        fs::create_dir_all(&self.files_root).map_err(|error| Error::Storage(error.to_string()))?;
        crate::sandbox::private_dir(&self.files_root);
        let path = safe_join(&self.files_root, &safe_relpath)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| Error::Storage(error.to_string()))?;
        }
        fs::write(&path, bytes).map_err(|error| Error::Storage(error.to_string()))?;
        let created_at = now_ms();
        let sha256 = sha256_hex(bytes);
        let extracted_text = redact_secrets(&extraction.text);
        // The rows are kept as the text is: with nothing that reads as a
        // credential, and within a size. They used to be stored as found, up
        // to the size of the file, and listed with every file.
        let meta_json = serde_json::to_string(&stored_meta(extraction.meta))
            .map_err(|error| Error::Storage(error.to_string()))?;
        // The row, and the receipt of a held file, are written together or
        // not at all; bytes whose row was not written are taken away again.
        let written = (|| -> Result<()> {
            let tx = self.connection.transaction()?;
            tx.execute(
                "INSERT INTO workspace_files (id,workspace_id,filename,safe_relpath,mime_type,size_bytes,sha256,kind,extracted_text,extracted_meta_json,created_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![
                    id,
                    workspace_id,
                    filename,
                    safe_relpath,
                    mime_type,
                    bytes.len() as i64,
                    sha256,
                    extraction.kind,
                    extracted_text,
                    meta_json,
                    created_at
                ],
            )?;
            if let Some(hold) = hold {
                crate::file_receipts::write(&tx, &id, &workspace_id, hold, created_at)?;
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        let file = self.workspace_file(&id, Some(&workspace_id))?;
        Ok(UploadResponse {
            preview: truncate_chars(&file.extracted_text, MAX_PREVIEW),
            file,
        })
    }

    pub fn upload_workspace_file_base64(
        &mut self,
        request: &UploadRequest,
    ) -> Result<UploadResponse> {
        let bytes = decode_base64(&request.content_base64)?;
        self.upload_workspace_file(
            request.workspace_id.as_deref(),
            &request.filename,
            request.mime_type.as_deref(),
            &bytes,
        )
    }

    pub fn list_workspace_files(
        &self,
        workspace_id: Option<&str>,
        kind: Option<&str>,
    ) -> Result<Vec<WorkspaceFileSummary>> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        if let Some(kind) = kind
            && !matches!(kind, "document" | "image" | "data" | "other")
        {
            return Err(Error::Invalid("invalid file kind filter".into()));
        }
        let mut statement = self.connection.prepare(&format!(
            "{FILE_SELECT} WHERE workspace_id=?1 AND (?2 IS NULL OR kind=?2) ORDER BY created_at DESC, id DESC"
        ))?;
        let rows = statement.query_map(params![workspace_id, kind], row_file)?;
        let files = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(files.iter().map(summary_of).collect())
    }

    pub fn workspace_file(&self, id: &str, workspace_id: Option<&str>) -> Result<WorkspaceFile> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid file id".into()));
        }
        let file = self
            .connection
            .query_row(&format!("{FILE_SELECT} WHERE id=?1"), [id], row_file)
            .optional()?
            .ok_or(Error::NotFound)?;
        if let Some(workspace_id) = workspace_id
            && file.workspace_id != resolve_workspace_id(Some(workspace_id))?
        {
            return Err(Error::NotFound);
        }
        Ok(file)
    }

    pub fn workspace_file_bytes(
        &self,
        id: &str,
        workspace_id: Option<&str>,
    ) -> Result<(WorkspaceFile, Vec<u8>)> {
        let file = self.workspace_file(id, workspace_id)?;
        let path = safe_join(&self.files_root, &file.safe_relpath)?;
        let bytes = fs::read(&path).map_err(|_| Error::NotFound)?;
        Ok((file, bytes))
    }

    /// A file of a workspace and where its bytes are, for a reader that takes
    /// a path (the HTTP helper sending it as a part of a form).
    pub fn workspace_file_path(
        &self,
        id: &str,
        workspace_id: Option<&str>,
    ) -> Result<(WorkspaceFile, PathBuf)> {
        let file = self.workspace_file(id, workspace_id)?;
        let path = safe_join(&self.files_root, &file.safe_relpath)?;
        if !path.is_file() {
            return Err(Error::NotFound);
        }
        Ok((file, path))
    }

    pub fn workspace_file_data_uri(&self, id: &str, workspace_id: Option<&str>) -> Result<String> {
        let (file, bytes) = self.workspace_file_bytes(id, workspace_id)?;
        Ok(format!(
            "data:{};base64,{}",
            file.mime_type,
            encode_base64(&bytes)
        ))
    }

    pub fn delete_workspace_file(&mut self, id: &str, workspace_id: Option<&str>) -> Result<()> {
        let file = self.workspace_file(id, workspace_id)?;
        let path = safe_join(&self.files_root, &file.safe_relpath)?;
        self.connection
            .execute("DELETE FROM workspace_files WHERE id=?1", [&file.id])?;
        if path.exists() {
            fs::remove_file(&path).map_err(|error| Error::Storage(error.to_string()))?;
        }
        Ok(())
    }

    pub fn ingest_file_into_knowledge(
        &mut self,
        file: &WorkspaceFile,
        collection: Option<&str>,
    ) -> Result<String> {
        let mut tags = vec!["media".into(), file.kind.clone()];
        if let Some(collection) = collection.map(str::trim).filter(|value| !value.is_empty()) {
            if !valid_text(collection, 32, false) {
                return Err(Error::Invalid("invalid knowledge collection".into()));
            }
            tags.push(collection.to_ascii_lowercase());
        }
        let content = if file.extracted_text.trim().is_empty() {
            format!("Uploaded file {}", file.filename)
        } else {
            file.extracted_text.clone()
        };
        let document = self.ingest_knowledge_document(
            DocumentDraft {
                id: None,
                workspace_id: Some(file.workspace_id.clone()),
                title: file.filename.clone(),
                content,
                tags,
                source_type: Some("upload".into()),
            },
            now_ms(),
        )?;
        Ok(document.id)
    }
}

pub struct MultipartUpload {
    pub filename: String,
    pub mime_type: Option<String>,
    pub workspace_id: Option<String>,
    pub bytes: Vec<u8>,
}

pub fn parse_multipart(content_type: &str, body: &[u8]) -> Result<MultipartUpload> {
    let boundary = content_type
        .split(';')
        .find_map(|part| {
            let part = part.trim();
            part.strip_prefix("boundary=")
                .map(|value| value.trim_matches('"').to_owned())
        })
        .ok_or_else(|| Error::Invalid("multipart boundary is required".into()))?;
    if boundary.is_empty() || boundary.len() > 120 {
        return Err(Error::Invalid("invalid multipart boundary".into()));
    }
    let marker = format!("--{boundary}");
    let haystack = body;
    let mut workspace_id = None;
    let mut filename = None;
    let mut mime_type = None;
    let mut file_bytes = None;
    let mut start = 0;
    while let Some(offset) = find_bytes(&haystack[start..], marker.as_bytes()) {
        let part_start = start + offset + marker.len();
        let rest = &haystack[part_start..];
        if rest.starts_with(b"--") {
            break;
        }
        let rest = rest.strip_prefix(b"\r\n").unwrap_or(rest);
        let Some(header_end) = find_bytes(rest, b"\r\n\r\n") else {
            break;
        };
        let headers = String::from_utf8_lossy(&rest[..header_end]);
        let data_start = header_end + 4;
        let next =
            find_bytes(&rest[data_start..], marker.as_bytes()).unwrap_or(rest.len() - data_start);
        let mut data = &rest[data_start..data_start + next];
        if data.ends_with(b"\r\n") {
            data = &data[..data.len() - 2];
        }
        let disposition = headers
            .lines()
            .find(|line| {
                line.to_ascii_lowercase()
                    .starts_with("content-disposition:")
            })
            .unwrap_or("");
        let name = disposition_value(disposition, "name");
        let part_filename = disposition_value(disposition, "filename");
        let part_mime = headers.lines().find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-type:")
                .map(|value| value.trim().to_owned())
        });
        match name.as_deref() {
            Some("workspace_id") => {
                workspace_id = Some(String::from_utf8_lossy(data).trim().to_owned());
            }
            Some("filename") if part_filename.is_none() => {
                filename = Some(String::from_utf8_lossy(data).trim().to_owned());
            }
            Some("mime_type") => {
                mime_type = Some(String::from_utf8_lossy(data).trim().to_owned());
            }
            Some("file") | Some("content") | None => {
                if part_filename.is_some() || name.as_deref() == Some("file") {
                    filename = part_filename.or(filename);
                    mime_type = part_mime.or(mime_type);
                    file_bytes = Some(data.to_vec());
                }
            }
            _ => {}
        }
        start = part_start + data_start + next;
    }
    let bytes =
        file_bytes.ok_or_else(|| Error::Invalid("multipart upload requires a file part".into()))?;
    let filename = filename.ok_or_else(|| Error::Invalid("filename is required".into()))?;
    Ok(MultipartUpload {
        filename,
        mime_type,
        workspace_id,
        bytes,
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn disposition_value(header: &str, key: &str) -> Option<String> {
    let pattern = format!("{key}=");
    let lower = header.to_ascii_lowercase();
    let index = lower.find(&pattern)?;
    let rest = header[index + pattern.len()..].trim();
    if let Some(stripped) = rest.strip_prefix('"') {
        stripped.split('"').next().map(ToOwned::to_owned)
    } else {
        rest.split(';').next().map(|value| value.trim().to_owned())
    }
}

pub fn default_workspace() -> &'static str {
    DEFAULT_WORKSPACE
}

/// The first rows that fit in `most` bytes together.
fn rows_within(rows: &[Value], most: usize) -> Vec<Value> {
    let mut room = most;
    let mut kept = Vec::new();
    for row in rows {
        let size = serde_json::to_vec(row).map_or(usize::MAX, |bytes| bytes.len());
        if size > room {
            break;
        }
        room -= size;
        kept.push(row.clone());
    }
    kept
}

/// What is stored of a file's extracted details: redacted like its text, and
/// with as many rows as fit. `row_count` stays the number found in the file;
/// `records_kept` says how many are here when some were left out.
fn validate_upload_bytes(bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        return Err(Error::Invalid("uploaded file is empty".into()));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Error::Invalid("file exceeds 10 MB".into()));
    }
    Ok(())
}

/// Prepare the same redacted extraction as an upload, without placing a
/// file in the vault. The empty id/path are internal and must never become
/// an attachment reference or a download URL.
pub(crate) fn preview_file_base64(
    workspace_id: &str,
    filename: &str,
    mime_type: Option<&str>,
    content: &str,
) -> Result<(WorkspaceFile, Option<(u32, u32)>)> {
    let bytes = decode_base64(content)?;
    validate_upload_bytes(&bytes)?;
    let filename = sanitize_filename(filename)?;
    let mime_type = guess_mime(&filename, mime_type);
    let extraction = extract_bytes(&filename, &mime_type, &bytes);
    let dimensions = if extraction.kind == "image" {
        image_dimensions(&bytes, &mime_type)
    } else {
        None
    };
    Ok((
        WorkspaceFile {
            id: String::new(),
            workspace_id: workspace_id.to_owned(),
            filename,
            safe_relpath: String::new(),
            mime_type,
            size_bytes: bytes.len() as i64,
            sha256: sha256_hex(&bytes),
            kind: extraction.kind,
            extracted_text: redact_secrets(&extraction.text),
            extracted_meta: stored_meta(extraction.meta),
            created_at: 0,
        },
        dimensions,
    ))
}

fn stored_meta(meta: Value) -> Value {
    let mut meta = crate::workflow_resilience::redact_output(meta);
    let Some(fields) = meta.as_object_mut() else {
        return meta;
    };
    for (name, most) in [
        ("records", MAX_RECORD_BYTES),
        ("preview_rows", MAX_PREVIEW_BYTES),
    ] {
        let Some(Value::Array(rows)) = fields.get(name) else {
            continue;
        };
        let kept = rows_within(rows, most);
        if kept.len() < rows.len() && name == "records" {
            fields.insert("records_kept".into(), json!(kept.len()));
        }
        fields.insert(name.into(), Value::Array(kept));
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_filenames() {
        assert!(sanitize_filename("../etc/passwd").is_err());
        assert!(sanitize_filename("..\\secret.txt").is_err());
        assert_eq!(sanitize_filename("notes.md").unwrap(), "notes.md");
    }

    #[test]
    fn extracts_csv_headers_and_rows() {
        let extraction = extract_bytes("rows.csv", "text/csv", b"name,age\nAda,36\nLinus,54\n");
        assert_eq!(extraction.kind, "data");
        assert_eq!(extraction.meta["row_count"], json!(2));
        assert_eq!(extraction.meta["headers"][0], json!("name"));
    }

    #[test]
    fn reads_png_dimensions() {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&2u32.to_be_bytes());
        png.extend_from_slice(&3u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        assert_eq!(png_dimensions(&png), Some((2, 3)));
        assert_eq!(image_dimensions(&png, "image/png"), Some((2, 3)));
        assert_eq!(image_dimensions(&png, "image/jpeg"), None);
        assert_eq!(image_dimensions(b"plain text", "image/png"), None);
        let extracted = extract_bytes("bad.png", "image/png", b"plain text");
        assert_eq!(extracted.meta["vision_ready"], json!(false));
        assert_eq!(extracted.meta["image_validation"], json!("unrecognized"));
        png[16..20].copy_from_slice(&0u32.to_be_bytes());
        assert_eq!(image_dimensions(&png, "image/png"), None);
    }

    #[test]
    fn the_pdf_fallback_keeps_words_and_drops_bytes() {
        assert!(readable_literal("Quarterly report, 2026: revenue up 4%"));
        assert!(readable_literal("Relatório de março"));
        // What a compressed stream leaves between two parentheses.
        assert!(!readable_literal("x\u{fffd}\u{1}Q\u{fffd}9"));
        assert!(!readable_literal("a\u{0}\u{7}\u{1b}"));
        assert!(!readable_literal("~^|`{}[]<>#*=+"));
        assert!(!readable_literal(""));
    }

    #[test]
    fn stored_rows_are_redacted_and_bounded() {
        let key = "Bearer abcdefghijklmnopqrstuvwxyz012345";
        let csv = format!(
            "name,notes\nfirst,{key}\n{}",
            (0..200)
                .map(|index| format!("row{index},{}\n", "n".repeat(2_000)))
                .collect::<String>()
        );
        let extraction = extract_bytes("rows.csv", "text/csv", csv.as_bytes());
        assert_eq!(extraction.meta["records"].as_array().unwrap().len(), 200);
        let stored = stored_meta(extraction.meta);
        let encoded = serde_json::to_string(&stored).unwrap();
        assert!(!encoded.contains("abcdefghijklmnopqrstuvwxyz012345"));
        let records = stored["records"].as_array().unwrap();
        assert!(
            records.len() < 200 && records.len() > 50,
            "{} of {}",
            records.len(),
            stored["row_count"]
        );
        assert_eq!(stored["records_kept"], json!(records.len()));
        assert_eq!(stored["row_count"], json!(201));
        assert_eq!(records[0]["name"], json!("first"));
        assert!(
            serde_json::to_vec(&stored["records"]).unwrap().len()
                <= MAX_RECORD_BYTES + records.len() + 2
        );
        assert!(
            serde_json::to_vec(&stored["preview_rows"]).unwrap().len() <= MAX_PREVIEW_BYTES + 16
        );
        // A small table is stored as found.
        let small = extract_bytes("small.csv", "text/csv", b"name,score\nAda,10\n");
        let whole = small.meta.clone();
        assert_eq!(stored_meta(small.meta), whole);
    }
}
