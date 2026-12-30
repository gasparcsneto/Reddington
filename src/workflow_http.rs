//! Schema-14 HTTP request nodes with env-only auth and SSRF guards.
use crate::file_receipts::{Hold, Origin};
use crate::model::{Claim, Error, Node, NodeKind, Payload, Result, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::ports::{ExecutionQueue, Failure};
use crate::sqlite::SqliteStore;
use crate::workspace_vars::{interpolate, interpolate_value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::time::timeout;

pub const IR_VERSION: u32 = 14;
pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;
pub const MAX_TIMEOUT_MS: u64 = 30_000;
pub const MIN_TIMEOUT_MS: u64 = 100;
const MAX_URL: usize = 2_048;
const MAX_HEADERS: usize = 32;
const MAX_HEADER_NAME: usize = 64;
const MAX_HEADER_VALUE: usize = 1_024;
const MAX_QUERY: usize = 32;
const MAX_BODY: usize = 32_768;
/// Fields of a form sent urlencoded.
const MAX_FORM_FIELDS: usize = 32;
/// Parts of a multipart form, and how many of them may be files.
pub(crate) const MAX_PARTS: usize = 16;
const MAX_PART_FILES: usize = 4;
const MAX_PART_NAME: usize = 128;
const MAX_PART_FILENAME: usize = 180;
const MAX_RESPONSE_FILENAME: usize = 180;
/// What the helper answers when a response to keep is larger than a file may be.
const HELPER_FILE_TOO_LARGE: &str = "HTTP response exceeds the file size limit";
const MAX_PART_TYPE: usize = 100;
/// What the files of one request may weigh together: one File Vault file at
/// its largest.
pub const MAX_PARTS_BYTES: u64 = crate::workspace_files::MAX_FILE_BYTES as u64;
/// What the helper may answer: the 32 KiB it reads, with room for a body whose
/// characters are escaped, and the headers.
const MAX_REPLY_BYTES: usize = 262_144;
const HEADER_SUBSET: &[&str] = &[
    "content-type",
    "content-length",
    "cache-control",
    "etag",
    "location",
    "x-request-id",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    #[default]
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl HttpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub fn mutating(self) -> bool {
        !matches!(self, Self::Get)
    }
}

fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_MS
}

/// One part of a multipart form: a text, or a file of the File Vault.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormPart {
    pub name: String,
    /// The text of the part. A template.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// The id of a file in the workflow's workspace. A template, so the id
    /// can come from the step's input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_id: Option<String>,
    /// The name the file is sent under, when not its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    /// The type the file is sent as, when not its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
}

/// A name or file name that is written between quotes in a part's header:
/// no quote, backslash or line break may be in it.
fn header_safe(text: &str, limit: usize) -> bool {
    valid_text(text, limit, false) && !text.contains(['"', '\\'])
}

fn media_type(text: &str) -> bool {
    let token = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&byte))
    };
    text.len() <= MAX_PART_TYPE
        && text
            .split_once('/')
            .is_some_and(|(kind, sub)| token(kind) && token(sub))
}

impl FormPart {
    pub(crate) fn validate(&self) -> Result<()> {
        if !header_safe(&self.name, MAX_PART_NAME) || contains_secret_material(&self.name) {
            return Err(Error::Invalid(
                "a multipart part needs a name without quotes or line breaks".into(),
            ));
        }
        match (&self.value, &self.file_id) {
            (Some(value), None) => {
                if value.len() > MAX_BODY || contains_secret_material(value) {
                    return Err(Error::Invalid(
                        "a multipart value is too large or contains secret material".into(),
                    ));
                }
                if self.filename.is_some() || self.content_type.is_some() {
                    return Err(Error::Invalid(
                        "filename and content_type belong to a part with a file_id".into(),
                    ));
                }
            }
            (None, Some(file_id)) => {
                if !valid_text(file_id, 256, false) || contains_secret_material(file_id) {
                    return Err(Error::Invalid(
                        "a multipart file_id is empty or too long".into(),
                    ));
                }
                if let Some(filename) = &self.filename
                    && (!header_safe(filename, MAX_PART_FILENAME)
                        || filename.contains('/')
                        || contains_secret_material(filename))
                {
                    return Err(Error::Invalid(
                        "a multipart filename must be a plain file name".into(),
                    ));
                }
                if let Some(content_type) = &self.content_type
                    && !media_type(content_type)
                {
                    return Err(Error::Invalid(
                        "a multipart content_type must look like image/png".into(),
                    ));
                }
            }
            _ => {
                return Err(Error::Invalid(
                    "a multipart part has a value or a file_id, one of them".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpBinding {
    #[serde(default)]
    pub method: HttpMethod,
    pub url: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub query_params: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_json: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_text: Option<String>,
    /// A form sent as `application/x-www-form-urlencoded`: each value is a
    /// template, encoded after it is filled in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub body_form: BTreeMap<String, String>,
    /// A form sent as `multipart/form-data`: texts and File Vault files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_multipart: Vec<FormPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_env_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_profile_id: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub allow_private_hosts: bool,
    /// Explicit request ceiling for a mutating node that processes several items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mutating_items: Option<u32>,
    /// Ask for page after page and hand on the items of all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pagination: Option<crate::http_pagination::Pagination>,
    /// Keep the response as a file of the File Vault, in place of reading it
    /// into the step's output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_file: Option<ResponseFile>,
}

pub(crate) fn supports_item_dispatch(node: &Node) -> bool {
    node.http.as_ref().is_some_and(|binding| {
        if binding.pagination.is_some() || binding.response_file.is_some() {
            return false;
        }
        if binding.method.mutating() {
            return node.execute_once || binding.max_mutating_items.is_some();
        }
        binding.body_json.is_none()
            && binding.body_text.is_none()
            && binding.body_form.is_empty()
            && binding.body_multipart.is_empty()
    })
}

pub use crate::workflow_items::BoundedItemOutput;

pub fn claim_item_inputs(claim: &crate::model::Claim) -> Result<(Vec<Payload>, BoundedItemOutput)> {
    if !claim.item_mode || !supports_item_dispatch(&claim.node) {
        return Err(Error::Invalid("unsupported HTTP item dispatch".into()));
    }
    let (inputs, output) = BoundedItemOutput::start(&claim.input)?;
    if let Some(binding) = &claim.node.http
        && binding.method.mutating()
        && inputs.len() > binding.max_mutating_items.unwrap_or(1) as usize
    {
        return Err(Error::Invalid(
            "mutating HTTP item count exceeds the configured request ceiling".into(),
        ));
    }
    Ok((inputs, output))
}

/// How a response is kept as a file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResponseFile {
    /// The name the file gets: a template. Without it, the name the other
    /// side gives (`Content-Disposition`), then the end of the address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
}

impl ResponseFile {
    fn validate(&self) -> Result<()> {
        if let Some(name) = &self.filename
            && (name.trim().is_empty()
                || !valid_text(name, MAX_RESPONSE_FILENAME, false)
                || contains_secret_material(name))
        {
            return Err(Error::Invalid(
                "response_file.filename must be one line of up to 180 characters".into(),
            ));
        }
        Ok(())
    }
}

/// One part of a multipart form, ready to be sent.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedPart {
    pub name: String,
    /// The text of a text part.
    pub value: Option<String>,
    /// The file of a file part.
    pub file: Option<PartFile>,
}

/// The file of a part. `path` and `size_bytes` are set once the file was
/// found in the workflow's workspace (`SqliteStore::prepare_http`); a plan
/// only names it.
#[derive(Clone, Debug, PartialEq)]
pub struct PartFile {
    pub file_id: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub path: Option<PathBuf>,
    pub size_bytes: u64,
}

#[derive(Clone, Debug)]
pub struct PreparedHttp {
    pub method: HttpMethod,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    /// The parts of a multipart form, in place of `body`.
    pub parts: Vec<PreparedPart>,
    pub auth_env_var: Option<String>,
    pub credential_auth: Option<crate::credential_profiles::CredentialAuthSpec>,
    pub timeout_ms: u64,
    pub allow_private_hosts: bool,
    /// Keep the response as a file; the name is filled in already.
    pub response_file: Option<ResponseFile>,
}

/// True when an address holds a user name or password before its host
/// (`https://user:password@host/`). An `@` after the host is not one.
pub fn url_holds_credentials(url: &str) -> bool {
    url.split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .is_some_and(|authority| authority.contains('@'))
}

impl HttpBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.url, MAX_URL, false) || contains_secret_material(&self.url) {
            return Err(Error::Invalid(
                "HTTP url is empty, too large, or contains secret material".into(),
            ));
        }
        // Refused when the workflow is saved, not only when it runs: a
        // password in an address would be stored with the workflow.
        if url_holds_credentials(&self.url) {
            return Err(Error::Invalid(
                "HTTP url must not include credentials; use a credential profile or auth_env_var"
                    .into(),
            ));
        }
        let bodies = [
            self.body_json.is_some(),
            self.body_text.is_some(),
            !self.body_form.is_empty(),
            !self.body_multipart.is_empty(),
        ];
        if bodies.iter().filter(|given| **given).count() > 1 {
            return Err(Error::Invalid(
                "HTTP nodes accept one body: body_json, body_text, body_form or body_multipart"
                    .into(),
            ));
        }
        self.validate_forms()?;
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(Error::Invalid(
                "timeout_ms must be an integer from 100 to 30000".into(),
            ));
        }
        if let Some(limit) = self.max_mutating_items
            && (!(2..=16).contains(&limit)
                || !self.method.mutating()
                || self.pagination.is_some()
                || self.response_file.is_some())
        {
            return Err(Error::Invalid(
                "max_mutating_items must be 2 to 16 on a mutating HTTP binding without pagination or saved files".into(),
            ));
        }
        if self.headers.len() > MAX_HEADERS || self.query_params.len() > MAX_QUERY {
            return Err(Error::Invalid(
                "too many HTTP headers or query params".into(),
            ));
        }
        for (name, value) in self.headers.iter().chain(self.query_params.iter()) {
            reject_header(name, value)?;
        }
        if let Some(body) = &self.body_text
            && (body.len() > MAX_BODY || contains_secret_material(body))
        {
            return Err(Error::Invalid(
                "HTTP body_text is too large or contains secret material".into(),
            ));
        }
        if let Some(body) = &self.body_json {
            let encoded = serde_json::to_string(body).unwrap_or_default();
            if encoded.len() > MAX_BODY || contains_secret_material(&encoded) {
                return Err(Error::Invalid(
                    "HTTP body_json is too large or contains secret material".into(),
                ));
            }
        }
        if let Some(name) = &self.auth_env_var {
            if !valid_env_name(name) {
                return Err(Error::Invalid(
                    "auth_env_var must be an uppercase environment variable name".into(),
                ));
            }
            if contains_secret_material(name) {
                return Err(Error::Invalid(
                    "auth_env_var cannot contain raw secret material".into(),
                ));
            }
        }
        crate::credential_profiles::validate_optional_profile_id(
            self.credential_profile_id.as_deref(),
        )?;
        if let Some(pagination) = &self.pagination {
            pagination.validate(self.method)?;
        }
        if let Some(file) = &self.response_file {
            file.validate()?;
            // The pages of a list are items for the next step, not a file.
            if self.pagination.is_some() {
                return Err(Error::Invalid(
                    "response_file cannot be kept page after page".into(),
                ));
            }
        }
        Ok(())
    }
}

