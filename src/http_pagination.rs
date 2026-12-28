//! Pagination of the HTTP node: one step asks for page after page and hands
//! on the items of all of them.
//!
//! Five ways an API says where the next page is: a page number or an offset
//! in a query parameter, a cursor in the response that goes into a query
//! parameter, the next address in the response, or the `Link` header.
//!
//! The step stops at the first of: a page with no items, no next page, the
//! page ceiling, a response that is not 2xx, or items that no longer fit what
//! a step may hand on. A next address on another host is refused: the node's
//! credential was chosen for the first one.

use crate::model::{Error, MAX_PAYLOAD_BYTES, Payload, Result};
use crate::model_providers::contains_secret_material;
use crate::ports::Failure;
use crate::workflow_http::{HttpMethod, HttpResponse, PreparedHttp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub const MAX_PAGES: u32 = 50;
pub const DEFAULT_PAGES: u32 = 10;
pub const MAX_INTERVAL_MS: u32 = 5_000;
const MAX_START: u32 = 1_000_000;
const MAX_STEP: u32 = 10_000;
const MAX_NAME: usize = 64;
const MAX_PATH: usize = 128;
const MAX_URL: usize = 2_048;
/// Room kept in a step's output for what is not items: status, headers, counts.
const OUTPUT_MARGIN: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PageMode {
    /// `param` counts pages: `start`, `start + step`, …
    PageNumber,
    /// `param` counts items: `start`, `start + step`, … where `step` is the page size.
    Offset,
    /// The response holds a cursor at `next_path`; it goes into `param` of the next request.
    Cursor,
    /// The response holds the address of the next page at `next_path`.
    NextUrl,
    /// The response's `Link` header names the next page (`rel="next"`).
    LinkHeader,
}

impl PageMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PageNumber => "page_number",
            Self::Offset => "offset",
            Self::Cursor => "cursor",
            Self::NextUrl => "next_url",
            Self::LinkHeader => "link_header",
        }
    }
}

fn default_pages() -> u32 {
    DEFAULT_PAGES
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pagination {
    pub mode: PageMode,
    /// The query parameter set on each request (`page_number`, `offset`, `cursor`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    /// The first value of `param`. Default: 1 for pages, 0 for an offset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<u32>,
    /// What is added to `param` for each request. Default 1 for pages; an offset needs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    /// Where the cursor or the next address is in the response, as `a.b.0.c`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_path: Option<String>,
    /// Where the list of items is in the response. Without it the response itself is the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_path: Option<String>,
    #[serde(default = "default_pages")]
    pub max_pages: u32,
    /// A pause between two requests.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub interval_ms: u32,
}

fn valid_param(name: &str) -> bool {
    (1..=MAX_NAME).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.[]".contains(&byte))
}

fn valid_path(path: &str) -> bool {
    (1..=MAX_PATH).contains(&path.len())
        && path.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-@$".contains(&byte))
        })
}

fn invalid<T>(message: &str) -> Result<T> {
    Err(Error::Invalid(format!("HTTP pagination: {message}")))
}

impl Pagination {
    pub fn validate(&self, method: HttpMethod) -> Result<()> {
        if !matches!(method, HttpMethod::Get | HttpMethod::Post) {
            return invalid("only GET and POST requests can be paged");
        }
        if !(1..=MAX_PAGES).contains(&self.max_pages) {
            return invalid("max_pages must be from 1 to 50");
        }
        if self.interval_ms > MAX_INTERVAL_MS {
            return invalid("interval_ms must be at most 5000");
        }
        let counted = matches!(self.mode, PageMode::PageNumber | PageMode::Offset);
        let in_query = counted || self.mode == PageMode::Cursor;
        let from_body = matches!(self.mode, PageMode::Cursor | PageMode::NextUrl);
        match (&self.param, in_query) {
            (Some(name), true) if valid_param(name) => {}
            (Some(_), true) => {
                return invalid("param must be a query parameter name of at most 64 characters");
            }
            (None, true) => {
                return invalid("param is needed: the query parameter that says which page");
            }
            (Some(_), false) => return invalid("param is not used by this mode"),
            (None, false) => {}
        }
        match (&self.next_path, from_body) {
            (Some(path), true) if valid_path(path) => {}
            (Some(_), true) => {
                return invalid(
                    "next_path must be a path such as meta.next, of at most 128 characters",
                );
            }
            (None, true) => {
                return invalid("next_path is needed: where the response says what comes next");
            }
            (Some(_), false) => return invalid("next_path is not used by this mode"),
            (None, false) => {}
        }
        if !counted && (self.start.is_some() || self.step.is_some()) {
            return invalid("start and step are used only by page_number and offset");
        }
        if self.start.is_some_and(|start| start > MAX_START) {
            return invalid("start must be at most 1000000");
        }
        match (self.mode, self.step) {
            (PageMode::Offset, None) => {
                return invalid("step is needed for an offset: the number of items in a page");
            }
            (_, Some(step)) if !(1..=MAX_STEP).contains(&step) => {
                return invalid("step must be from 1 to 10000");
            }
            _ => {}
        }
        if self
            .items_path
            .as_deref()
            .is_some_and(|path| !valid_path(path))
        {
            return invalid(
                "items_path must be a path such as data.items, of at most 128 characters",
            );
        }
        Ok(())
    }

