//! Schema-14 HTTP request nodes with env-only auth and SSRF guards.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::ports::Failure;
use crate::sqlite::SqliteStore;
use crate::workspace_vars::{interpolate, interpolate_value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::process::Stdio;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_env_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_profile_id: Option<String>,
    #[serde(default = "default_timeout")]
    pub timeout_ms: u64,
    #[serde(default)]
    pub allow_private_hosts: bool,
    /// Ask for page after page and hand on the items of all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pagination: Option<crate::http_pagination::Pagination>,
}

#[derive(Clone, Debug)]
pub struct PreparedHttp {
    pub method: HttpMethod,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    pub auth_env_var: Option<String>,
    pub credential_auth: Option<crate::credential_profiles::CredentialAuthSpec>,
    pub timeout_ms: u64,
    pub allow_private_hosts: bool,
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
        if self.body_json.is_some() && self.body_text.is_some() {
            return Err(Error::Invalid(
                "HTTP nodes accept body_json or body_text, not both".into(),
            ));
        }
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(Error::Invalid(
                "timeout_ms must be an integer from 100 to 30000".into(),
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
    } else {
        None
    };
    if let Some(body) = &body
        && (body.len() > MAX_BODY || contains_secret_material(body))
    {
        return Err(Error::Invalid(
            "resolved HTTP body is too large or contains secret material".into(),
        ));
    }
    Ok(PreparedHttp {
        method: binding.method,
        url,
        headers,
        body,
        auth_env_var: binding.auth_env_var.clone(),
        credential_auth: None,
        timeout_ms: binding.timeout_ms,
        allow_private_hosts: binding.allow_private_hosts,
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
    if let Some(pagination) = node.http.as_ref().and_then(|http| http.pagination.as_ref()) {
        input.insert("pagination".into(), pagination.summary());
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

pub fn apply_response(mut input: Payload, response: HttpResponse) -> Result<Payload> {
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
}

/// Why a call failed, with the reason when there is one to give.
pub type HttpFailure = (Failure, Option<&'static str>);

const TOO_LARGE: &str =
    "the response is larger than the 32 KiB an HTTP step reads and is JSON, which cannot be cut";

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
    send(prepared).await.map_err(|failure| match failure {
        Sent::Failed(failure) => (failure, None),
        Sent::TooLarge => (Failure::InvalidOutput, Some(TOO_LARGE)),
    })
}

enum Sent {
    Failed(Failure),
    TooLarge,
}

impl From<Failure> for Sent {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

async fn send(prepared: &PreparedHttp) -> std::result::Result<HttpResponse, Sent> {
    let started = Instant::now();
    let payload = json!({
        "method": prepared.method.as_str(),
        "url": prepared.url,
        "headers": prepared.headers,
        "body": prepared.body,
        "auth_env_var": prepared.auth_env_var,
        "credential_auth": prepared.credential_auth,
        "timeout_ms": prepared.timeout_ms,
        "allow_private_hosts": prepared.allow_private_hosts,
    });
    let encoded = serde_json::to_vec(&payload).map_err(|_| Failure::InvalidOutput)?;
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
    let mut child = command.spawn().map_err(|_| Failure::Transient)?;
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
    Ok(HttpResponse {
        status: status_code,
        ok: (200..300).contains(&status_code),
        headers_subset: redact_header_value(headers_subset),
        body_json_or_text: crate::workflow_nodes::redact_value(&body_json_or_text),
        duration_ms: started.elapsed().as_millis() as u64,
        truncated: body.get("truncated") == Some(&Value::Bool(true)),
    })
}

fn redact_header_value(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut next = Map::new();
            for (key, item) in map {
                if key.to_ascii_lowercase().contains("authorization") {
                    next.insert(key, json!("[redacted]"));
                } else {
                    next.insert(key, crate::workflow_nodes::redact_value(&item));
                }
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
        if node.kind != NodeKind::Http {
            return Err(Error::Invalid("expected an HTTP node".into()));
        }
        let binding = node
            .http
            .as_ref()
            .ok_or_else(|| Error::Invalid("HTTP nodes require an HTTP binding".into()))?;
        let vars = self.vars_for_workflow(workflow_id)?;
        let scoped = self.scoped_input_for_workflow(workflow_id, input);
        let mut prepared = resolve_request(binding, &vars, &scoped)?;
        if let Some(profile_id) = binding.credential_profile_id.as_deref() {
            prepared.credential_auth =
                Some(self.credential_auth_for_workflow(workflow_id, profile_id)?);
        }
        Ok(prepared)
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
    use serde_json::json;

    fn binding() -> HttpBinding {
        serde_json::from_value(json!({
            "method": "GET",
            "url": "{{vars.API_BASE}}/status",
            "allow_private_hosts": true
        }))
        .unwrap()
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
}