impl HttpBinding {
    fn sends_form(&self) -> bool {
        !self.body_form.is_empty() || !self.body_multipart.is_empty()
    }

    fn validate_forms(&self) -> Result<()> {
        if !self.sends_form() {
            return Ok(());
        }
        // The form writes its own Content-Type (for multipart, with the
        // boundary of the body that is built when the request is sent).
        if self
            .headers
            .keys()
            .any(|name| name.eq_ignore_ascii_case("content-type"))
        {
            return Err(Error::Invalid(
                "a form body sets its own Content-Type; remove the header".into(),
            ));
        }
        if self.body_form.len() > MAX_FORM_FIELDS {
            return Err(Error::Invalid(format!(
                "body_form takes up to {MAX_FORM_FIELDS} fields"
            )));
        }
        let mut size = 0;
        for (name, value) in &self.body_form {
            if !valid_text(name, MAX_PART_NAME, false)
                || contains_secret_material(name)
                || contains_secret_material(value)
            {
                return Err(Error::Invalid(
                    "a body_form field needs a name, and no secret material".into(),
                ));
            }
            size += name.len() + value.len();
        }
        if size > MAX_BODY {
            return Err(Error::Invalid("HTTP body_form is too large".into()));
        }
        if self.body_multipart.len() > MAX_PARTS {
            return Err(Error::Invalid(format!(
                "body_multipart takes up to {MAX_PARTS} parts"
            )));
        }
        let mut text = 0;
        let mut files = 0;
        for part in &self.body_multipart {
            part.validate()?;
            text += part.value.as_ref().map_or(0, String::len);
            files += usize::from(part.file_id.is_some());
        }
        if text > MAX_BODY {
            return Err(Error::Invalid(
                "the text of body_multipart is too large".into(),
            ));
        }
        if files > MAX_PART_FILES {
            return Err(Error::Invalid(format!(
                "body_multipart takes up to {MAX_PART_FILES} files"
            )));
        }
        // A page after page request would send the files again each time.
        if !self.body_multipart.is_empty() && self.pagination.is_some() {
            return Err(Error::Invalid(
                "body_multipart cannot be sent page after page".into(),
            ));
        }
        Ok(())
    }
}

fn reject_header(name: &str, value: &str) -> Result<()> {
    if !valid_text(name, MAX_HEADER_NAME, false) || !valid_text(value, MAX_HEADER_VALUE, false) {
        return Err(Error::Invalid("invalid HTTP header or query field".into()));
    }
    let lowered = name.to_ascii_lowercase();
    if matches!(
        lowered.as_str(),
        "authorization" | "proxy-authorization" | "cookie" | "set-cookie" | "x-api-key"
    ) || contains_secret_material(name)
        || contains_secret_material(value)
        || value.to_ascii_lowercase().contains("bearer ")
    {
        return Err(Error::Invalid(
            "HTTP config cannot include raw Authorization headers or secrets; use auth_env_var"
                .into(),
        ));
    }
    Ok(())
}

pub(crate) fn helper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("integrations/http_request.py")
}

fn parse_host(url: &str) -> Result<(String, String)> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| Error::Invalid("HTTP url must use http or https".into()))?;
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Only the part before the path can hold credentials: an `@` in a path
    // or a query (`/@author`, `?email=a@b.c`) is part of the address.
    if hostport.contains('@') {
        return Err(Error::Invalid(
            "HTTP url must not include credentials".into(),
        ));
    }
    if hostport.is_empty() {
        return Err(Error::Invalid("HTTP url is missing a host".into()));
    }
    let host = if let Some(stripped) = hostport.strip_prefix('[') {
        stripped.split(']').next().unwrap_or(stripped).to_owned()
    } else {
        hostport.split(':').next().unwrap_or(hostport).to_owned()
    };
    Ok((host, url.to_owned()))
}

fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(addr) => {
            let [a, b, ..] = addr.octets();
            addr.is_loopback()
                || addr.is_private()
                || addr.is_link_local()
                || addr.is_unspecified()
                || addr.is_broadcast()
                || addr.is_multicast()
                // Carrier-grade NAT: the metadata service of some clouds, and tailnets.
                || (a == 100 && (64..128).contains(&b))
                || a == 0
                || a >= 240
        }
        IpAddr::V6(addr) => {
            // An IPv4 address written inside an IPv6 one is judged as IPv4.
            if let Some(inner) = addr.to_ipv4_mapped() {
                return private_ip(IpAddr::V4(inner));
            }
            let parts = addr.segments();
            if parts[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let low = (u32::from(parts[6]) << 16) | u32::from(parts[7]);
                return private_ip(IpAddr::V4(low.into()));
            }
            addr.is_loopback()
                || addr.is_unique_local()
                || addr.is_unicast_link_local()
                || addr.is_unspecified()
                || addr.is_multicast()
        }
    }
}