    fn first(&self) -> u64 {
        u64::from(self.start.unwrap_or(match self.mode {
            PageMode::Offset => 0,
            _ => 1,
        }))
    }

    /// What `preview_output` shows of it.
    pub fn summary(&self) -> Value {
        json!({ "mode": self.mode.as_str(), "max_pages": self.max_pages })
    }
}

/// Why the pages stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The API had no more: an empty page, or no next page named.
    End,
    /// `max_pages` pages were read and the API may have more.
    MaxPages,
    /// The items no longer fit what a step may hand on.
    Size,
    /// A page answered with a status that is not 2xx.
    Status,
}

impl Stop {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::End => "end",
            Self::MaxPages => "max_pages",
            Self::Size => "size",
            Self::Status => "status",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Paged {
    /// The last response read.
    pub last: HttpResponse,
    pub items: Vec<Value>,
    pub pages: u32,
    pub stop: Stop,
    pub duration_ms: u64,
}

pub type PageFailure = (Failure, Option<String>);

fn refused(page: u32, reason: impl std::fmt::Display) -> PageFailure {
    (
        Failure::InvalidOutput,
        Some(format!("page {page}: {reason}")),
    )
}

fn at_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |value, part| match value {
        Value::Object(map) => map.get(part),
        Value::Array(list) => part.parse::<usize>().ok().and_then(|index| list.get(index)),
        _ => None,
    })
}

/// The items of one page. `None`: the page names no list, which ends the
/// pages after the first and is a mistake on the first.
fn page_items<'a>(
    body: &'a Value,
    items_path: Option<&str>,
) -> std::result::Result<Option<&'a Vec<Value>>, String> {
    let found = match items_path {
        Some(path) => at_path(body, path),
        None => Some(body),
    };
    match (found, items_path) {
        (Some(Value::Array(list)), _) => Ok(Some(list)),
        (None | Some(Value::Null), Some(_)) => Ok(None),
        (Some(Value::String(_)), None) => Err("the response is not JSON".into()),
        (Some(_), None) => {
            Err("the response is not a list; set items_path to where its list is".into())
        }
        (Some(_), Some(path)) => Err(format!("`{path}` in the response is not a list")),
        (None, None) => Ok(None),
    }
}

/// `scheme://host:port` of an address, lowercased.
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| {
        format!(
            "{}://{}",
            scheme.to_ascii_lowercase(),
            host.to_ascii_lowercase()
        )
    })
}

fn without_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

/// The address a response named, which may be whole (`https://…`), from the
/// root (`/items?page=2`), a query alone (`?page=2`) or beside the current one.
fn resolve(current: &str, named: &str) -> Option<String> {
    let named = without_fragment(named.trim());
    let current = without_fragment(current);
    if named.is_empty()
        || named
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte == b' ')
    {
        return None;
    }
    let lowered = named.to_ascii_lowercase();
    if lowered.starts_with("http://") || lowered.starts_with("https://") {
        return Some(named.to_owned());
    }
    if named.contains("://") {
        return None;
    }
    let (scheme, _) = current.split_once("://")?;
    if let Some(rest) = named.strip_prefix("//") {
        return Some(format!("{scheme}://{rest}"));
    }
    let root = origin_as_written(current)?;
    if named.starts_with('/') {
        return Some(format!("{root}{named}"));
    }
    let path = current.split('?').next().unwrap_or(current);
    if named.starts_with('?') {
        return Some(format!("{path}{named}"));
    }
    // Beside the current page: its address up to the last slash of its path.
    let folder = match path[root.len()..].rfind('/') {
        Some(at) => &path[..root.len() + at + 1],
        None => return Some(format!("{root}/{named}")),
    };
    Some(format!("{folder}{named}"))
}

/// `scheme://authority` exactly as the address has it.
fn origin_as_written(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    Some(&url[..scheme.len() + 3 + authority.len()])
}

/// The address with query parameter `name` set to `value`, replacing any it had.
fn with_query(url: &str, name: &str, value: &str) -> String {
    let url = without_fragment(url);
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let encoded_name = crate::workflow_http::urlencoding(name);
    let mut pairs: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            !pair.is_empty() && key != name && key != encoded_name
        })
        .collect();
    let set = format!(
        "{encoded_name}={}",
        crate::workflow_http::urlencoding(value)
    );
    pairs.push(&set);
    format!("{path}?{}", pairs.join("&"))
}

/// The address a `Link` header gives for `rel="next"`.
fn next_link(headers: &Value) -> Option<String> {
    let header = headers.as_object()?.iter().find_map(|(name, value)| {
        name.eq_ignore_ascii_case("link")
            .then(|| value.as_str())
            .flatten()
    })?;
    let mut rest = header;
    while let Some(open) = rest.find('<') {
        let close = open + rest[open..].find('>')?;
        let target = &rest[open + 1..close];
        let after = &rest[close + 1..];
        let end = after.find('<').unwrap_or(after.len());
        let params = &after[..end];
        let is_next = params.split(';').any(|param| {
            let (name, value) = param.split_once('=').unwrap_or((param, ""));
            name.trim().eq_ignore_ascii_case("rel")
                && value
                    .trim()
                    .trim_end_matches(',')
                    .trim()
                    .trim_matches('"')
                    .split_ascii_whitespace()
                    .any(|rel| rel.eq_ignore_ascii_case("next"))
        });
        if is_next {
            return Some(target.trim().to_owned());
        }
        rest = &after[end..];
    }
    None
}

fn cursor_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// How many bytes of items a step with this input may hand on.
pub fn items_budget(input: &Payload) -> usize {
    let carried = serde_json::to_vec(input).map_or(MAX_PAYLOAD_BYTES, |bytes| bytes.len());
    MAX_PAYLOAD_BYTES.saturating_sub(carried + OUTPUT_MARGIN)
}