pub fn host_is_private(host: &str) -> bool {
    let lowered = host.to_ascii_lowercase();
    if matches!(
        lowered.as_str(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0"
    ) {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return private_ip(ip);
    }
    if let Ok(addrs) = (host, 0).to_socket_addrs() {
        return addrs.into_iter().any(|addr| private_ip(addr.ip()));
    }
    false
}

pub fn enforce_host_policy(url: &str, allow_private_hosts: bool) -> Result<()> {
    let (host, _) = parse_host(url)?;
    if !allow_private_hosts && host_is_private(&host) {
        return Err(Error::Invalid(
            "private or loopback hosts require allow_private_hosts".into(),
        ));
    }
    Ok(())
}

fn append_query(url: &str, params: &BTreeMap<String, String>) -> String {
    if params.is_empty() {
        return url.to_owned();
    }
    let mut encoded = url.to_owned();
    encoded.push(if url.contains('?') { '&' } else { '?' });
    let query = params
        .iter()
        .map(|(key, value)| format!("{}={}", urlencoding(key), urlencoding(value)))
        .collect::<Vec<_>>()
        .join("&");
    encoded.push_str(&query);
    encoded
}

pub(crate) fn urlencoding(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn resolve_request(
    binding: &HttpBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<PreparedHttp> {
    binding.validate()?;
    let url = interpolate(&binding.url, vars, input)?;
    let mut headers = BTreeMap::new();
    for (name, value) in &binding.headers {
        headers.insert(name.clone(), interpolate(value, vars, input)?);
        reject_header(name, headers.get(name).map(String::as_str).unwrap_or(""))?;
    }
    let mut query = BTreeMap::new();
    for (name, value) in &binding.query_params {
        query.insert(name.clone(), interpolate(value, vars, input)?);
        reject_header(name, query.get(name).map(String::as_str).unwrap_or(""))?;
    }
    let url = append_query(&url, &query);
    if contains_secret_material(&url) {
        return Err(Error::Invalid(
            "resolved HTTP url cannot include secret material".into(),
        ));
    }
    enforce_host_policy(&url, binding.allow_private_hosts)?;
    let body = if let Some(json_body) = &binding.body_json {
        Some(
            serde_json::to_string(&interpolate_value(json_body, vars, input)?)
                .map_err(|_| Error::Invalid("invalid HTTP body_json".into()))?,
        )
    } else if let Some(text) = &binding.body_text {
        Some(interpolate(text, vars, input)?)
    } else if !binding.body_form.is_empty() {
        // Each value is encoded after it is filled in, so what a field of
        // the input holds cannot add or end a form field.
        let mut fields = Vec::with_capacity(binding.body_form.len());
        for (name, value) in &binding.body_form {
            let value = interpolate(value, vars, input)?;
            fields.push(format!("{}={}", urlencoding(name), urlencoding(&value)));
        }
        headers.insert(
            "Content-Type".into(),
            "application/x-www-form-urlencoded".into(),
        );
        Some(fields.join("&"))
    } else {
        None
    };
    let mut parts = Vec::with_capacity(binding.body_multipart.len());
    let mut text = 0;
    for part in &binding.body_multipart {
        let value = match &part.value {
            Some(value) => Some(interpolate(value, vars, input)?),
            None => None,
        };
        text += value.as_ref().map_or(0, String::len);
        let file = match &part.file_id {
            Some(file_id) => Some(PartFile {
                file_id: interpolate(file_id, vars, input)?.trim().to_owned(),
                filename: part.filename.clone(),
                content_type: part.content_type.clone(),
                path: None,
                size_bytes: 0,
            }),
            None => None,
        };
        parts.push(PreparedPart {
            name: part.name.clone(),
            value,
            file,
        });
    }
    if text > MAX_BODY
        || parts
            .iter()
            .any(|part| part.value.as_deref().is_some_and(contains_secret_material))
    {
        return Err(Error::Invalid(
            "resolved HTTP multipart text is too large or contains secret material".into(),
        ));
    }
    if let Some(body) = &body
        && (body.len() > MAX_BODY || contains_secret_material(body))
    {
        return Err(Error::Invalid(
            "resolved HTTP body is too large or contains secret material".into(),
        ));
    }
    let response_file = match &binding.response_file {
        Some(file) => {
            let filename = match &file.filename {
                Some(name) => Some(interpolate(name, vars, input)?),
                None => None,
            };
            let filled = ResponseFile { filename };
            filled.validate()?;
            // A name the node asks for must be a file name before the
            // request leaves, not only once a response has come back.
            kept_name(filled.filename.as_deref(), None, "")?;
            Some(filled)
        }
        None => None,
    };
    Ok(PreparedHttp {
        method: binding.method,
        url,
        headers,
        body,
        parts,
        auth_env_var: binding.auth_env_var.clone(),
        credential_auth: None,
        timeout_ms: binding.timeout_ms,
        allow_private_hosts: binding.allow_private_hosts,
        response_file,
    })
}

pub fn preview_output(node: &Node, prepared: &PreparedHttp, mut input: Payload) -> Result<Payload> {
    input.insert("planned".into(), Value::Bool(true));
    input.insert("kind".into(), json!("http"));
    input.insert("node_id".into(), Value::String(node.id.clone()));
    input.insert("method".into(), json!(prepared.method.as_str()));
    input.insert("url".into(), json!(prepared.url));
    input.insert("timeout_ms".into(), json!(prepared.timeout_ms));
    input.insert(
        "allow_private_hosts".into(),
        json!(prepared.allow_private_hosts),
    );
    if let Some(name) = &prepared.auth_env_var {
        input.insert("auth_env_var".into(), json!(name));
    }
    input.insert("headers_subset".into(), redact_headers(&prepared.headers));
    if !prepared.parts.is_empty() {
        // What would be sent, by name: no text and no file content.
        let parts: Vec<Value> = prepared
            .parts
            .iter()
            .map(|part| match &part.file {
                Some(file) => json!({ "name": part.name, "file_id": file.file_id }),
                None => json!({
                    "name": part.name,
                    "text_bytes": part.value.as_ref().map_or(0, String::len),
                }),
            })
            .collect();
        input.insert("multipart".into(), Value::Array(parts));
    }
    if let Some(pagination) = node.http.as_ref().and_then(|http| http.pagination.as_ref()) {
        input.insert("pagination".into(), pagination.summary());
    }
    if let Some(file) = &prepared.response_file {
        input.insert("response_file".into(), json!({ "filename": file.filename }));
    }
    crate::model::validate_payload(&input)?;
    Ok(input)
}

pub fn redact_headers(headers: &BTreeMap<String, String>) -> Value {
    let mut subset = Map::new();
    for (name, value) in headers {
        let lowered = name.to_ascii_lowercase();
        if lowered.contains("authorization") || contains_secret_material(value) {
            subset.insert(name.clone(), json!("[redacted]"));
        } else if HEADER_SUBSET.contains(&lowered.as_str()) || headers.len() <= 8 {
            subset.insert(name.clone(), json!(value));
        }
    }
    Value::Object(subset)
}

pub fn apply_response(input: Payload, response: HttpResponse) -> Result<Payload> {
    apply_kept_response(input, response, None)
}

/// `apply_response`, with the file the response was kept as. The file's id
/// is also at the top of the output, where a `media` step and a multipart
/// part (`{{input.file_id}}`) look for one.
pub fn apply_kept_response(
    mut input: Payload,
    response: HttpResponse,
    file: Option<Value>,
) -> Result<Payload> {
    if let Some(file) = file {
        if let Some(id) = file.get("file_id") {
            input.insert("file_id".into(), id.clone());
        }
        input.insert("file".into(), file);
    }
    input.insert("kind".into(), json!("http"));
    input.insert("status".into(), json!(response.status));
    input.insert("ok".into(), json!(response.ok));
    input.insert("headers_subset".into(), response.headers_subset);
    input.insert("body_json_or_text".into(), response.body_json_or_text);
    input.insert("duration_ms".into(), json!(response.duration_ms));
    if response.truncated {
        input.insert("truncated".into(), json!(true));
        input.insert("truncated_fields".into(), json!(["body_json_or_text"]));
    }
    let encoded = serde_json::to_string(&input).unwrap_or_default();
    if contains_secret_material(&encoded) {
        input = redact_payload(input);
    }
    // A text body is cut to what a step may hand on together with what the
    // run already carries; a JSON body is not, and is refused below.
    if matches!(input.get("body_json_or_text"), Some(Value::String(_))) {
        crate::model::fit_payload(&mut input, &["body_json_or_text"]);
    }
    crate::model::validate_payload(&input)
        .map_err(|_| Error::Invalid("the response does not fit a step's output (64 KiB)".into()))?;
    Ok(input)
}

fn redact_payload(input: Payload) -> Payload {
    match crate::workflow_nodes::redact_value(&Value::Object(input)) {
        Value::Object(map) => map,
        other => {
            let mut map = Map::new();
            map.insert("value".into(), other);
            map
        }
    }
}

#[derive(Clone, Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub ok: bool,
    pub headers_subset: Value,
    pub body_json_or_text: Value,
    pub duration_ms: u64,
    /// The body was longer than is read and is text cut at that length.
    pub truncated: bool,
    /// The body, when it was kept as a file in place of being read.
    pub saved: Option<SavedBody>,
}

/// A response body the helper wrote to a private file of this process. The
/// file is removed when the last copy of this is dropped, whatever became of
/// the step.
#[derive(Clone, Debug)]
pub struct SavedBody {
    held: Arc<TempBody>,
    pub size_bytes: u64,
    pub content_type: Option<String>,
    pub suggested_filename: Option<String>,
}

impl SavedBody {
    pub fn path(&self) -> &Path {
        &self.held.path
    }
}

#[derive(Debug)]
struct TempBody {
    folder: PathBuf,
    path: PathBuf,
}

impl TempBody {
    /// An empty file only this user can read, in a folder of its own. The
    /// helper writes into it; it does not create it.
    fn create() -> std::io::Result<Self> {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        static CALLS: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.subsec_nanos());
        let folder = std::env::temp_dir().join(format!(
            "reddington-http-{}-{}-{nanos}",
            std::process::id(),
            CALLS.fetch_add(1, Ordering::Relaxed)
        ));
        // `create` fails on a name that exists, link or not; nothing is followed.
        std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let path = folder.join("body");
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        if let Err(error) = made {
            let _ = std::fs::remove_dir_all(&folder);
            return Err(error);
        }
        Ok(Self { folder, path })
    }
}

impl Drop for TempBody {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Why a call failed, with the reason when there is one to give.
pub type HttpFailure = (Failure, Option<&'static str>);

const TOO_LARGE: &str =
    "the response is larger than the 32 KiB an HTTP step reads and is JSON, which cannot be cut";
const FILE_TOO_LARGE: &str =
    "response_file: the response is larger than the 10 MiB a File Vault file may be";

pub async fn dispatch(prepared: &PreparedHttp) -> std::result::Result<HttpResponse, Failure> {
    dispatch_explained(prepared)
        .await
        .map_err(|(failure, _)| failure)
}

/// `dispatch`, saying why when the response itself is the reason. A response
/// that is too large is the same on the next try: it is not a passing fault.
/// It used to be reported as one, so the request was sent again and again
/// before the step failed with no reason given.
pub async fn dispatch_explained(
    prepared: &PreparedHttp,
) -> std::result::Result<HttpResponse, HttpFailure> {
    dispatch_with_outcome(prepared).await.0
}

/// The state of the outbound request is independent of whether local
/// response decoding or settlement can produce a workflow output.
pub async fn dispatch_with_outcome(
    prepared: &PreparedHttp,
) -> (
    std::result::Result<HttpResponse, HttpFailure>,
    crate::dispatch_receipts::EffectOutcome,
) {
    use crate::dispatch_receipts::EffectOutcome;
    match send(prepared).await {
        Ok(response) => (Ok(response), EffectOutcome::Acknowledged),
        Err(Sent::BeforeSend(failure)) => (Err((failure, None)), EffectOutcome::NotSent),
        Err(Sent::Failed(failure)) => (Err((failure, None)), EffectOutcome::Indeterminate),
        Err(Sent::TooLarge) => (
            Err((Failure::InvalidOutput, Some(TOO_LARGE))),
            EffectOutcome::Indeterminate,
        ),
        Err(Sent::FileTooLarge) => (
            Err((Failure::InvalidOutput, Some(FILE_TOO_LARGE))),
            EffectOutcome::Indeterminate,
        ),
    }
}

enum Sent {
    BeforeSend(Failure),
    Failed(Failure),
    TooLarge,
    FileTooLarge,
}

impl From<Failure> for Sent {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

/// The parts as the helper reads them: a text, or the path of a file that
/// was found in the workflow's workspace. A file part that was only named
/// (a plan) is not sent.
fn helper_parts(parts: &[PreparedPart]) -> Option<Vec<Value>> {
    parts
        .iter()
        .map(|part| match (&part.value, &part.file) {
            (Some(value), None) => Some(json!({ "name": part.name, "value": value })),
            (None, Some(file)) => Some(json!({
                "name": part.name,
                "path": file.path.as_ref()?,
                "filename": file.filename.as_deref()?,
                "content_type": file.content_type.as_deref()?,
            })),
            _ => None,
        })
        .collect()
}

async fn send(prepared: &PreparedHttp) -> std::result::Result<HttpResponse, Sent> {
    let started = Instant::now();
    let multipart = if prepared.parts.is_empty() {
        None
    } else {
        Some(helper_parts(&prepared.parts).ok_or(Sent::BeforeSend(Failure::InvalidOutput))?)
    };
    // Where the helper writes a response that is kept as a file.
    let keep = match &prepared.response_file {
        Some(_) => Some(Arc::new(
            TempBody::create().map_err(|_| Sent::BeforeSend(Failure::Transient))?,
        )),
        None => None,
    };
    let payload = json!({
        "method": prepared.method.as_str(),
        "url": prepared.url,
        "headers": prepared.headers,
        "body": prepared.body,
        "multipart": multipart,
        "save_to": keep.as_ref().map(|held| held.path.clone()),
        "auth_env_var": prepared.auth_env_var,
        "credential_auth": prepared.credential_auth,
        "timeout_ms": prepared.timeout_ms,
        "allow_private_hosts": prepared.allow_private_hosts,
    });
    let encoded =
        serde_json::to_vec(&payload).map_err(|_| Sent::BeforeSend(Failure::InvalidOutput))?;
    let mut command = Command::new("/usr/bin/python3");
    command
        .args(["-I", "-u"])
        .arg(helper_path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Some(name) = &prepared.auth_env_var
        && let Some(value) = std::env::var_os(name)
    {
        command.env(name, value);
    }
    if let Some(auth) = &prepared.credential_auth {
        crate::oauth_connections::refresh_for_env(&auth.env_var_name).await;
        if let Some(value) = crate::oauth_connections::secret_value(&auth.env_var_name) {
            command.env(&auth.env_var_name, value);
        }
        if let Some(name) = &auth.secondary_env_var_name
            && let Some(value) = std::env::var_os(name)
        {
            command.env(name, value);
        }
    }
    let mut child = command
        .spawn()
        .map_err(|_| Sent::BeforeSend(Failure::Transient))?;
    let mut stdin = child.stdin.take().ok_or(Failure::Transient)?;
    stdin
        .write_all(&encoded)
        .await
        .map_err(|_| Failure::Transient)?;
    drop(stdin);
    let mut stdout = child.stdout.take().ok_or(Failure::Transient)?;
    let mut output = Vec::new();
    let wait = Duration::from_millis(prepared.timeout_ms.saturating_add(2_000));
    let status = timeout(wait, async {
        (&mut stdout)
            .take(MAX_REPLY_BYTES as u64 + 1)
            .read_to_end(&mut output)
            .await
            .map_err(|_| Failure::Transient)?;
        child.wait().await.map_err(|_| Failure::Transient)
    })
    .await
    .map_err(|_| Failure::Transient)??;
    if output.len() > MAX_REPLY_BYTES {
        return Err(Sent::TooLarge);
    }
    let body: Value = serde_json::from_slice(&output).map_err(|_| Failure::InvalidOutput)?;
    if body.get("error").and_then(Value::as_str) == Some("HTTP response exceeds the size limit") {
        return Err(Sent::TooLarge);
    }
    if body.get("error").and_then(Value::as_str) == Some(HELPER_FILE_TOO_LARGE) {
        return Err(Sent::FileTooLarge);
    }
    if !status.success() || body.get("ok_helper") != Some(&Value::Bool(true)) {
        return Err(Failure::Transient.into());
    }
    let status_code = body
        .get("status")
        .and_then(Value::as_u64)
        .ok_or(Failure::InvalidOutput)? as u16;
    let headers_subset = body
        .get("headers_subset")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let body_json_or_text = body
        .get("body_json_or_text")
        .cloned()
        .unwrap_or(Value::Null);
    // The helper says how much it wrote; a response that was not a success
    // is read as any other, and nothing is kept.
    let saved = match (keep, body.get("saved_bytes").and_then(Value::as_u64)) {
        (Some(held), Some(size_bytes)) => Some(SavedBody {
            held,
            size_bytes,
            content_type: body
                .get("content_type")
                .and_then(Value::as_str)
                .filter(|kind| media_type(kind))
                .map(str::to_owned),
            suggested_filename: body
                .get("suggested_filename")
                .and_then(Value::as_str)
                .map(str::to_owned),
        }),
        _ => None,
    };
    Ok(HttpResponse {
        status: status_code,
        ok: (200..300).contains(&status_code),
        headers_subset: redact_header_value(headers_subset),
        body_json_or_text: crate::workflow_nodes::redact_value(&body_json_or_text),
        duration_ms: started.elapsed().as_millis() as u64,
        truncated: body.get("truncated") == Some(&Value::Bool(true)),
        saved,
    })
}

fn redact_header_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut next = Map::new();
            let mut removed = false;
            for (key, item) in map {
                if contains_secret_material(&key) {
                    removed = true;
                    continue;
                }
                if key.to_ascii_lowercase().contains("authorization") {
                    next.insert(key, json!("[redacted]"));
                } else {
                    next.insert(key, crate::workflow_nodes::redact_value(&item));
                }
            }
            if removed {
                crate::workflow_nodes::mark_redacted_keys(&mut next);
            }
            Value::Object(next)
        }
        other => crate::workflow_nodes::redact_value(&other),
    }
}

impl SqliteStore {
    pub fn prepare_http(
        &self,
        workflow_id: &str,
        node: &Node,
        input: &Payload,
    ) -> Result<PreparedHttp> {
        let scoped = self.scoped_input_for_workflow(workflow_id, input);
        self.prepare_http_scoped(workflow_id, node, &scoped)
    }

    pub fn prepare_http_for_run(
        &self,
        run_id: i64,
        node: &Node,
        input: &Payload,
    ) -> Result<PreparedHttp> {
        let view = ExecutionQueue::run(self, run_id)?;
        let scoped = self.scoped_input_for_run(run_id, input);
        self.prepare_http_scoped(&view.workflow_id, node, &scoped)
    }

    pub fn prepare_item_http(
        &self,
        claim: &crate::model::Claim,
        input: &Payload,
        now: i64,
    ) -> Result<(PreparedHttp, Option<String>)> {
        crate::sqlite::valid_lease(&self.connection, claim, now)?;
        self.authorize_llm_dispatch(claim.run_id, &claim.node.id)?;
        let request = self.prepare_http_for_run(claim.run_id, &claim.node, input)?;
        let scope = request
            .method
            .mutating()
            .then(|| {
                let view = self.run(claim.run_id)?;
                self.workflow_workspace_id(&view.workflow_id)
            })
            .transpose()?;
        Ok((request, scope))
    }

    fn prepare_http_scoped(
        &self,
        workflow_id: &str,
        node: &Node,
        scoped: &Payload,
    ) -> Result<PreparedHttp> {
        if node.kind != NodeKind::Http {
            return Err(Error::Invalid("expected an HTTP node".into()));
        }
        let binding = node
            .http
            .as_ref()
            .ok_or_else(|| Error::Invalid("HTTP nodes require an HTTP binding".into()))?;
        let vars = self.vars_for_workflow(workflow_id)?;
        let mut prepared = resolve_request(binding, &vars, scoped)?;
        if let Some(profile_id) = binding.credential_profile_id.as_deref() {
            prepared.credential_auth =
                Some(self.credential_auth_for_workflow(workflow_id, profile_id)?);
        }
        self.find_part_files(workflow_id, &mut prepared.parts)?;
        Ok(prepared)
    }

    /// Finds the files of a multipart form in the File Vault of the
    /// workflow's own workspace. A file of another workspace is not found.
    fn find_part_files(&self, workflow_id: &str, parts: &mut [PreparedPart]) -> Result<()> {
        if parts.iter().all(|part| part.file.is_none()) {
            return Ok(());
        }
        // A workflow whose workspace cannot be read sends no file: none is
        // looked for in another workspace instead.
        let workspace_id = self.workflow_workspace_id(workflow_id).map_err(|_| {
            Error::Invalid(format!(
                "{PART_ERROR}: the workspace of the workflow could not be read"
            ))
        })?;
        let mut total = 0;
        for part in parts {
            let Some(file) = part.file.as_mut() else {
                continue;
            };
            let (stored, path) = self
                .workspace_file_path(&file.file_id, Some(&workspace_id))
                .map_err(|_| {
                    Error::Invalid(format!(
                        "{PART_ERROR}: part {:?} names no file of this workspace's File Vault",
                        part.name
                    ))
                })?;
            file.size_bytes = u64::try_from(stored.size_bytes).unwrap_or(0);
            total += file.size_bytes;
            if file.filename.is_none() {
                // A stored name is letters, digits, dots, dashes, underscores
                // and spaces; anything else is not written into a header.
                file.filename = Some(if header_safe(&stored.filename, MAX_PART_FILENAME) {
                    stored.filename
                } else {
                    "file".into()
                });
            }
            if file.content_type.is_none() {
                file.content_type = Some(if media_type(&stored.mime_type) {
                    stored.mime_type
                } else {
                    "application/octet-stream".into()
                });
            }
            file.path = Some(path);
        }
        if total > MAX_PARTS_BYTES {
            return Err(Error::Invalid(format!(
                "{PART_ERROR}: the files weigh more than {} MiB together",
                MAX_PARTS_BYTES / (1024 * 1024)
            )));
        }
        Ok(())
    }
}

/// How the reason of a failed step starts when a file of a multipart form
/// could not be sent. The worker hands these reasons on to the run.
pub const PART_ERROR: &str = "body_multipart";

/// The reason to show for an error of preparing an HTTP step, when it is
/// one about the files of a form. Other errors keep the bare failure.
pub fn preparing_reason(error: &Error) -> Option<String> {
    match error {
        Error::Invalid(message) if message.starts_with(PART_ERROR) => Some(message.clone()),
        Error::Invalid(message) if message.starts_with(FILE_ERROR) => Some(message.clone()),
        _ => None,
    }
}

/// How the reason of a failed step starts when its response could not be
/// kept as a file.
pub const FILE_ERROR: &str = "response_file";

/// The name a kept response gets: the one the node asks for, which must be
/// a file name; else the one the other side suggests, then the end of the
/// address, each only if it is a file name; else `response`.
fn kept_name(wanted: Option<&str>, suggested: Option<&str>, url: &str) -> Result<String> {
    use crate::workspace_files::sanitize_filename;
    if let Some(name) = wanted {
        return sanitize_filename(name)
            .map_err(|_| Error::Invalid(format!("{FILE_ERROR}: {name:?} is not a file name")));
    }
    let from_address = url
        .split(['?', '#'])
        .next()
        .and_then(|address| address.split_once("://"))
        .and_then(|(_, rest)| rest.split_once('/'))
        .and_then(|(_, path)| path.rsplit('/').next())
        .filter(|last| !last.is_empty());
    Ok(suggested
        .and_then(|name| sanitize_filename(name).ok())
        .or_else(|| from_address.and_then(|name| sanitize_filename(name).ok()))
        .unwrap_or_else(|| "response".into()))
}

impl SqliteStore {
    /// Where a response kept as a file will go: the workspace the workflow
    /// is in as the request leaves. A workflow whose workspace cannot be
    /// read keeps no file: nothing is put into another workspace instead.
    pub fn response_file_workspace(
        &self,
        workflow_id: &str,
        request: &PreparedHttp,
    ) -> Result<Option<String>> {
        if request.response_file.is_none() {
            return Ok(None);
        }
        self.workflow_workspace_id(workflow_id)
            .map(Some)
            .map_err(|_| {
                Error::Invalid(format!(
                    "{FILE_ERROR}: the workspace of the workflow could not be read"
                ))
            })
    }

    /// Stores a response that was kept as a file and settles its step, in
    /// one database call: the step must still be this worker's, the
    /// workflow must still be in the workspace it was in as the request
    /// left, and the file is taken back if the step cannot be finished.
    pub fn settle_kept_response(
        &mut self,
        claim: &Claim,
        request: &PreparedHttp,
        saved: &SavedBody,
        workspace_id: Option<&str>,
        response: HttpResponse,
        now: i64,
    ) -> Result<()> {
        self.keep_response_then(claim, request, saved, workspace_id, now, |store, file| {
            let output = apply_kept_response(claim.input.clone(), response, Some(file))?;
            ExecutionQueue::finish(store, claim, &output, now)
        })
    }

    /// The same, with what settles the step handed in. The file is stored
    /// only for a step that is still leased to the worker; it is held by a
    /// receipt until `settle` has succeeded, and deleted if it has not.
    pub fn keep_response_then<T>(
        &mut self,
        claim: &Claim,
        request: &PreparedHttp,
        saved: &SavedBody,
        workspace_id: Option<&str>,
        now: i64,
        settle: impl FnOnce(&mut Self, Value) -> Result<T>,
    ) -> Result<T> {
        let refused = |message: &str| Error::Invalid(format!("{FILE_ERROR}: {message}"));
        crate::sqlite::valid_lease(&self.connection, claim, now)?;
        let workflow_id = self.run(claim.run_id)?.workflow_id;
        let workspace_id =
            workspace_id.ok_or_else(|| refused("the request was prepared without a workspace"))?;
        let current = self
            .workflow_workspace_id(&workflow_id)
            .map_err(|_| refused("the workspace of the workflow could not be read"))?;
        if current != workspace_id {
            return Err(refused(
                "the workflow changed workspace while the request was out",
            ));
        }
        let hold = Hold {
            origin: Origin::HttpResponse,
            workflow_id,
            run_id: Some(claim.run_id),
            node_id: Some(claim.node.id.clone()),
        };
        let file = self.keep_response_file(workspace_id, request, saved, &hold)?;
        let id = [file
            .get("file_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()];
        match settle(self, file) {
            Ok(done) => {
                // Should this fail, recovery finds the step holding the file.
                let _ = self.release_file_receipts(&id);
                Ok(done)
            }
            Err(error) => {
                self.take_back_held_files(workspace_id, &id);
                Err(error)
            }
        }
    }

    /// Puts a response that was kept as a file into the File Vault of the
    /// workspace it is told, held by a receipt, and says what it is there:
    /// its id, name, type, size and SHA-256. Nothing of its content.
    fn keep_response_file(
        &mut self,
        workspace_id: &str,
        request: &PreparedHttp,
        saved: &SavedBody,
        hold: &Hold,
    ) -> Result<Value> {
        let refused = |message: &str| Error::Invalid(format!("{FILE_ERROR}: {message}"));
        let wanted = request
            .response_file
            .as_ref()
            .and_then(|file| file.filename.as_deref());
        let name = kept_name(wanted, saved.suggested_filename.as_deref(), &request.url)?;
        let bytes = std::fs::read(saved.path())
            .map_err(|_| Error::Storage("the kept response could not be read".into()))?;
        if bytes.len() as u64 != saved.size_bytes {
            return Err(Error::Storage("the kept response changed size".into()));
        }
        if bytes.is_empty() {
            return Err(refused("the response has no body"));
        }
        let stored = self
            .upload_held_file(
                workspace_id,
                &name,
                saved.content_type.as_deref(),
                &bytes,
                hold,
            )
            .map_err(|error| match error {
                Error::Invalid(message) => refused(&message),
                other => other,
            })?
            .file;
        Ok(json!({
            "file_id": stored.id,
            "filename": stored.filename,
            "mime_type": stored.mime_type,
            "size_bytes": stored.size_bytes,
            "sha256": stored.sha256,
            "kind": stored.kind,
        }))
    }
}

pub fn planned_http(
    store: &SqliteStore,
    workflow_id: &str,
    node: &Node,
    input: Payload,
) -> Result<Payload> {
    let prepared = store.prepare_http(workflow_id, node, &input)?;
    preview_output(node, &prepared, input)
}

pub fn planned_http_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .http
        .as_ref()
        .ok_or_else(|| Error::Invalid("HTTP nodes require an HTTP binding".into()))?;
    let vars = crate::workspace_vars::vars_for_run_tx(tx, run)?;
    let prepared = resolve_request(binding, &vars, &input)?;
    preview_output(node, &prepared, input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_receipts::testing::{Home, bytes_on_disk, files, leased, publish, store};
    use serde_json::json;

    #[test]
    fn network_preparation_uses_run_scope_not_preview_history() {
        use crate::ports::WorkflowStore;
        let mut store = SqliteStore::open(":memory:").unwrap();
        let workflow: crate::model::Workflow = serde_json::from_value(json!({
            "schema_version":25,"id":"network-scope","name":"Network scope",
            "permission_mode":"full_access",
            "nodes":[
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"http","kind":"http","http":{
                    "method":"POST","url":"http://127.0.0.1:9/test","allow_private_hosts":true,
                    "body_json":{"later":"{{later.marker}}","prompt":"{{trigger.prompt}}"}
                }},
                {"id":"extract","kind":"web_extract","web_extract":{
                    "html_input":"<p>{{later.marker}} / {{trigger.prompt}}</p>","mode":"text"
                }},
                {"id":"later","kind":"set","fields":{"marker":"from-previous-run"}}
            ],
            "edges":[
                {"from":"start","from_port":"main","to":"http","to_port":"main"},
                {"from":"http","from_port":"main","to":"extract","to_port":"main"},
                {"from":"extract","from_port":"main","to":"later","to_port":"main"}
            ]
        }))
        .unwrap();
        store
            .publish(crate::model::Publication {
                workflow: workflow.clone(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let start = |prompt: &str| crate::model::StartRun {
            workflow_id: "network-scope".into(),
            input: Payload::from_iter([("prompt".into(), json!(prompt))]),
            idempotency_key: None,
            revision: None,
            stop_after: None,
        };
        let first = store.submit(start("old"), 1).unwrap();
        for now in 2..20 {
            let Some(claim) = store.claim("network-scope-worker", now).unwrap() else {
                break;
            };
            let mut output = claim.input.clone();
            if claim.node.id == "later" {
                output.insert("marker".into(), json!("from-previous-run"));
            }
            store.finish(&claim, &output, now).unwrap();
        }
        assert_eq!(store.run(first.run_id).unwrap().state, "succeeded");
        let second = store.submit(start("new"), 30).unwrap();
        let input = start("new").input;
        let http = workflow.node("http").unwrap();
        let prepared = store
            .prepare_http_for_run(second.run_id, http, &input)
            .unwrap();
        let body: Value = serde_json::from_str(prepared.body.as_deref().unwrap()).unwrap();
        assert_eq!(body, json!({"later":"{{later.marker}}","prompt":"new"}));
        let extract = store
            .prepare_web_extract_for_run(second.run_id, workflow.node("extract").unwrap(), &input)
            .unwrap();
        assert_eq!(
            extract.html_input.as_deref(),
            Some("<p>{{later.marker}} / new</p>")
        );
        // The editor's explicit preview retains its useful historical fallback.
        let preview = store.prepare_http("network-scope", http, &input).unwrap();
        assert!(preview.body.unwrap().contains("from-previous-run"));
    }

    fn binding() -> HttpBinding {
        serde_json::from_value(json!({
            "method": "GET",
            "url": "{{vars.API_BASE}}/status",
            "allow_private_hosts": true
        }))
        .unwrap()
    }

    #[test]
    fn a_response_file_is_one_way_to_read_a_response() {
        let kept = |extra: Value| with_body(json!({"response_file": extra}));
        assert_eq!(
            kept(json!({})).unwrap().response_file,
            Some(ResponseFile::default())
        );
        let named = kept(json!({"filename": "report-{{input.id}}.pdf"})).unwrap();
        // The name is filled in when the request is prepared, and shown in a plan.
        let mut input = Payload::new();
        input.insert("id".into(), json!(42));
        let prepared = resolve_request(&named, &BTreeMap::new(), &input).unwrap();
        assert_eq!(
            prepared.response_file.as_ref().unwrap().filename.as_deref(),
            Some("report-42.pdf")
        );
        // A field the binding does not have is refused: a path is never taken.
        assert!(kept(json!({"path": "/tmp/x"})).is_err());
        for bad in [
            json!({"filename": "a\nb"}),
            json!({"filename": " "}),
            json!({"filename": "x".repeat(181)}),
            json!({"filename": key_shaped()}),
        ] {
            assert!(kept(bad.clone()).is_err(), "{bad}");
        }
        let paged = with_body(json!({
            "method": "GET", "response_file": {},
            "pagination": {"mode": "page_number", "param": "page"}
        }));
        assert!(paged.unwrap_err().to_string().contains("page after page"));
        // A binding without the field is written as before.
        assert!(
            serde_json::to_value(binding())
                .unwrap()
                .get("response_file")
                .is_none()
        );
    }

    #[test]
    fn the_name_of_a_kept_response() {
        let name = |wanted, suggested, url| kept_name(wanted, suggested, url);
        let url = "https://api.example.com/files/export.csv?token=1#top";
        assert_eq!(
            name(Some("mine.txt"), Some("theirs.txt"), url).unwrap(),
            "mine.txt"
        );
        assert_eq!(name(None, Some("theirs.txt"), url).unwrap(), "theirs.txt");
        assert_eq!(name(None, None, url).unwrap(), "export.csv");
        assert_eq!(
            name(None, Some("../.."), "https://api.example.com/").unwrap(),
            "response"
        );
        assert_eq!(
            name(None, None, "https://api.example.com").unwrap(),
            "response"
        );
        // What the node asks for must be a file name; what the other side
        // suggests is only ever read as one.
        let refused = name(Some("../../etc/passwd"), None, url)
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("response_file: ") && refused.contains("is not a file name"),
            "{refused}"
        );
        assert_eq!(name(None, Some("a/b/c d;e.txt"), url).unwrap(), "c d_e.txt");
        assert_eq!(
            preparing_reason(&Error::Invalid(refused.clone())).as_deref(),
            Some(refused.trim_start_matches("invalid input: "))
        );
    }

    #[test]
    fn the_file_a_response_is_written_to_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let held = TempBody::create().unwrap();
        let (folder, path) = (held.folder.clone(), held.path.clone());
        assert_eq!(
            std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        // Two at once do not share a file.
        assert_ne!(TempBody::create().unwrap().path, path);
        let saved = SavedBody {
            held: Arc::new(held),
            size_bytes: 0,
            content_type: None,
            suggested_filename: None,
        };
        let copy = saved.clone();
        drop(saved);
        assert!(copy.path().exists(), "removed while a copy is held");
        drop(copy);
        assert!(!folder.exists(), "left behind");
    }

    /// Built here: no key-shaped literal lives in the repository.
    fn key_shaped() -> String {
        format!("sk-{}", "p6Q7".repeat(6))
    }

    fn with_body(body: Value) -> Result<HttpBinding> {
        let mut config = json!({"method": "POST", "url": "https://api.example.com/upload"});
        config
            .as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        let binding: HttpBinding =
            serde_json::from_value(config).map_err(|error| Error::Invalid(error.to_string()))?;
        binding.validate()?;
        Ok(binding)
    }

    #[test]
    fn a_form_is_encoded_after_its_values_are_filled_in() {
        let binding = with_body(json!({"body_form": {
            "name": "{{input.name}}", "grant type": "client_credentials", "empty": ""
        }}))
        .unwrap();
        let mut input = Payload::new();
        // What a field of the input holds cannot add or end a form field.
        input.insert("name".into(), json!("Ada & Bob=1\nx"));
        let prepared = resolve_request(&binding, &BTreeMap::new(), &input).unwrap();
        assert_eq!(
            prepared.body.as_deref(),
            Some("empty=&grant%20type=client_credentials&name=Ada%20%26%20Bob%3D1%0Ax")
        );
        assert_eq!(
            prepared.headers.get("Content-Type").map(String::as_str),
            Some("application/x-www-form-urlencoded")
        );
        assert!(prepared.parts.is_empty());
        // Saved and read back, the fields are as they were.
        let saved = serde_json::to_value(&binding).unwrap();
        assert_eq!(saved["body_form"]["grant type"], "client_credentials");
        assert_eq!(saved.get("body_multipart"), None);
    }

    #[test]
    fn one_body_and_only_forms_that_can_be_sent() {
        for body in [
            json!({"body_json": {"a": 1}, "body_form": {"a": "1"}}),
            json!({"body_text": "a", "body_multipart": [{"name": "a", "value": "1"}]}),
            json!({"body_form": {"a": "1"}, "body_multipart": [{"name": "a", "value": "1"}]}),
        ] {
            let refused = with_body(body).unwrap_err().to_string();
            assert!(refused.contains("one body"), "{refused}");
        }
        for (body, part) in [
            (
                json!({"body_form": {"a": "1"}, "headers": {"content-type": "text/plain"}}),
                "own Content-Type",
            ),
            (
                json!({"body_multipart": [{"name": "a", "value": "1"}], "headers": {"Content-Type": "multipart/form-data"}}),
                "own Content-Type",
            ),
            (json!({"body_form": {"": "1"}}), "needs a name"),
            (
                json!({"body_form": {"note": key_shaped()}}),
                "secret material",
            ),
            (
                json!({"body_multipart": [{"name": "a\"b", "value": "1"}]}),
                "without quotes",
            ),
            (
                json!({"body_multipart": [{"name": "a\r\nX-Injected: 1", "value": "1"}]}),
                "without quotes",
            ),
            (json!({"body_multipart": [{"name": "a"}]}), "one of them"),
            (
                json!({"body_multipart": [{"name": "a", "value": "1", "file_id": "wf_1"}]}),
                "one of them",
            ),
            (
                json!({"body_multipart": [{"name": "a", "value": "1", "filename": "a.txt"}]}),
                "belong to a part with a file_id",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": "wf_1", "filename": "../a.txt"}]}),
                "plain file name",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": "wf_1", "filename": "a\".txt"}]}),
                "plain file name",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": "wf_1", "content_type": "image/png\r\nX: 1"}]}),
                "image/png",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": "wf_1", "content_type": "png"}]}),
                "image/png",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": ""}]}),
                "file_id is empty",
            ),
            (
                json!({"body_multipart": [{"name": "a", "file_id": "wf_1"}], "pagination": {"mode": "page_number", "param": "page"}}),
                "page after page",
            ),
        ] {
            let refused = with_body(body.clone()).unwrap_err().to_string();
            assert!(refused.contains(part), "{body}: {refused}");
        }
        let files: Vec<Value> = (0..5)
            .map(|n| json!({"name": format!("f{n}"), "file_id": "wf_1"}))
            .collect();
        let refused = with_body(json!({"body_multipart": files}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("up to 4 files"), "{refused}");
        let parts: Vec<Value> = (0..17)
            .map(|n| json!({"name": format!("p{n}"), "value": "v"}))
            .collect();
        let refused = with_body(json!({"body_multipart": parts}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("up to 16 parts"), "{refused}");
        let fields: Map<String, Value> = (0..33).map(|n| (format!("f{n}"), json!("v"))).collect();
        let refused = with_body(json!({"body_form": fields}))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("up to 32 fields"), "{refused}");
        // An unknown field of a part is refused, not ignored.
        assert!(
            with_body(
                json!({"body_multipart": [{"name": "a", "value": "1", "path": "/etc/passwd"}]})
            )
            .is_err()
        );
    }

    #[test]
    fn multipart_parts_are_resolved_and_a_plan_names_them_only() {
        let binding = with_body(json!({"body_multipart": [
            {"name": "purpose", "value": "for {{input.who}}"},
            {"name": "file", "file_id": " {{input.file_id}} ", "filename": "report.pdf", "content_type": "application/pdf"},
        ]}))
        .unwrap();
        let mut input = Payload::new();
        input.insert("who".into(), json!("Ada"));
        input.insert("file_id".into(), json!("wf_abc"));
        let prepared = resolve_request(&binding, &BTreeMap::new(), &input).unwrap();
        assert_eq!(prepared.body, None);
        assert_eq!(prepared.headers.get("Content-Type"), None);
        assert_eq!(prepared.parts[0].value.as_deref(), Some("for Ada"));
        let file = prepared.parts[1].file.as_ref().unwrap();
        assert_eq!(file.file_id, "wf_abc");
        assert_eq!(file.path, None);
        // Not yet found in a workspace: nothing is handed to the helper.
        assert_eq!(helper_parts(&prepared.parts), None);
        assert_eq!(
            helper_parts(&prepared.parts[..1]),
            Some(vec![json!({"name": "purpose", "value": "for Ada"})])
        );
        let node: Node = serde_json::from_value(json!({
            "id": "send", "kind": "http", "http": serde_json::to_value(&binding).unwrap()
        }))
        .unwrap();
        let plan = preview_output(&node, &prepared, Payload::new()).unwrap();
        assert_eq!(
            plan["multipart"],
            json!([{"name": "purpose", "text_bytes": 7}, {"name": "file", "file_id": "wf_abc"}])
        );
        // A text that resolves to a credential is refused when it is resolved.
        let mut secret = Payload::new();
        secret.insert("who".into(), json!(key_shaped()));
        secret.insert("file_id".into(), json!("wf_abc"));
        assert!(resolve_request(&binding, &BTreeMap::new(), &secret).is_err());
        assert_eq!(
            preparing_reason(&Error::Invalid(format!(
                "{PART_ERROR}: part \"file\" names no file"
            ))),
            Some("body_multipart: part \"file\" names no file".into())
        );
        assert_eq!(
            preparing_reason(&Error::Invalid("HTTP url is empty".into())),
            None
        );
        assert_eq!(preparing_reason(&Error::NotFound), None);
    }

    #[test]
    fn pagination_is_checked_with_the_binding_and_shown_in_a_plan() {
        let paged = |method: &str, pagination: Value| -> Result<HttpBinding> {
            let binding: HttpBinding = serde_json::from_value(json!({
                "method": method, "url": "https://api.example.com/items", "pagination": pagination
            }))
            .map_err(|error| Error::Invalid(error.to_string()))?;
            binding.validate().map(|()| binding)
        };
        let by_page = json!({ "mode": "page_number", "param": "page" });
        let binding = paged("GET", by_page.clone()).unwrap();
        assert!(paged("POST", by_page.clone()).is_ok());
        assert!(paged("DELETE", by_page.clone()).is_err());
        assert!(paged("GET", json!({ "mode": "page_number" })).is_err());
        assert!(paged("GET", json!({ "mode": "sideways" })).is_err());
        // What is saved reads back the same, and a node without it has no such key.
        assert_eq!(
            serde_json::to_value(&binding).unwrap()["pagination"],
            json!({ "mode": "page_number", "param": "page", "max_pages": 10 })
        );
        assert!(
            serde_json::to_value(self::tests::binding())
                .unwrap()
                .get("pagination")
                .is_none()
        );
        // A plan says that the step would page.
        let node: Node = serde_json::from_value(json!({
            "id": "fetch", "kind": "http", "http": serde_json::to_value(&binding).unwrap()
        }))
        .unwrap();
        let prepared = resolve_request(&binding, &BTreeMap::new(), &Payload::new()).unwrap();
        let planned = preview_output(&node, &prepared, Payload::new()).unwrap();
        assert_eq!(
            planned["pagination"],
            json!({ "mode": "page_number", "max_pages": 10 })
        );
    }

    #[test]
    fn rejects_raw_authorization_headers() {
        let mut config = binding();
        config
            .headers
            .insert("Authorization".into(), "Bearer secret".into());
        assert!(config.validate().is_err());
    }

    #[test]
    fn interpolates_url_from_vars() {
        let mut vars = BTreeMap::new();
        vars.insert("API_BASE".into(), "http://127.0.0.1:9".into());
        let prepared = resolve_request(&binding(), &vars, &Payload::new()).unwrap();
        assert_eq!(prepared.url, "http://127.0.0.1:9/status");
        assert_eq!(prepared.method, HttpMethod::Get);
    }

    #[test]
    fn blocks_private_hosts_by_default() {
        let mut config = binding();
        config.allow_private_hosts = false;
        config.url = "http://127.0.0.1:9/status".into();
        assert!(resolve_request(&config, &BTreeMap::new(), &Payload::new()).is_err());
    }

    #[test]
    fn shared_and_wrapped_addresses_are_private() {
        for host in [
            "100.64.0.1",
            "100.100.100.200",
            "100.127.255.254",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.8",
            "64:ff9b::a9fe:a9fe",
            "0.0.0.0",
            "224.0.0.1",
            "ff02::1",
        ] {
            assert!(host_is_private(host), "{host}");
        }
        for host in [
            "100.63.255.255",
            "100.128.0.1",
            "93.184.216.34",
            "2606:4700::1111",
        ] {
            assert!(!host_is_private(host), "{host}");
        }
    }

    #[test]
    fn an_at_sign_is_refused_only_before_the_path() {
        assert!(parse_host("https://user:pass@example.com/x").is_err());
        assert!(parse_host("https://user@example.com").is_err());
        let (host, _) = parse_host("https://medium.com/@author/post?email=a@b.c#@top").unwrap();
        assert_eq!(host, "medium.com");
        let (host, _) = parse_host("https://example.com?to=a@b.c").unwrap();
        assert_eq!(host, "example.com");
    }

    /// A response of `bytes` as the helper leaves one: in a private file.
    fn saved(bytes: &[u8]) -> SavedBody {
        let held = TempBody::create().unwrap();
        std::fs::write(&held.path, bytes).unwrap();
        SavedBody {
            held: Arc::new(held),
            size_bytes: bytes.len() as u64,
            content_type: Some("application/pdf".into()),
            suggested_filename: None,
        }
    }

    fn answered(saved: &SavedBody) -> HttpResponse {
        HttpResponse {
            status: 200,
            ok: true,
            headers_subset: json!({}),
            body_json_or_text: Value::Null,
            duration_ms: 1,
            truncated: false,
            saved: Some(saved.clone()),
        }
    }

    /// A store with `keeper` published, its HTTP step leased at `NOW`, and
    /// the request and workspace as they were when the request left.
    fn out(name: &str) -> (Home, SqliteStore, Claim, PreparedHttp, Option<String>) {
        let (home, mut store) = store(name);
        publish(&mut store);
        let claim = leased(&mut store, json!({}), NOW);
        let request = store
            .prepare_http("keeper", &claim.node, &claim.input)
            .unwrap();
        let workspace = store.response_file_workspace("keeper", &request).unwrap();
        assert_eq!(workspace.as_deref(), Some("default"));
        (home, store, claim, request, workspace)
    }

    const NOW: i64 = 5_000;

    #[test]
    fn a_kept_response_is_stored_and_its_step_settled_in_one_call() {
        let (_home, mut store, claim, request, workspace) = out("settled");
        let body = saved(b"%PDF-1.7 kept");
        store
            .settle_kept_response(
                &claim,
                &request,
                &body,
                workspace.as_deref(),
                answered(&body),
                NOW + 1,
            )
            .unwrap();
        let stored = files(&store);
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].0, "default");
        // The step holds the file: no receipt is left, and recovery has
        // nothing to do however late it runs.
        assert_eq!(store.held_file_count().unwrap(), 0);
        let run = store.run(claim.run_id).unwrap();
        let step = run
            .steps
            .iter()
            .find(|step| step.node_id == "fetch")
            .unwrap();
        assert_eq!(step.state, "succeeded");
        assert_eq!(
            step.output.as_ref().unwrap().get("file_id"),
            Some(&json!(stored[0].1))
        );
        // The same response a second time: the step is not leased any more,
        // so nothing is stored twice.
        let again = store.settle_kept_response(
            &claim,
            &request,
            &body,
            workspace.as_deref(),
            answered(&body),
            NOW + 2,
        );
        assert!(matches!(again, Err(Error::StaleLease)));
        assert_eq!(files(&store).len(), 1);
        assert_eq!(bytes_on_disk(&store), 1);
    }

    #[test]
    fn a_step_cancelled_or_past_its_lease_stores_nothing() {
        // Cancelled while the request was out.
        let (_home, mut store, claim, request, workspace) = out("cancelled");
        store.cancel(claim.run_id, NOW + 1).unwrap();
        let body = saved(b"late");
        let refused =
            store.keep_response_then(&claim, &request, &body, workspace.as_deref(), NOW + 2, {
                |_, _| -> Result<()> { panic!("a cancelled step was settled") }
            });
        assert!(matches!(refused, Err(Error::StaleLease)));
        assert!(files(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
        assert_eq!(store.held_file_count().unwrap(), 0);

        // Past its lease: another worker may hold the step by now.
        let (_home, mut store, claim, request, workspace) = out("expired");
        let deadline: i64 = store
            .connection
            .query_row(
                "SELECT deadline_ms FROM steps WHERE run_id=?1 AND node_id='fetch'",
                [claim.run_id],
                |row| row.get(0),
            )
            .unwrap();
        let late = deadline;
        let refused =
            store.keep_response_then(&claim, &request, &body, workspace.as_deref(), late, {
                |_, _| -> Result<()> { panic!("a step past its lease was settled") }
            });
        assert!(matches!(refused, Err(Error::StaleLease)));
        assert!(files(&store).is_empty());
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_file_whose_step_cannot_be_finished_is_taken_back() {
        let (_home, mut store, claim, request, workspace) = out("unfinished");
        let body = saved(b"stored, then the step could not be finished");
        let mut seen = None;
        let failed = store.keep_response_then(
            &claim,
            &request,
            &body,
            workspace.as_deref(),
            NOW + 1,
            |store, file| -> Result<()> {
                // The file is in the vault, held by its receipt, as the
                // step is about to be finished.
                seen = Some((files(store).len(), store.held_file_count().unwrap(), file));
                Err(Error::Storage("the step could not be finished".into()))
            },
        );
        assert!(matches!(failed, Err(Error::Storage(_))));
        let (in_vault, receipts, file) = seen.unwrap();
        assert_eq!((in_vault, receipts), (1, 1));
        assert!(file.get("file_id").is_some());
        assert!(files(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_workflow_whose_workspace_cannot_be_read_keeps_no_file_anywhere() {
        let (_home, mut store, claim, request, _) = out("unread");
        // As the request leaves: no workspace, so the step fails before it.
        let unread = store
            .response_file_workspace("no-such-workflow", &request)
            .unwrap_err();
        assert_eq!(
            preparing_reason(&unread).as_deref(),
            Some("response_file: the workspace of the workflow could not be read")
        );
        // A request that keeps nothing asks for no workspace.
        let mut plain = request.clone();
        plain.response_file = None;
        assert_eq!(
            store
                .response_file_workspace("no-such-workflow", &plain)
                .unwrap(),
            None
        );
        // And as the response is stored: without the workspace settled
        // beforehand nothing is stored, the default workspace included.
        let body = saved(b"private");
        let refused = store.keep_response_then(&claim, &request, &body, None, NOW + 1, {
            |_, _| -> Result<()> { panic!("a file without a workspace was settled") }
        });
        assert!(preparing_reason(&refused.unwrap_err()).is_some());
        assert!(files(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
    }

    #[test]
    fn a_workflow_that_changed_workspace_while_the_request_was_out_keeps_no_file() {
        let (_home, mut store, claim, request, workspace) = out("moved");
        let draft = serde_json::from_value(json!({"id": "other", "name": "Other"})).unwrap();
        store.create_studio_workspace(draft, NOW).unwrap();
        store.assign_workflow_workspace("keeper", "other").unwrap();
        let body = saved(b"asked for from the first workspace");
        let refused =
            store.keep_response_then(&claim, &request, &body, workspace.as_deref(), NOW + 1, {
                |_, _| -> Result<()> { panic!("a moved workflow's file was settled") }
            });
        assert_eq!(
            preparing_reason(&refused.unwrap_err()).as_deref(),
            Some("response_file: the workflow changed workspace while the request was out")
        );
        // Not in the workspace it left, not in the one it is in now.
        assert!(files(&store).is_empty());
        assert_eq!(bytes_on_disk(&store), 0);
        assert_eq!(store.held_file_count().unwrap(), 0);
    }

    #[test]
    fn a_name_that_is_no_file_name_is_refused_before_the_request_leaves() {
        let named = |name: &str| {
            let binding = with_body(json!({"response_file": {"filename": name}})).unwrap();
            let mut input = Payload::new();
            input.insert("name".into(), json!("../../etc/passwd"));
            resolve_request(&binding, &BTreeMap::new(), &input)
        };
        assert!(named("report.pdf").is_ok());
        for name in ["../../etc/passwd", "{{input.name}}"] {
            let refused = named(name).unwrap_err();
            let reason = preparing_reason(&refused).unwrap();
            assert!(
                reason.starts_with("response_file: ") && reason.ends_with("is not a file name"),
                "{reason}"
            );
        }
    }
}