/// Reads the pages. `send` makes one request; it is a parameter so that the
/// rule can be tested without a network.
pub async fn read_pages<F, Fut>(
    prepared: &PreparedHttp,
    pagination: &Pagination,
    budget: usize,
    mut send: F,
) -> std::result::Result<Paged, PageFailure>
where
    F: FnMut(PreparedHttp) -> Fut,
    Fut: Future<Output = std::result::Result<HttpResponse, (Failure, Option<&'static str>)>>,
{
    let started = Instant::now();
    let home = origin(&prepared.url);
    let counted = matches!(pagination.mode, PageMode::PageNumber | PageMode::Offset);
    let step = u64::from(pagination.step.unwrap_or(1));
    let mut counter = pagination.first();
    let mut request = prepared.clone();
    if let (true, Some(param)) = (counted, &pagination.param) {
        request.url = with_query(&prepared.url, param, &counter.to_string());
    }
    let mut asked = BTreeSet::from([request.url.clone()]);
    let mut items = Vec::new();
    // The brackets of the list.
    let mut used = 2usize;
    let mut previous: Option<String> = None;
    let mut pages = 0u32;
    let done = |last: HttpResponse,
                items: Vec<Value>,
                pages: u32,
                stop: Stop|
     -> std::result::Result<Paged, PageFailure> {
        Ok(Paged {
            last,
            items,
            pages,
            stop,
            duration_ms: started.elapsed().as_millis() as u64,
        })
    };
    loop {
        let number = pages + 1;
        let response = send(request.clone()).await.map_err(|(failure, reason)| {
            (
                failure,
                reason.map(|reason| format!("page {number}: {reason}")),
            )
        })?;
        pages = number;
        if !response.ok {
            return done(response, items, pages, Stop::Status);
        }
        let found = page_items(
            &response.body_json_or_text,
            pagination.items_path.as_deref(),
        )
        .map_err(|reason| refused(number, reason))?;
        let Some(found) = found else {
            if number == 1 {
                let path = pagination.items_path.as_deref().unwrap_or("");
                return Err(refused(1, format!("the response has no list at `{path}`")));
            }
            return done(response, items, pages, Stop::End);
        };
        if found.is_empty() {
            return done(response, items, pages, Stop::End);
        }
        // An API that ignores the parameter answers the same page for ever.
        let encoded = serde_json::to_string(found).unwrap_or_default();
        if previous.as_deref() == Some(encoded.as_str()) {
            return Err(refused(
                number,
                "it has the same items as the page before; the API may not read the page setting",
            ));
        }
        let mut full = false;
        for item in found {
            // The item and its comma.
            let size = serde_json::to_vec(item).map_or(usize::MAX, |bytes| bytes.len()) + 1;
            if used.saturating_add(size) > budget {
                full = true;
                break;
            }
            used += size;
            items.push(item.clone());
        }
        if full {
            return done(response, items, pages, Stop::Size);
        }
        previous = Some(encoded);

        let body = &response.body_json_or_text;
        let next = match pagination.mode {
            PageMode::PageNumber | PageMode::Offset => {
                counter += step;
                pagination
                    .param
                    .as_deref()
                    .map(|param| with_query(&prepared.url, param, &counter.to_string()))
            }
            PageMode::Cursor => {
                let cursor = cursor_text(
                    pagination
                        .next_path
                        .as_deref()
                        .and_then(|path| at_path(body, path)),
                );
                match (cursor, &pagination.param) {
                    (Some(cursor), Some(param)) => Some(with_query(&prepared.url, param, &cursor)),
                    _ => None,
                }
            }
            PageMode::NextUrl => {
                match pagination
                    .next_path
                    .as_deref()
                    .and_then(|path| at_path(body, path))
                {
                    Some(Value::String(named)) if !named.trim().is_empty() => {
                        Some(resolve(&request.url, named).ok_or_else(|| {
                            refused(number, "the next address it names cannot be read")
                        })?)
                    }
                    _ => None,
                }
            }
            PageMode::LinkHeader => match next_link(&response.headers_subset) {
                Some(named) => Some(resolve(&request.url, &named).ok_or_else(|| {
                    refused(number, "the next address in its Link header cannot be read")
                })?),
                None => None,
            },
        };
        let Some(next) = next else {
            return done(response, items, pages, Stop::End);
        };
        if pages >= pagination.max_pages {
            return done(response, items, pages, Stop::MaxPages);
        }
        if origin(&next) != home {
            return Err(refused(
                number,
                "the next page is on another host; a paged request stays on the host it started at",
            ));
        }
        if next.len() > MAX_URL || contains_secret_material(&next) {
            return Err(refused(
                number,
                "the next address is too long or holds secret material",
            ));
        }
        if crate::workflow_http::url_holds_credentials(&next) {
            return Err(refused(number, "the next address holds credentials"));
        }
        if !asked.insert(next.clone()) {
            return Err(refused(number, "it points to a page that was already read"));
        }
        request.url = next;
        if pagination.interval_ms > 0 {
            tokio::time::sleep(Duration::from_millis(u64::from(pagination.interval_ms))).await;
        }
    }
}

/// The pages of a request, each sent as the HTTP node sends one request.
pub async fn dispatch_paged(
    prepared: &PreparedHttp,
    pagination: &Pagination,
    budget: usize,
) -> std::result::Result<Paged, PageFailure> {
    read_pages(prepared, pagination, budget, |request| async move {
        crate::workflow_http::dispatch_explained(&request).await
    })
    .await
}

/// The step's output: what one request gives, with `items` of all pages in
/// place of the body. The body of the last response is kept only when that
/// response was not 2xx, where it says why.
pub fn apply_pages(mut input: Payload, paged: Paged) -> Result<Payload> {
    input.insert("kind".into(), json!("http"));
    input.insert("status".into(), json!(paged.last.status));
    input.insert("ok".into(), json!(paged.last.ok));
    input.insert("headers_subset".into(), paged.last.headers_subset);
    input.insert("duration_ms".into(), json!(paged.duration_ms));
    input.insert("pages".into(), json!(paged.pages));
    input.insert("page_stop".into(), json!(paged.stop.as_str()));
    input.insert(
        "more".into(),
        json!(matches!(paged.stop, Stop::MaxPages | Stop::Size)),
    );
    input.insert("items".into(), Value::Array(paged.items));
    input.remove("body_json_or_text");
    if !paged.last.ok {
        input.insert("body_json_or_text".into(), paged.last.body_json_or_text);
    }
    let encoded = serde_json::to_string(&input).unwrap_or_default();
    if contains_secret_material(&encoded) {
        input = match crate::workflow_nodes::redact_value(&Value::Object(input)) {
            Value::Object(map) => map,
            _ => Payload::new(),
        };
    }
    if matches!(input.get("body_json_or_text"), Some(Value::String(_))) {
        crate::model::fit_payload(&mut input, &["body_json_or_text"]);
    }
    crate::model::validate_payload(&input).map_err(|_| {
        Error::Invalid("the items of the pages do not fit a step's output (64 KiB)".into())
    })?;
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    fn request(url: &str) -> PreparedHttp {
        PreparedHttp {
            method: HttpMethod::Get,
            url: url.into(),
            headers: BTreeMap::new(),
            body: None,
            parts: Vec::new(),
            response_file: None,
            auth_env_var: Some("API_TOKEN".into()),
            credential_auth: None,
            timeout_ms: 1_000,
            allow_private_hosts: false,
        }
    }

    fn answer(status: u16, headers: Value, body: Value) -> HttpResponse {
        HttpResponse {
            status,
            ok: (200..300).contains(&status),
            headers_subset: headers,
            body_json_or_text: body,
            duration_ms: 1,
            truncated: false,
            saved: None,
        }
    }

    fn pages(mode: PageMode) -> Pagination {
        Pagination {
            mode,
            param: None,
            start: None,
            step: None,
            next_path: None,
            items_path: None,
            max_pages: DEFAULT_PAGES,
            interval_ms: 0,
        }
    }

    /// Runs the pages against `api`, which answers by address, and notes what was asked.
    fn read(
        url: &str,
        pagination: &Pagination,
        budget: usize,
        api: impl Fn(&str) -> std::result::Result<HttpResponse, (Failure, Option<&'static str>)>,
    ) -> (std::result::Result<Paged, PageFailure>, Vec<String>) {
        let asked = RefCell::new(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let result = runtime.block_on(read_pages(&request(url), pagination, budget, |sent| {
            asked.borrow_mut().push(sent.url.clone());
            // Every page is asked for as the first was.
            assert_eq!(sent.auth_env_var.as_deref(), Some("API_TOKEN"));
            let reply = api(&sent.url);
            async move { reply }
        }));
        (result, asked.into_inner())
    }

    fn numbers(paged: &Paged) -> Vec<i64> {
        paged.items.iter().filter_map(Value::as_i64).collect()
    }

    #[test]
    fn page_numbers_stop_at_an_empty_page() {
        let mut by_page = pages(PageMode::PageNumber);
        by_page.param = Some("page".into());
        by_page.items_path = Some("data".into());
        let (result, asked) = read(
            "https://api.example.com/items?per=2&page=9",
            &by_page,
            10_000,
            |url| {
                let page: i64 = url.rsplit("page=").next().unwrap().parse().unwrap();
                let data: Vec<i64> = if page <= 3 {
                    vec![page * 10, page * 10 + 1]
                } else {
                    vec![]
                };
                Ok(answer(200, json!({}), json!({ "data": data })))
            },
        );
        let paged = result.unwrap();
        assert_eq!(numbers(&paged), [10, 11, 20, 21, 30, 31]);
        assert_eq!((paged.pages, paged.stop), (4, Stop::End));
        // The parameter the address already had is replaced, and the others are kept.
        assert_eq!(asked[0], "https://api.example.com/items?per=2&page=1");
        assert_eq!(asked[3], "https://api.example.com/items?per=2&page=4");
    }

    #[test]
    fn an_offset_moves_by_the_page_size_and_the_ceiling_stops_it() {
        let mut by_offset = pages(PageMode::Offset);
        by_offset.param = Some("offset".into());
        by_offset.step = Some(25);
        by_offset.start = Some(50);
        by_offset.max_pages = 3;
        let (result, asked) = read("https://api.example.com/rows", &by_offset, 10_000, |url| {
            let offset: i64 = url.rsplit("offset=").next().unwrap().parse().unwrap();
            Ok(answer(200, json!({}), json!([offset, offset + 1])))
        });
        let paged = result.unwrap();
        assert_eq!(numbers(&paged), [50, 51, 75, 76, 100, 101]);
        assert_eq!((paged.pages, paged.stop), (3, Stop::MaxPages));
        assert_eq!(asked.len(), 3);
        assert_eq!(asked[2], "https://api.example.com/rows?offset=100");
    }

    #[test]
    fn a_cursor_is_followed_until_the_response_names_none() {
        let mut by_cursor = pages(PageMode::Cursor);
        by_cursor.param = Some("after".into());
        by_cursor.next_path = Some("meta.next".into());
        by_cursor.items_path = Some("rows".into());
        let (result, asked) = read(
            "https://api.example.com/rows?limit=2",
            &by_cursor,
            10_000,
            |url| {
                Ok(match url.split("after=").nth(1) {
                    None => answer(
                        200,
                        json!({}),
                        json!({ "rows": [1, 2], "meta": { "next": "b/2 =" } }),
                    ),
                    Some("b%2F2%20%3D") => answer(
                        200,
                        json!({}),
                        json!({ "rows": [3], "meta": { "next": 77 } }),
                    ),
                    Some("77") => answer(
                        200,
                        json!({}),
                        json!({ "rows": [4], "meta": { "next": null } }),
                    ),
                    other => panic!("unexpected cursor {other:?}"),
                })
            },
        );
        let paged = result.unwrap();
        assert_eq!(numbers(&paged), [1, 2, 3, 4]);
        assert_eq!((paged.pages, paged.stop), (3, Stop::End));
        assert_eq!(asked[0], "https://api.example.com/rows?limit=2");
        assert_eq!(
            asked[1],
            "https://api.example.com/rows?limit=2&after=b%2F2%20%3D"
        );
        assert_eq!(asked[2], "https://api.example.com/rows?limit=2&after=77");
    }

    #[test]
    fn a_next_address_may_be_whole_from_the_root_a_query_or_beside() {
        let mut by_next = pages(PageMode::NextUrl);
        by_next.next_path = Some("next".into());
        by_next.items_path = Some("items".into());
        let (result, asked) = read(
            "https://api.example.com/v1/items?page=1",
            &by_next,
            10_000,
            |url| {
                let (items, next) = match url {
                    "https://api.example.com/v1/items?page=1" => {
                        (json!([1]), json!("https://API.example.com/v1/items?page=2"))
                    }
                    "https://API.example.com/v1/items?page=2" => {
                        (json!([2]), json!("/v1/items?page=3"))
                    }
                    "https://API.example.com/v1/items?page=3" => (json!([3]), json!("?page=4#top")),
                    "https://API.example.com/v1/items?page=4" => (json!([4]), json!("more?page=5")),
                    "https://API.example.com/v1/more?page=5" => (json!([5]), json!("")),
                    other => panic!("unexpected address {other}"),
                };
                Ok(answer(
                    200,
                    json!({}),
                    json!({ "items": items, "next": next }),
                ))
            },
        );
        let paged = result.unwrap();
        assert_eq!(numbers(&paged), [1, 2, 3, 4, 5]);
        assert_eq!((paged.pages, paged.stop, asked.len()), (5, Stop::End, 5));
    }

    #[test]
    fn the_link_header_names_the_next_page() {
        let by_link = pages(PageMode::LinkHeader);
        let (result, _) = read("https://api.example.com/repos", &by_link, 10_000, |url| {
            Ok(match url {
                "https://api.example.com/repos" => answer(
                    200,
                    json!({ "Link": "<https://api.example.com/repos?page=3>; rel=\"last\", <https://api.example.com/repos?page=2>; rel=\"next\"" }),
                    json!([1, 2]),
                ),
                "https://api.example.com/repos?page=2" => answer(
                    200,
                    json!({ "link": "</repos?page=3>; REL=\"prev next\"; title=\"x\"" }),
                    json!([3]),
                ),
                "https://api.example.com/repos?page=3" => answer(
                    200,
                    json!({ "link": "<https://api.example.com/repos?page=2>; rel=\"prev\"" }),
                    json!([4]),
                ),
                other => panic!("unexpected address {other}"),
            })
        });
        let paged = result.unwrap();
        assert_eq!(numbers(&paged), [1, 2, 3, 4]);
        assert_eq!((paged.pages, paged.stop), (3, Stop::End));
        assert_eq!(
            next_link(&json!({ "content-type": "application/json" })),
            None
        );
        assert_eq!(next_link(&json!({ "link": "<https://a.example/x" })), None);
    }

    #[test]
    fn a_next_page_on_another_host_is_refused_and_nothing_is_sent_there() {
        for elsewhere in [
            "https://evil.example.net/items?page=2",
            "http://api.example.com/items?page=2",
            "https://api.example.com:8443/items?page=2",
            "//evil.example.net/items",
            "https://api.example.com@evil.example.net/items",
        ] {
            let mut by_next = pages(PageMode::NextUrl);
            by_next.next_path = Some("next".into());
            by_next.items_path = Some("items".into());
            let (result, asked) = read("https://api.example.com/items", &by_next, 10_000, |_| {
                Ok(answer(
                    200,
                    json!({}),
                    json!({ "items": [1], "next": elsewhere }),
                ))
            });
            let (failure, reason) = result.unwrap_err();
            assert!(matches!(failure, Failure::InvalidOutput), "{elsewhere}");
            assert!(reason.unwrap().contains("another host"), "{elsewhere}");
            assert_eq!(asked, ["https://api.example.com/items"], "{elsewhere}");
        }
        // A scheme that is not HTTP, or an address with a space, cannot be read as one.
        let mut by_next = pages(PageMode::NextUrl);
        by_next.next_path = Some("next".into());
        by_next.items_path = Some("items".into());
        let (result, asked) = read("https://api.example.com/items", &by_next, 10_000, |_| {
            Ok(answer(
                200,
                json!({}),
                json!({ "items": [1], "next": "file:///etc/passwd" }),
            ))
        });
        assert!(result.unwrap_err().1.unwrap().contains("cannot be read"));
        assert_eq!(asked.len(), 1);
        assert_eq!(
            resolve("https://api.example.com/items", "file:///etc/passwd"),
            None
        );
        assert_eq!(
            resolve("https://api.example.com/items", "ftp://api.example.com/x"),
            None
        );
        assert_eq!(resolve("https://api.example.com/items", "/a b"), None);
    }

    #[test]
    fn an_api_that_goes_in_circles_is_stopped() {
        // The next address was already read.
        let mut by_next = pages(PageMode::NextUrl);
        by_next.next_path = Some("next".into());
        by_next.items_path = Some("items".into());
        let (result, asked) = read("https://api.example.com/a", &by_next, 10_000, |url| {
            let next = if url.ends_with("/a") { "/b" } else { "/a" };
            Ok(answer(
                200,
                json!({}),
                json!({ "items": [url], "next": next }),
            ))
        });
        assert!(result.unwrap_err().1.unwrap().contains("already read"));
        assert_eq!(asked.len(), 2);
        // The page setting is ignored: the same items come back.
        let mut by_page = pages(PageMode::PageNumber);
        by_page.param = Some("page".into());
        let (result, asked) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Ok(answer(200, json!({}), json!([1, 2, 3])))
        });
        let (failure, reason) = result.unwrap_err();
        assert!(matches!(failure, Failure::InvalidOutput));
        assert!(
            reason
                .unwrap()
                .starts_with("page 2: it has the same items as the page before")
        );
        assert_eq!(asked.len(), 2);
    }

    #[test]
    fn items_stop_at_what_a_step_may_hand_on() {
        let mut by_page = pages(PageMode::PageNumber);
        by_page.param = Some("page".into());
        let (result, asked) = read("https://api.example.com/a", &by_page, 60, |url| {
            let page = url.rsplit('=').next().unwrap().to_owned();
            Ok(answer(
                200,
                json!({}),
                json!([
                    format!("{page}-aaaaaaaaaaaaaaaa"),
                    format!("{page}-bbbbbbbbbbbbbbbb")
                ]),
            ))
        });
        let paged = result.unwrap();
        // Each item takes 21 bytes with its comma: two fit in 60 with the brackets, the third does not.
        assert_eq!(paged.items.len(), 2);
        assert_eq!((paged.pages, paged.stop), (2, Stop::Size));
        assert_eq!(asked.len(), 2);
        assert!(serde_json::to_vec(&paged.items).unwrap().len() <= 60);
        // The budget shrinks with what the run already carries.
        let mut input = Payload::new();
        assert_eq!(items_budget(&input), MAX_PAYLOAD_BYTES - 2 - OUTPUT_MARGIN);
        input.insert("carried".into(), json!("x".repeat(70_000)));
        assert_eq!(items_budget(&input), 0);
    }

    #[test]
    fn a_page_that_fails_ends_the_pages_with_what_was_read() {
        let mut by_page = pages(PageMode::PageNumber);
        by_page.param = Some("page".into());
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |url| {
            Ok(if url.ends_with("=3") {
                answer(429, json!({}), json!({ "error": "slow down" }))
            } else {
                answer(200, json!({}), json!([url.len(), url.ends_with("=1")]))
            })
        });
        let paged = result.unwrap();
        assert_eq!(
            (paged.pages, paged.stop, paged.items.len()),
            (3, Stop::Status, 4)
        );
        let output = apply_pages(Payload::new(), paged).unwrap();
        assert_eq!(output["status"], json!(429));
        assert_eq!(output["ok"], json!(false));
        assert_eq!(output["more"], json!(false));
        assert_eq!(output["page_stop"], json!("status"));
        assert_eq!(output["body_json_or_text"], json!({ "error": "slow down" }));
        // A request that could not be made at all fails the step, and says which page.
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |url| {
            if url.ends_with("=2") {
                Err((Failure::Transient, None))
            } else {
                Ok(answer(200, json!({}), json!([1])))
            }
        });
        assert!(matches!(result.unwrap_err(), (Failure::Transient, None)));
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Err((Failure::InvalidOutput, Some("too large")))
        });
        let (failure, reason) = result.unwrap_err();
        assert!(matches!(failure, Failure::InvalidOutput));
        assert_eq!(reason.as_deref(), Some("page 1: too large"));
    }

    #[test]
    fn a_response_without_the_list_is_a_mistake_on_the_first_page_only() {
        let mut by_page = pages(PageMode::PageNumber);
        by_page.param = Some("page".into());
        by_page.items_path = Some("data.rows".into());
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Ok(answer(200, json!({}), json!({ "rows": [1] })))
        });
        assert_eq!(
            result.unwrap_err().1.unwrap(),
            "page 1: the response has no list at `data.rows`"
        );
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |url| {
            Ok(if url.ends_with("=1") {
                answer(200, json!({}), json!({ "data": { "rows": [1] } }))
            } else {
                answer(200, json!({}), json!({ "data": null }))
            })
        });
        let paged = result.unwrap();
        assert_eq!(
            (paged.pages, paged.stop, paged.items.len()),
            (2, Stop::End, 1)
        );
        // Not a list where a list is named, or no path and not a list.
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Ok(answer(
                200,
                json!({}),
                json!({ "data": { "rows": "none" } }),
            ))
        });
        assert_eq!(
            result.unwrap_err().1.unwrap(),
            "page 1: `data.rows` in the response is not a list"
        );
        by_page.items_path = None;
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Ok(answer(200, json!({}), json!({ "rows": [1] })))
        });
        assert!(result.unwrap_err().1.unwrap().contains("set items_path"));
        let (result, _) = read("https://api.example.com/a", &by_page, 10_000, |_| {
            Ok(answer(200, json!({}), json!("<html>")))
        });
        assert_eq!(
            result.unwrap_err().1.unwrap(),
            "page 1: the response is not JSON"
        );
    }

    #[test]
    fn the_output_has_the_items_in_place_of_the_body() {
        let mut input = Payload::new();
        input.insert("carried".into(), json!("kept"));
        input.insert(
            "body_json_or_text".into(),
            json!("from an earlier HTTP step"),
        );
        let paged = Paged {
            last: answer(
                200,
                json!({ "content-type": "application/json" }),
                json!([3]),
            ),
            items: vec![json!({ "id": 1 }), json!({ "id": 2 }), json!({ "id": 3 })],
            pages: 2,
            stop: Stop::MaxPages,
            duration_ms: 42,
        };
        let output = apply_pages(input, paged).unwrap();
        assert_eq!(
            Value::Object(output),
            json!({
                "carried": "kept", "kind": "http", "status": 200, "ok": true,
                "headers_subset": { "content-type": "application/json" }, "duration_ms": 42,
                "pages": 2, "page_stop": "max_pages", "more": true,
                "items": [{ "id": 1 }, { "id": 2 }, { "id": 3 }]
            })
        );
        // A key among the items is redacted like anywhere else in a step's output.
        let leaked = Paged {
            last: answer(200, json!({}), json!([])),
            items: vec![json!({ "token": "sk-abcdefghijklmnopqrstuvwxyz012345" })],
            pages: 1,
            stop: Stop::End,
            duration_ms: 1,
        };
        let output = serde_json::to_string(&apply_pages(Payload::new(), leaked).unwrap()).unwrap();
        assert!(
            !output.contains("sk-abcdefghijklmnopqrstuvwxyz012345"),
            "{output}"
        );
    }

    #[test]
    fn settings_are_checked_when_the_workflow_is_saved() {
        let ok = |pagination: &Pagination| pagination.validate(HttpMethod::Get).is_ok();
        let mut by_page = pages(PageMode::PageNumber);
        assert!(!ok(&by_page), "param is needed");
        by_page.param = Some("page".into());
        assert!(ok(&by_page));
        assert!(by_page.validate(HttpMethod::Post).is_ok());
        for method in [HttpMethod::Put, HttpMethod::Patch, HttpMethod::Delete] {
            assert!(by_page.validate(method).is_err(), "{method:?}");
        }
        for (max_pages, interval_ms, fine) in [
            (0, 0, false),
            (1, 0, true),
            (50, 5_000, true),
            (51, 0, false),
            (10, 5_001, false),
        ] {
            let mut changed = by_page.clone();
            changed.max_pages = max_pages;
            changed.interval_ms = interval_ms;
            assert_eq!(ok(&changed), fine, "{max_pages} {interval_ms}");
        }
        for name in ["", "a b", "a&b", "a=b", "p%61ge", &"p".repeat(65)] {
            let mut changed = by_page.clone();
            changed.param = Some(name.into());
            assert!(!ok(&changed), "{name}");
        }
        let mut with_next = by_page.clone();
        with_next.next_path = Some("next".into());
        assert!(!ok(&with_next), "next_path is not for page numbers");

        let mut by_offset = pages(PageMode::Offset);
        by_offset.param = Some("offset".into());
        assert!(!ok(&by_offset), "an offset needs its page size");
        by_offset.step = Some(0);
        assert!(!ok(&by_offset));
        by_offset.step = Some(100);
        assert!(ok(&by_offset));
        by_offset.start = Some(1_000_001);
        assert!(!ok(&by_offset));

        let mut by_cursor = pages(PageMode::Cursor);
        by_cursor.param = Some("cursor".into());
        assert!(!ok(&by_cursor), "where the cursor is must be said");
        by_cursor.next_path = Some("meta.next_cursor".into());
        assert!(ok(&by_cursor));
        by_cursor.step = Some(1);
        assert!(!ok(&by_cursor), "a cursor does not count");

        let mut by_next = pages(PageMode::NextUrl);
        by_next.next_path = Some("links.next".into());
        assert!(ok(&by_next));
        by_next.param = Some("page".into());
        assert!(!ok(&by_next));
        for path in ["", ".", "a..b", "a b", "a/b", &"a".repeat(129)] {
            let mut changed = pages(PageMode::NextUrl);
            changed.next_path = Some(path.into());
            assert!(!ok(&changed), "{path}");
            let mut listed = pages(PageMode::LinkHeader);
            listed.items_path = Some(path.into());
            assert!(!ok(&listed), "{path}");
        }
        assert!(ok(&pages(PageMode::LinkHeader)));
        // What is saved reads back the same, and an unknown setting is refused.
        let text = serde_json::to_string(&by_offset_ok()).unwrap();
        assert_eq!(
            text,
            r#"{"mode":"offset","param":"offset","step":100,"max_pages":10}"#
        );
        assert_eq!(
            serde_json::from_str::<Pagination>(&text).unwrap(),
            by_offset_ok()
        );
        assert!(serde_json::from_str::<Pagination>(r#"{"mode":"offset","pages":3}"#).is_err());
        assert_eq!(
            serde_json::from_str::<Pagination>(r#"{"mode":"link_header"}"#)
                .unwrap()
                .max_pages,
            DEFAULT_PAGES
        );
    }

    fn by_offset_ok() -> Pagination {
        let mut by_offset = pages(PageMode::Offset);
        by_offset.param = Some("offset".into());
        by_offset.step = Some(100);
        by_offset
    }

    #[test]
    fn query_parameters_are_set_without_touching_the_others() {
        assert_eq!(
            with_query("https://a.example/x", "page", "2"),
            "https://a.example/x?page=2"
        );
        assert_eq!(
            with_query("https://a.example/x?", "page", "2"),
            "https://a.example/x?page=2"
        );
        assert_eq!(
            with_query(
                "https://a.example/x?q=a%20b&page=1&page=7&z=1#frag",
                "page",
                "2"
            ),
            "https://a.example/x?q=a%20b&z=1&page=2"
        );
        assert_eq!(
            with_query(
                "https://a.example/x?page%5B%5D=1&pages=3",
                "page[]",
                "a&b=c"
            ),
            "https://a.example/x?pages=3&page%5B%5D=a%26b%3Dc"
        );
        assert_eq!(
            origin("HTTPS://User:pw@API.Example.com:8443/x?y#z").as_deref(),
            Some("https://api.example.com:8443")
        );
        assert_eq!(origin("api.example.com/x"), None);
        assert_eq!(
            resolve("https://a.example", "next").as_deref(),
            Some("https://a.example/next")
        );
        assert_eq!(
            resolve("https://a.example/v1/", "next?p=2").as_deref(),
            Some("https://a.example/v1/next?p=2")
        );
        assert_eq!(
            resolve("https://a.example/v1/items?p=1", "//b.example/x").as_deref(),
            Some("https://b.example/x")
        );
    }
}
