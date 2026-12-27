//! Coding harnesses in the chat.
//!
//! A harness is a program the operator named in a file on the server, which
//! speaks the Agent Client Protocol (JSON-RPC, one message per line) on its
//! standard streams. A chat thread whose provider is of kind `acp` runs it
//! once per turn inside the thread's own sandbox (`crate::sandbox`).
//!
//! Nothing a browser sends chooses the program, its arguments or the names of
//! the variables it is given: the web API only starts a turn with a harness
//! the file defines. The pinned Hermes route (`integrations/acp_operator.py`)
//! is not touched by this module.
use crate::harness_git;
use crate::model::{Error, Result, valid_id};
use crate::model_providers::contains_secret_material;
use crate::sandbox::{self, Level, SandboxRow, Session};
use crate::sqlite::SqliteStore;
use crate::studio_chat::{ChatMessage, ChatMessageInsert};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::oneshot;
use tokio::time::Instant;

pub const SCHEMA_VERSION: i64 = 65;
pub const FILE_ENV: &str = "REDDINGTON_HARNESSES";
pub const REQUIRE_ENV: &str = "REDDINGTON_HARNESS_REQUIRE";
pub const IDLE_DAYS_ENV: &str = "REDDINGTON_HARNESS_IDLE_DAYS";
pub const THREAD_SECONDS_ENV: &str = "REDDINGTON_HARNESS_THREAD_SECONDS";
/// Chat thread ids start with this, and a thread's sandbox is keyed by its id.
pub const CHAT_PREFIX: &str = "chat-";
/// The harness id of the pinned, operator-run Hermes route.
pub const HERMES: &str = "hermes_acp";

const MAX_FILE: usize = 64 * 1024;
const MAX_LINE: usize = 1024 * 1024;
const MAX_TURN_BYTES: usize = 32 * 1024 * 1024;
const MAX_REPLY: usize = 64 * 1024;
const MAX_TOOLS: usize = 200;
pub const MAX_PROMPT: usize = 64 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(60);
const CANCEL_GRACE: Duration = Duration::from_secs(2);
const WRITE_GRACE: Duration = Duration::from_secs(2);
const REDACTED: &str = "[redacted]";

fn default_turn() -> u64 {
    600
}

/// One harness, as the operator's file describes it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: String,
    pub name: String,
    /// The program (an absolute path) and its arguments.
    pub command: Vec<String>,
    /// NAMES of environment variables of the server the harness receives.
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default = "default_turn")]
    pub turn_seconds: u64,
    /// Optional operator-approved local Git bundle; never supplied by a browser.
    #[serde(default)]
    pub repository: Option<harness_git::Seed>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listing {
    harnesses: Vec<Definition>,
}

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let reserved = ["PATH", "HOME", "TMPDIR", "SHELL", "USER", "IFS"];
    (1..=64).contains(&name.len())
        && bytes.next().is_some_and(|first| first.is_ascii_uppercase())
        && bytes.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        && !name.starts_with("REDDINGTON_")
        && !name.starts_with("LD_")
        && !reserved.contains(&name)
}

fn plain(text: &str, most: usize) -> bool {
    (1..=most).contains(&text.len()) && !text.chars().any(char::is_control)
}

impl Definition {
    pub fn validate(&self) -> std::result::Result<(), String> {
        if !valid_id(&self.id) || self.id == HERMES {
            return Err(format!(
                "harness id `{}` is not usable (letters, digits, - and _; `{HERMES}` is reserved)",
                self.id
            ));
        }
        if !plain(&self.name, 80) {
            return Err(format!(
                "harness `{}` needs a name of 1 to 80 characters",
                self.id
            ));
        }
        if !(1..=32).contains(&self.command.len())
            || self.command.iter().any(|part| !plain(part, 1024))
            || !self.command[0].starts_with('/')
        {
            return Err(format!(
                "harness `{}` needs a command of 1 to 32 parts whose first is an absolute path",
                self.id
            ));
        }
        if self.env.len() > 16 || self.env.iter().any(|name| !valid_env_name(name)) {
            return Err(format!(
                "harness `{}` lists up to 16 environment variable NAMES (capital letters, digits and _)",
                self.id
            ));
        }
        if !(10..=1800).contains(&self.turn_seconds) {
            return Err(format!(
                "harness `{}` needs turn_seconds from 10 to 1800",
                self.id
            ));
        }
        if let Some(repository) = &self.repository {
            repository.validate()?;
        }
        Ok(())
    }

    /// Whether the program is there to run.
    pub fn available(&self) -> bool {
        std::path::Path::new(&self.command[0]).is_file()
    }
}

/// What the instance was started with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub harnesses: Vec<Definition>,
    /// The least isolation a harness turn runs with.
    pub require: Level,
    /// How long a thread's sandbox outlives its last turn.
    pub idle_ms: i64,
    /// Optional cumulative reserved ACP protocol-time allowance per thread.
    pub thread_seconds: Option<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            harnesses: Vec::new(),
            require: Level::User,
            idle_ms: 14 * 86_400_000,
            thread_seconds: None,
        }
    }
}

pub fn parse_listing(text: &str) -> std::result::Result<Vec<Definition>, String> {
    if text.len() > MAX_FILE {
        return Err(format!("{FILE_ENV}: the file is larger than 64 KiB"));
    }
    // The file names variables; a value pasted into it is refused whole.
    if contains_secret_material(text) {
        return Err(format!(
            "{FILE_ENV}: the file holds what looks like a secret; list variable NAMES under `env`"
        ));
    }
    let listing: Listing =
        serde_json::from_str(text).map_err(|error| format!("{FILE_ENV}: {error}"))?;
    if listing.harnesses.len() > 16 {
        return Err(format!("{FILE_ENV}: at most 16 harnesses"));
    }
    for (index, harness) in listing.harnesses.iter().enumerate() {
        harness
            .validate()
            .map_err(|error| format!("{FILE_ENV}: {error}"))?;
        if listing.harnesses[..index]
            .iter()
            .any(|other| other.id == harness.id)
        {
            return Err(format!(
                "{FILE_ENV}: harness `{}` is listed twice",
                harness.id
            ));
        }
    }
    Ok(listing.harnesses)
}

impl Settings {
    pub fn from_lookup(
        lookup: impl Fn(&str) -> Option<String>,
        read: impl Fn(&str) -> std::io::Result<String>,
    ) -> std::result::Result<Self, String> {
        let mut settings = Settings::default();
        if let Some(text) = lookup(REQUIRE_ENV) {
            settings.require = Level::parse(text.trim())
                .ok_or_else(|| format!("{REQUIRE_ENV} must be `none`, `user` or `namespaces`"))?;
        }
        if let Some(text) = lookup(IDLE_DAYS_ENV) {
            let days = text
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|days| (1..=365).contains(days))
                .ok_or_else(|| format!("{IDLE_DAYS_ENV} must be a whole number from 1 to 365"))?;
            settings.idle_ms = days * 86_400_000;
        }
        if let Some(text) = lookup(THREAD_SECONDS_ENV) {
            settings.thread_seconds = Some(
                text.trim()
                    .parse::<u64>()
                    .ok()
                    .filter(|value| {
                        (crate::harness_time::MIN_TURN..=crate::harness_time::MAX_THREAD)
                            .contains(value)
                    })
                    .ok_or_else(|| {
                        format!("{THREAD_SECONDS_ENV} must be a whole number from 10 to 604800")
                    })?,
            );
        }
        if let Some(path) = lookup(FILE_ENV) {
            let path = path.trim();
            if !path.starts_with('/') {
                return Err(format!("{FILE_ENV} must be an absolute path"));
            }
            let text = read(path).map_err(|_| format!("{FILE_ENV}: the file cannot be read"))?;
            settings.harnesses = parse_listing(&text)?;
        }
        Ok(settings)
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// Reads the settings and the harness file. Called once at start.
pub fn configure() -> std::result::Result<&'static Settings, String> {
    let settings = Settings::from_lookup(
        |name| std::env::var(name).ok(),
        |path| std::fs::read_to_string(path),
    )?;
    Ok(SETTINGS.get_or_init(|| settings))
}

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(Settings::default)
}

pub fn definition(id: &str) -> Option<&'static Definition> {
    settings().harnesses.iter().find(|harness| harness.id == id)
}

pub fn time_request(definition: &Definition) -> crate::harness_time::Request {
    crate::harness_time::Request {
        turn_seconds: definition.turn_seconds,
        thread_seconds: settings().thread_seconds,
    }
}

/// The isolation a harness turn needs: the stronger of the two settings.
pub fn required() -> Level {
    settings().require.max(sandbox::settings().require)
}

/// Whether a harness may run at `level`.
pub fn admits(level: Level) -> Result<()> {
    let require = required();
    if level < require {
        return Err(Error::Invalid(format!(
            "a harness needs sandbox isolation `{}`; this server offers `{}`. Run the server as root, or let the owner accept less with {REQUIRE_ENV}",
            require.as_str(),
            level.as_str()
        )));
    }
    Ok(())
}

/// What the Studio shows about harnesses: never a command or a value.
pub fn snapshot() -> Value {
    let offered = sandbox::offered();
    let harnesses: Vec<Value> = settings()
        .harnesses
        .iter()
        .map(|harness| {
            let env: Vec<Value> = harness
                .env
                .iter()
                .map(|name| {
                    let set = std::env::var(name).is_ok_and(|value| !value.is_empty());
                    json!({ "name": name, "status": if set { "SET" } else { "MISSING ENV" } })
                })
                .collect();
            let mut info = json!({
                "id": harness.id,
                "name": harness.name,
                "available": harness.available(),
                "env": env,
                "turn_seconds": harness.turn_seconds,
            });
            if harness.repository.is_some() {
                info["git_project"] = json!(true);
            }
            info
        })
        .collect();
    json!({
        "harnesses": harnesses,
        "require": required(),
        "offered": offered,
        "admitted": offered >= required(),
        "idle_days": settings().idle_ms / 86_400_000,
        "thread_seconds": settings().thread_seconds,
    })
}

/// How a thread answers what its harness asks leave for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Every request is refused.
    Plan,
    /// A person answers every request (the default).
    Manual,
    /// Reading, searching and editing are allowed; a person answers the rest.
    Auto,
    /// Every request is allowed.
    FullAccess,
}

impl Mode {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "plan" => Some(Mode::Plan),
            "manual" => Some(Mode::Manual),
            "auto" => Some(Mode::Auto),
            "full_access" => Some(Mode::FullAccess),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Plan => "plan",
            Mode::Manual => "manual",
            Mode::Auto => "auto",
            Mode::FullAccess => "full_access",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
    Ask,
}

/// What a mode answers to a request about a tool of `kind`.
pub fn decide(mode: Mode, kind: Option<&str>) -> Decision {
    match mode {
        Mode::Plan => Decision::Deny,
        Mode::FullAccess => Decision::Allow,
        Mode::Manual => Decision::Ask,
        Mode::Auto => match kind {
            Some("read" | "search" | "think" | "edit") => Decision::Allow,
            _ => Decision::Ask,
        },
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PermissionRequest {
    pub tool: ToolCall,
    pub options: Vec<PermissionOption>,
}

/// The answer sent for a request: one grant for this call, never a standing one.
pub fn outcome(options: &[PermissionOption], allow: bool) -> Value {
    let wanted = if allow { "allow_once" } else { "reject_once" };
    match options.iter().find(|option| option.kind == wanted) {
        Some(option) => json!({ "outcome": { "outcome": "selected", "optionId": option.id } }),
        // No one-time grant on offer: the request is refused rather than widened.
        None => json!({ "outcome": { "outcome": "cancelled" } }),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    Text(String),
    Thought(String),
    Tool(ToolCall),
    Plan(Vec<Value>),
    Other,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    Response {
        id: u64,
        result: std::result::Result<Value, String>,
    },
    Update(Update),
    Permission {
        id: Value,
        request: PermissionRequest,
    },
    /// A request this client does not serve (files, terminals).
    Request {
        id: Value,
    },
    Ignored,
}

/// Text from the harness, made safe to show on one line: no terminal codes,
/// no control characters, bounded.
pub fn clean(text: &str, most: usize) -> String {
    let mut cleaned: String = printable(text)
        .chars()
        .filter(|character| !character.is_control())
        .take(most)
        .collect();
    if cleaned.len() > most {
        let mut end = most;
        while !cleaned.is_char_boundary(end) {
            end -= 1;
        }
        cleaned.truncate(end);
    }
    cleaned
}

fn text_of(value: Option<&Value>, most: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(|text| clean(text, most))
        .filter(|text| !text.is_empty())
}

fn tool_of(value: &Value) -> Option<ToolCall> {
    Some(ToolCall {
        id: text_of(value.get("toolCallId"), 64)?,
        title: text_of(value.get("title"), 200),
        kind: text_of(value.get("kind"), 32),
        status: text_of(value.get("status"), 32),
    })
}

fn chunk(update: &Value) -> Option<String> {
    let content = update.get("content")?;
    (content.get("type")?.as_str()? == "text")
        .then(|| content.get("text")?.as_str().map(str::to_owned))
        .flatten()
}

/// Reads one line the harness wrote. `session` is the session this turn owns:
/// updates about any other are dropped.
pub fn parse(line: &str, session: Option<&str>) -> std::result::Result<Incoming, String> {
    let message: Value =
        serde_json::from_str(line).map_err(|_| "the harness wrote a line that is not JSON")?;
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        let id = message
            .get("id")
            .and_then(Value::as_u64)
            .ok_or("the harness answered without an id")?;
        let result = match message.get("error") {
            Some(error) => Err(text_of(error.get("message"), 300)
                .unwrap_or_else(|| "the harness reported an error".into())),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        return Ok(Incoming::Response { id, result });
    };
    let params = message.get("params").unwrap_or(&Value::Null);
    let ours = session.is_some() && params.get("sessionId").and_then(Value::as_str) == session;
    if let Some(id) = message.get("id") {
        if method != "session/request_permission" || !ours {
            return Ok(Incoming::Request { id: id.clone() });
        }
        let Some(tool) = params.get("toolCall").and_then(tool_of) else {
            return Ok(Incoming::Request { id: id.clone() });
        };
        let options = params
            .get("options")
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .take(8)
                    .filter_map(|option| {
                        Some(PermissionOption {
                            id: text_of(option.get("optionId"), 64)?,
                            name: text_of(option.get("name"), 80)?,
                            kind: text_of(option.get("kind"), 32)?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Ok(Incoming::Permission {
            id: id.clone(),
            request: PermissionRequest { tool, options },
        });
    }
    if method != "session/update" || !ours {
        return Ok(Incoming::Ignored);
    }
    let Some(update) = params.get("update") else {
        return Ok(Incoming::Ignored);
    };
    let parsed = match update.get("sessionUpdate").and_then(Value::as_str) {
        Some("agent_message_chunk") => chunk(update).map(Update::Text),
        Some("agent_thought_chunk") => chunk(update).map(Update::Thought),
        Some("tool_call" | "tool_call_update") => tool_of(update).map(Update::Tool),
        Some("plan") => update
            .get("entries")
            .and_then(Value::as_array)
            .map(|entries| {
                Update::Plan(
                    entries
                        .iter()
                        .take(32)
                        .filter_map(|entry| {
                            Some(json!({
                                "content": text_of(entry.get("content"), 200)?,
                                "status": text_of(entry.get("status"), 32),
                            }))
                        })
                        .collect(),
                )
            }),
        _ => None,
    };
    Ok(Incoming::Update(parsed.unwrap_or(Update::Other)))
}

fn frame(message: Value) -> String {
    let mut line = message.to_string();
    line.push('\n');
    line
}

/// The values a harness was given, so they never leave in what it says.
#[derive(Clone, Default)]
pub struct Secrets(Vec<String>);

impl Secrets {
    pub fn new(values: impl IntoIterator<Item = String>) -> Self {
        let mut values: Vec<String> = values
            .into_iter()
            .filter(|value| value.len() >= 8)
            .collect();
        // Longest first: a value that contains another is replaced whole.
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        Secrets(values)
    }

    pub fn hide(&self, text: &str) -> String {
        let mut hidden = text.to_owned();
        for value in &self.0 {
            if hidden.contains(value.as_str()) {
                hidden = hidden.replace(value.as_str(), REDACTED);
            }
        }
        hidden
    }
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
}

/// Replaces what has the shape of a credential. Words that merely contain
/// `sk-` (`task-1`, `disk-usage`) are left alone.
fn redact(text: &str) -> String {
    const PREFIXES: [&str; 6] = ["sk-", "ghp_", "github_pat_", "xoxb-", "xoxp-", "AIza"];
    let bytes = text.as_bytes();
    let lowered = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    let run = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| token_byte(**byte))
            .count()
    };
    while index < bytes.len() {
        let rest = &text[index..];
        let boundary = index == 0 || !bytes[index - 1].is_ascii_alphanumeric();
        if boundary && let Some(prefix) = PREFIXES.iter().find(|prefix| rest.starts_with(**prefix))
        {
            let length = run(index + prefix.len());
            if length >= 16 {
                out.push_str(REDACTED);
                index += prefix.len() + length;
                continue;
            }
        }
        if rest.starts_with("Bearer ") {
            let length = run(index + 7);
            if length >= 16 {
                out.push_str("Bearer ");
                out.push_str(REDACTED);
                index += 7 + length;
                continue;
            }
        }
        let lower = &lowered[index..];
        if lower.starts_with("api_key=") {
            let length = bytes[index + 8..]
                .iter()
                .take_while(|byte| !byte.is_ascii_whitespace())
                .count();
            if length >= 8 {
                out.push_str(&rest[..8]);
                out.push_str(REDACTED);
                index += 8 + length;
                continue;
            }
        }
        if lower.starts_with("authorization:") {
            let length = bytes[index + 14..]
                .iter()
                .take_while(|byte| **byte != b'\n')
                .count();
            if bytes[index + 14..index + 14 + length]
                .iter()
                .any(|byte| !byte.is_ascii_whitespace())
            {
                out.push_str(&rest[..14]);
                out.push(' ');
                out.push_str(REDACTED);
                index += 14 + length;
                continue;
            }
        }
        let width = rest.chars().next().map_or(1, char::len_utf8);
        out.push_str(&rest[..width]);
        index += width;
    }
    out
}

/// Drops terminal colour codes and other control characters, keeping line
/// breaks and tabs.
fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '\u{1b}' => match characters.peek() {
                Some('[') => {
                    characters.next();
                    for next in characters.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    characters.next();
                    for next in characters.by_ref() {
                        if next == '\u{7}' || next == '\u{1b}' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {
                if characters.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(character),
            other if other.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

/// A harness reply as it is stored: printable, without credential-shaped
/// text, and within `most` bytes.
pub fn scrub(text: &str, most: usize) -> String {
    const CUT: &str = "\n\n[reply cut: it was longer than a chat message holds]";
    let mut scrubbed = redact(&printable(text));
    if scrubbed.len() > most {
        let mut end = most.saturating_sub(CUT.len());
        while !scrubbed.is_char_boundary(end) {
            end -= 1;
        }
        scrubbed.truncate(end);
        scrubbed.push_str(CUT);
    }
    scrubbed
}

/// One tool call of a turn, as the thread keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolRecord {
    pub call: ToolCall,
    pub duration_ms: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The harness has a session; `resumed` tells whether it is the thread's earlier one.
    Started {
        resumed: bool,
    },
    Text(String),
    Thought(String),
    Tool(ToolCall),
    Plan(Vec<Value>),
    /// A request a person must answer.
    Permission {
        request_id: String,
        request: PermissionRequest,
    },
    PermissionResolved {
        request_id: String,
        tool_id: String,
        allowed: bool,
        by: &'static str,
    },
    Notice(String),
}

pub struct TurnInput<'a> {
    pub definition: &'a Definition,
    pub session: &'a Session,
    /// Optional independent Git project under the sandbox root.
    pub project: Option<&'a std::path::Path>,
    /// The harness's own session id from the thread's earlier turn.
    pub resume: Option<&'a str>,
    /// What the person wrote now.
    pub prompt: &'a str,
    /// Persona and earlier messages, sent only when no session is resumed.
    pub context: Option<&'a str>,
    pub mode: Mode,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TurnEnd {
    pub reply: String,
    pub tools: Vec<ToolRecord>,
    pub acp_session_id: Option<String>,
    pub stop_reason: String,
    pub cancelled: bool,
    pub resumed: bool,
    /// Why the turn ended early, when it did.
    pub failure: Option<String>,
}

struct Lines {
    reader: BufReader<ChildStdout>,
    buffer: Vec<u8>,
    total: usize,
}

impl Lines {
    /// The next line, or `None` at the end of the stream. Dropping the future
    /// loses nothing: a partial line stays in the buffer.
    async fn next(&mut self) -> std::result::Result<Option<String>, String> {
        loop {
            let available = self
                .reader
                .fill_buf()
                .await
                .map_err(|_| "the harness's output cannot be read")?;
            if available.is_empty() {
                return Ok(None);
            }
            let (taken, complete) = match available.iter().position(|byte| *byte == b'\n') {
                Some(at) => (at + 1, true),
                None => (available.len(), false),
            };
            self.buffer.extend_from_slice(&available[..taken]);
            self.reader.consume(taken);
            self.total += taken;
            if self.buffer.len() > MAX_LINE || self.total > MAX_TURN_BYTES {
                return Err("the harness wrote more than this server reads in a turn".into());
            }
            if complete {
                let line = std::mem::take(&mut self.buffer);
                let line = String::from_utf8(line)
                    .map_err(|_| "the harness wrote a line that is not UTF-8")?;
                if !line.trim().is_empty() {
                    return Ok(Some(line));
                }
            }
        }
    }
}

struct Peer {
    stdin: ChildStdin,
    lines: Lines,
    next_id: u64,
    write_deadline: Instant,
    write_failed: bool,
}

fn write_until(now: Instant, deadline: Instant) -> Instant {
    deadline.min(now + WRITE_GRACE)
}

impl Peer {
    async fn send(&mut self, message: Value) -> std::result::Result<(), String> {
        // A partial JSON frame cannot be resumed or retried safely. A peer
        // that no longer reads must not hold a sandbox or turn indefinitely.
        if self.write_failed {
            return Err("the harness stopped reading".into());
        }
        let now = Instant::now();
        let until = write_until(now, self.write_deadline);
        if until <= now {
            self.write_failed = true;
            return Err("the harness reached its write deadline".into());
        }
        let bytes = frame(message);
        let sent = tokio::time::timeout_at(until, async {
            self.stdin.write_all(bytes.as_bytes()).await?;
            self.stdin.flush().await
        })
        .await;
        if !matches!(sent, Ok(Ok(()))) {
            self.write_failed = true;
            return Err("the harness stopped reading within the write limit".into());
        }
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> std::result::Result<u64, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await?;
        Ok(id)
    }

    async fn refuse(&mut self, id: Value) -> std::result::Result<(), String> {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "Client capability disabled" },
        }))
        .await
    }

    /// A call made before the turn's prompt: whatever else arrives meanwhile
    /// (a replayed conversation, a request) is dropped or refused.
    async fn call(&mut self, method: &str, params: Value) -> std::result::Result<Value, String> {
        let id = self.request(method, params).await?;
        loop {
            let Some(line) = self.lines.next().await? else {
                return Err("the harness exited before it answered".into());
            };
            match parse(&line, None)? {
                Incoming::Response {
                    id: answered,
                    result,
                } if answered == id => return result,
                Incoming::Request { id } | Incoming::Permission { id, .. } => {
                    self.refuse(id).await?
                }
                _ => {}
            }
        }
    }
}

fn quoted(part: &str) -> String {
    format!("'{}'", part.replace('\'', "'\\''"))
}

type Answer =
    Pin<Box<dyn Future<Output = (Value, String, PermissionRequest, Option<bool>)> + Send>>;

async fn handshake(
    peer: &mut Peer,
    input: &TurnInput<'_>,
    cwd: &str,
) -> std::result::Result<(String, bool, Option<String>), String> {
    let started = peer
        .call(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {},
                "clientInfo": { "name": "reddington", "version": env!("CARGO_PKG_VERSION") },
            }),
        )
        .await?;
    if started.get("protocolVersion").and_then(Value::as_u64) != Some(1) {
        return Err("the harness did not agree on protocol version 1".into());
    }
    let loads = started
        .get("agentCapabilities")
        .and_then(|capabilities| capabilities.get("loadSession"))
        .and_then(Value::as_bool)
        == Some(true);
    let location = json!({ "cwd": cwd, "mcpServers": [] });
    let mut notice = None;
    if let Some(earlier) = input.resume {
        if loads {
            let mut params = location.clone();
            params["sessionId"] = json!(earlier);
            match peer.call("session/load", params).await {
                Ok(_) => return Ok((earlier.to_owned(), true, None)),
                Err(_) => {
                    notice = Some(
                        "The harness could not reopen this thread's session; it starts a new one with the thread's text as context."
                            .to_owned(),
                    )
                }
            }
        } else {
            notice = Some(
                "This harness does not reopen sessions; it gets the thread's text as context."
                    .to_owned(),
            );
        }
    }
    let opened = peer.call("session/new", location).await?;
    let session = opened
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|id| (1..=256).contains(&id.len()) && !id.chars().any(char::is_control))
        .ok_or("the harness did not return a session")?;
    Ok((session.to_owned(), false, notice))
}

/// Runs one turn of a harness inside `input.session` and reports what it
/// does as it happens. The process lives for this call only.
///
/// `ask` is called for a request a person must answer; `None` means nobody
/// can be asked, and the request is refused.
pub async fn turn(
    input: TurnInput<'_>,
    mut on_event: impl FnMut(Event) + Send,
    mut ask: impl FnMut(&str, &PermissionRequest) -> Option<oneshot::Receiver<bool>> + Send,
    cancelled: impl Future<Output = ()> + Send,
) -> Result<TurnEnd> {
    let definition = input.definition;
    admits(input.session.level)?;
    if !definition.available() {
        return Err(Error::Invalid(format!(
            "harness `{}` is not installed on this server",
            definition.id
        )));
    }
    let mut given = Vec::new();
    let program = format!(
        "exec {}",
        definition
            .command
            .iter()
            .map(|part| quoted(part))
            .collect::<Vec<_>>()
            .join(" ")
    );
    // The initial cwd is the sandbox root: its namespace launcher may need
    // to rebind it under private /tmp. Only after privileges are dropped do
    // we enter the validated project directory; HOME remains the root.
    let script = if input.project.is_some() {
        format!("cd project && {program}")
    } else {
        program
    };
    // CPU time is counted across the harness's threads: twice the wall time is generous.
    let (program, line) =
        sandbox::command_line(input.session, &script, definition.turn_seconds * 2);
    let mut command = Command::new(program);
    command
        .args(line)
        .current_dir(&input.session.dir)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", &input.session.dir)
        .env("TMPDIR", "/tmp")
        .env("LANG", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    for name in &definition.env {
        if let Ok(value) = std::env::var(name)
            && !value.is_empty()
        {
            command.env(name, &value);
            given.push(value);
        }
    }
    let secrets = Secrets::new(given);
    let deadline = Instant::now() + Duration::from_secs(definition.turn_seconds);
    let mut child = command
        .spawn()
        .map_err(|_| Error::Invalid("the harness could not be started".into()))?;
    let group = child.id();
    let mut peer = Peer {
        stdin: child.stdin.take().expect("piped"),
        lines: Lines {
            reader: BufReader::new(child.stdout.take().expect("piped")),
            buffer: Vec::new(),
            total: 0,
        },
        next_id: 0,
        write_deadline: deadline,
        write_failed: false,
    };
    let cwd = input
        .project
        .unwrap_or(&input.session.dir)
        .to_string_lossy()
        .into_owned();
    let mut end = TurnEnd {
        reply: String::new(),
        tools: Vec::new(),
        acp_session_id: None,
        stop_reason: "failed".into(),
        cancelled: false,
        resumed: false,
        failure: None,
    };
    tokio::pin!(cancelled);
    let opened = tokio::select! {
        opened = tokio::time::timeout_at(deadline.min(Instant::now() + HANDSHAKE), handshake(&mut peer, &input, &cwd)) => Some(
            opened.unwrap_or_else(|_| Err("the harness did not start a session in time".into())),
        ),
        _ = &mut cancelled => None,
    };
    let session = match opened {
        Some(Ok((session, resumed, notice))) => {
            end.acp_session_id = Some(session.clone());
            end.resumed = resumed;
            on_event(Event::Started { resumed });
            if let Some(notice) = notice {
                on_event(Event::Notice(notice));
            }
            Some(session)
        }
        Some(Err(failure)) => {
            if Instant::now() >= deadline {
                end.stop_reason = "timeout".into();
                end.failure =
                    Some("the turn reached this harness's time limit during session setup".into());
            } else {
                end.failure = Some(secrets.hide(&failure));
            }
            None
        }
        None => {
            end.cancelled = true;
            end.stop_reason = "cancelled".into();
            None
        }
    };
    if let Some(session) = session {
        let text = match (end.resumed, input.context) {
            (false, Some(context)) if !context.trim().is_empty() => {
                format!("{context}\n\n{}", input.prompt)
            }
            _ => input.prompt.to_owned(),
        };
        let running = drive(
            &mut peer,
            &session,
            &text,
            input.mode,
            &secrets,
            deadline,
            &mut end,
            &mut on_event,
            &mut ask,
            cancelled.as_mut(),
        )
        .await;
        if let Err(failure) = running {
            if Instant::now() >= deadline && !end.cancelled && end.stop_reason == "failed" {
                end.stop_reason = "timeout".into();
            }
            // Preserve the time-limit reason if stopping was already underway.
            if end.failure.is_none() {
                end.failure = Some(secrets.hide(&failure));
            }
        }
    }
    if peer.write_failed {
        // A partial frame leaves the remote session state ambiguous.
        end.acp_session_id = None;
    }
    // Nothing of the turn outlives it: the process, then its whole group.
    let _ = child.start_kill();
    if let Some(group) = group {
        let _ = Command::new("/bin/kill")
            .args(["-s", "KILL", "--", &format!("-{group}")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = child.wait().await;
    end.reply = secrets.hide(&end.reply);
    Ok(end)
}

/// Text arrives in pieces, and a value can be cut between two of them: a
/// piece hidden on its own hides nothing then. The veil shows text only once
/// what follows can no longer complete a value. It holds back the word
/// being written, a `Bearer ` before it, and an ending that is the start of
/// a value the harness was given.
#[derive(Default)]
struct Veil {
    held: String,
}

impl Veil {
    /// The longest word held back; a longer run of text without a space is shown as it comes.
    const WORD: usize = 4_096;

    fn push(&mut self, delta: &str, secrets: &Secrets) -> String {
        self.held.push_str(delta);
        let bytes = self.held.as_bytes();
        let mut cut = bytes.len();
        // Text whose end could be the start of a value waits for what follows.
        for value in &secrets.0 {
            let most = value.len().min(bytes.len());
            if let Some(length) = (1..=most)
                .rev()
                .filter(|length| value.is_char_boundary(*length))
                .find(|length| self.held.ends_with(&value[..*length]))
            {
                cut = cut.min(bytes.len() - length);
            }
        }
        let floor = cut.saturating_sub(Self::WORD);
        while cut > floor && token_byte(bytes[cut - 1]) {
            cut -= 1;
        }
        if self.held[..cut].ends_with("Bearer ") {
            cut -= "Bearer ".len();
        }
        // A whole value that lies across the cut is kept together.
        for value in &secrets.0 {
            for (at, _) in self.held.match_indices(value.as_str()) {
                if at < cut && cut < at + value.len() {
                    cut = at;
                }
            }
        }
        let rest = self.held.split_off(cut);
        let shown = redact(&secrets.hide(&self.held));
        self.held = rest;
        shown
    }

    fn flush(&mut self, secrets: &Secrets) -> String {
        redact(&secrets.hide(&std::mem::take(&mut self.held)))
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive(
    peer: &mut Peer,
    session: &str,
    text: &str,
    mode: Mode,
    secrets: &Secrets,
    deadline: Instant,
    end: &mut TurnEnd,
    on_event: &mut (impl FnMut(Event) + Send),
    ask: &mut (impl FnMut(&str, &PermissionRequest) -> Option<oneshot::Receiver<bool>> + Send),
    cancelled: Pin<&mut (impl Future<Output = ()> + Send)>,
) -> std::result::Result<(), String> {
    let mut veil = Veil::default();
    let outcome = drive_turn(
        peer, session, text, mode, secrets, deadline, end, on_event, ask, cancelled, &mut veil,
    )
    .await;
    // What was held back while more could follow is shown now, on every way out.
    let rest = veil.flush(secrets);
    if !rest.is_empty() && end.reply.len() + rest.len() <= MAX_REPLY {
        end.reply.push_str(&rest);
        on_event(Event::Text(rest));
    }
    outcome
}

#[allow(clippy::too_many_arguments)]
async fn drive_turn(
    peer: &mut Peer,
    session: &str,
    text: &str,
    mode: Mode,
    secrets: &Secrets,
    deadline: Instant,
    end: &mut TurnEnd,
    on_event: &mut (impl FnMut(Event) + Send),
    ask: &mut (impl FnMut(&str, &PermissionRequest) -> Option<oneshot::Receiver<bool>> + Send),
    mut cancelled: Pin<&mut (impl Future<Output = ()> + Send)>,
    veil: &mut Veil,
) -> std::result::Result<(), String> {
    let prompt = peer
        .request(
            "session/prompt",
            json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] }),
        )
        .await?;
    let mut waiting: FuturesUnordered<Answer> = FuturesUnordered::new();
    let mut started: Vec<(String, Instant)> = Vec::new();
    let mut asked = 0u32;
    // Permission ids carry the moment the turn began. Numbered from 1 in
    // every turn, a card left open from an earlier turn answered whatever
    // this turn asked first.
    let turn_mark = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0);
    // Set once the turn is being stopped: the harness gets a moment to say so itself.
    let mut stopping: Option<Instant> = None;
    loop {
        let limit = stopping.unwrap_or(deadline);
        tokio::select! {
            line = peer.lines.next() => {
                let Some(line) = line? else {
                    return match stopping {
                        Some(_) => Ok(()),
                        None => Err("the harness exited before the turn ended".into()),
                    };
                };
                match parse(&line, Some(session))? {
                    Incoming::Response { id, result } if id == prompt => {
                        let reason = result?
                            .get("stopReason")
                            .and_then(Value::as_str)
                            .filter(|reason| matches!(*reason, "end_turn" | "max_tokens" | "max_turn_requests" | "refusal" | "cancelled"))
                            .ok_or("the harness ended the turn without a known reason")?
                            .to_owned();
                        if stopping.is_none() {
                            end.stop_reason = reason;
                        }
                        return Ok(());
                    }
                    Incoming::Update(Update::Text(delta)) => {
                        let delta = veil.push(&delta, secrets);
                        if !delta.is_empty() && end.reply.len() + delta.len() <= MAX_REPLY {
                            end.reply.push_str(&delta);
                            on_event(Event::Text(delta));
                        }
                    }
                    Incoming::Update(Update::Thought(delta)) => {
                        on_event(Event::Thought(redact(&secrets.hide(&clean(&delta, 2_000)))))
                    }
                    Incoming::Update(Update::Tool(mut call)) => {
                        call.title = call.title.map(|title| redact(&secrets.hide(&title)));
                        let known = end.tools.iter().position(|record| record.call.id == call.id);
                        let at = match known {
                            Some(at) => at,
                            None if end.tools.len() < MAX_TOOLS => {
                                started.push((call.id.clone(), Instant::now()));
                                end.tools.push(ToolRecord { call: call.clone(), duration_ms: 0 });
                                end.tools.len() - 1
                            }
                            None => continue,
                        };
                        let record = &mut end.tools[at];
                        // An update names only what changed.
                        record.call.title = call.title.or(record.call.title.take());
                        record.call.kind = call.kind.or(record.call.kind.take());
                        record.call.status = call.status.or(record.call.status.take());
                        record.duration_ms = started[at].1.elapsed().as_millis() as i64;
                        on_event(Event::Tool(record.call.clone()));
                    }
                    Incoming::Update(Update::Plan(mut entries)) => {
                        for entry in &mut entries {
                            if let Some(content) = entry.get("content").and_then(Value::as_str) {
                                entry["content"] = json!(redact(&secrets.hide(content)));
                            }
                        }
                        on_event(Event::Plan(entries))
                    }
                    Incoming::Permission { id, mut request } => {
                        request.tool.title = request.tool.title.map(|title| redact(&secrets.hide(&title)));
                        let decision = if stopping.is_some() {
                            Decision::Deny
                        } else {
                            decide(mode, request.tool.kind.as_deref())
                        };
                        asked += 1;
                        let request_id = format!("perm-{turn_mark:x}-{asked}");
                        let answer = match decision {
                            Decision::Ask if asked <= 200 => ask(&request_id, &request),
                            _ => None,
                        };
                        match (decision, answer) {
                            (Decision::Ask, Some(answer)) => {
                                on_event(Event::Permission { request_id: request_id.clone(), request: request.clone() });
                                waiting.push(Box::pin(async move {
                                    (id, request_id, request, answer.await.ok())
                                }));
                            }
                            (decision, _) => {
                                let allowed = decision == Decision::Allow;
                                let reply = if stopping.is_some() {
                                    json!({ "outcome": { "outcome": "cancelled" } })
                                } else {
                                    outcome(&request.options, allowed)
                                };
                                // Allowed only if the harness offered a one-time grant.
                                let allowed = allowed && reply["outcome"]["outcome"] == "selected";
                                peer.send(json!({ "jsonrpc": "2.0", "id": id, "result": reply })).await?;
                                on_event(Event::PermissionResolved {
                                    request_id,
                                    tool_id: request.tool.id,
                                    allowed,
                                    by: if decision == Decision::Ask { "nobody" } else { "mode" },
                                });
                            }
                        }
                    }
                    Incoming::Request { id } => peer.refuse(id).await?,
                    _ => {}
                }
            }
            Some((id, request_id, request, answered)) = waiting.next(), if !waiting.is_empty() => {
                let reply = match answered {
                    Some(allow) if stopping.is_none() => outcome(&request.options, allow),
                    _ => json!({ "outcome": { "outcome": "cancelled" } }),
                };
                let allowed = answered == Some(true) && reply["outcome"]["outcome"] == "selected";
                peer.send(json!({ "jsonrpc": "2.0", "id": id, "result": reply })).await?;
                on_event(Event::PermissionResolved {
                    request_id,
                    tool_id: request.tool.id,
                    allowed,
                    by: if answered.is_some() { "person" } else { "nobody" },
                });
            }
            _ = &mut cancelled, if stopping.is_none() => {
                end.cancelled = true;
                end.stop_reason = "cancelled".into();
                let grace = Instant::now() + CANCEL_GRACE;
                stopping = Some(grace);
                peer.write_deadline = grace;
                peer.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } })).await?;
            }
            _ = tokio::time::sleep_until(limit) => {
                match stopping {
                    Some(_) => return Ok(()),
                    None => {
                        end.stop_reason = "timeout".into();
                        end.failure = Some("the turn reached this harness's time limit".into());
                        let grace = Instant::now() + CANCEL_GRACE;
                        stopping = Some(grace);
                        peer.write_deadline = grace;
                        peer.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": session } })).await?;
                    }
                }
            }
        }
    }
}

/// What a thread remembers about its harness between turns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HarnessThread {
    pub session_id: String,
    pub harness_id: String,
    #[serde(skip)]
    pub acp_session_id: Option<String>,
    pub permission_mode: String,
    pub turns: i64,
    pub last_stop_reason: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chat_harness_sessions(
            session_id TEXT PRIMARY KEY,
            harness_id TEXT NOT NULL,
            acp_session_id TEXT CHECK(acp_session_id IS NULL OR length(acp_session_id) BETWEEN 1 AND 256),
            permission_mode TEXT NOT NULL DEFAULT 'manual'
                CHECK(permission_mode IN ('plan','manual','auto','full_access')),
            turns INTEGER NOT NULL DEFAULT 0,
            last_stop_reason TEXT,
            created_ms INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL
         ) STRICT;
         PRAGMA user_version=65;",
    )?;
    Ok(())
}

const THREAD_SELECT: &str = "SELECT session_id,harness_id,acp_session_id,permission_mode,turns,last_stop_reason,created_ms,updated_ms FROM chat_harness_sessions";

fn read_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<HarnessThread> {
    Ok(HarnessThread {
        session_id: row.get(0)?,
        harness_id: row.get(1)?,
        acp_session_id: row.get(2)?,
        permission_mode: row.get(3)?,
        turns: row.get(4)?,
        last_stop_reason: row.get(5)?,
        created_ms: row.get(6)?,
        updated_ms: row.get(7)?,
    })
}

impl SqliteStore {
    pub fn harness_thread(&self, session_id: &str) -> Result<Option<HarnessThread>> {
        Ok(self
            .connection
            .query_row(
                &format!("{THREAD_SELECT} WHERE session_id=?1"),
                [session_id],
                read_thread,
            )
            .optional()?)
    }

    /// The thread's harness state, created on first use. A thread moved to
    /// another harness keeps its mode and forgets the earlier one's session.
    pub fn open_harness_thread(
        &mut self,
        session_id: &str,
        harness_id: &str,
        now: i64,
    ) -> Result<HarnessThread> {
        self.chat_session(session_id)?;
        if !valid_id(harness_id) {
            return Err(Error::Invalid("invalid harness id".into()));
        }
        self.connection.execute(
            "INSERT INTO chat_harness_sessions(session_id,harness_id,created_ms,updated_ms)
             VALUES(?1,?2,?3,?3)
             ON CONFLICT(session_id) DO UPDATE SET
                acp_session_id=CASE WHEN harness_id=excluded.harness_id THEN acp_session_id END,
                harness_id=excluded.harness_id",
            params![session_id, harness_id, now],
        )?;
        self.harness_thread(session_id)?.ok_or(Error::NotFound)
    }

    pub fn set_harness_mode(&mut self, session_id: &str, mode: Mode, now: i64) -> Result<()> {
        let changed = self.connection.execute(
            "UPDATE chat_harness_sessions SET permission_mode=?2, updated_ms=?3 WHERE session_id=?1",
            params![session_id, mode.as_str(), now],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// Records how a turn ended and the session the harness can reopen.
    pub fn record_harness_turn(
        &mut self,
        session_id: &str,
        acp_session_id: Option<&str>,
        stop_reason: &str,
        now: i64,
    ) -> Result<()> {
        self.connection.execute(
            "UPDATE chat_harness_sessions
             SET acp_session_id=?2, last_stop_reason=?3, turns=turns+1, updated_ms=?4
             WHERE session_id=?1",
            params![session_id, acp_session_id, clean(stop_reason, 32), now],
        )?;
        Ok(())
    }

    /// Stores a harness reply. Unlike a person's message it is not refused for
    /// looking like it holds a secret: it is scrubbed and stored.
    pub fn insert_harness_reply(
        &mut self,
        session_id: &str,
        mut insert: ChatMessageInsert,
    ) -> Result<ChatMessage> {
        insert.role = "assistant".into();
        insert.content = scrub(&insert.content, crate::studio_chat::MAX_CONTENT);
        if insert.content.trim().is_empty() {
            insert.content = "(the harness ended the turn without text)".into();
        }
        self.insert_chat_message_scrubbed(session_id, insert)
    }

    /// Store the scrubbed ACP reply and end its receipt in the same transaction.
    pub fn finish_harness_turn_with_reply(
        &mut self,
        session_id: &str,
        user_message_id: &str,
        mut insert: ChatMessageInsert,
        outcome: crate::harness_turns::Outcome,
        archive: Option<&crate::harness_event_archive::Archive>,
    ) -> Result<ChatMessage> {
        insert.role = "assistant".into();
        insert.content = scrub(&insert.content, crate::studio_chat::MAX_CONTENT);
        if insert.content.trim().is_empty() {
            insert.content = "(the harness ended the turn without text)".into();
        }
        self.insert_chat_message_with(session_id, insert, |tx, id, now| {
            crate::harness_turns::finish(tx, session_id, user_message_id, Some(id), outcome, now)?;
            crate::harness_event_archive::record(tx, session_id, user_message_id, archive)
        })
    }

    /// Sandboxes of chat threads that are gone, or that nobody used since
    /// `before`; also drops harness state whose thread is gone.
    pub fn stale_chat_sandboxes(&mut self, before: i64, limit: u32) -> Result<Vec<SandboxRow>> {
        self.connection.execute(
            "DELETE FROM chat_harness_sessions WHERE session_id NOT IN (SELECT id FROM chat_sessions)",
            [],
        )?;
        let keys: Vec<String> = self
            .connection
            .prepare(
                "SELECT session_key FROM agent_sandboxes
                 WHERE session_key LIKE 'chat-%'
                   AND (last_used_ms<?1 OR session_key NOT IN (SELECT id FROM chat_sessions))
                 ORDER BY last_used_ms LIMIT ?2",
            )?
            .query_map(params![before, limit], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        keys.iter().map(|key| self.sandbox(key)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_never_extend_the_turn_deadline_or_their_own_limit() {
        let now = Instant::now();
        assert_eq!(
            write_until(now, now + Duration::from_millis(10)),
            now + Duration::from_millis(10)
        );
        assert_eq!(
            write_until(now, now + Duration::from_secs(60)),
            now + WRITE_GRACE
        );
        assert_eq!(write_until(now, now), now);
    }

    fn definition() -> Definition {
        serde_json::from_value(json!({
            "id": "coder",
            "name": "Coder",
            "command": ["/usr/local/bin/coder-acp", "--stdio"],
            "env": ["CODER_API_KEY"],
        }))
        .unwrap()
    }

    #[test]
    fn a_harness_file_names_programs_and_variables_and_no_values() {
        let harness = definition();
        assert!(harness.validate().is_ok());
        assert_eq!(harness.turn_seconds, 600);
        let broken = |change: fn(&mut Definition)| {
            let mut harness = definition();
            change(&mut harness);
            harness.validate().is_err()
        };
        assert!(broken(|harness| harness.id = HERMES.into()));
        assert!(broken(|harness| harness.command[0] = "coder-acp".into()));
        assert!(broken(|harness| harness.command.clear()));
        assert!(broken(|harness| harness.command.push("two\nlines".into())));
        assert!(broken(|harness| harness.env = vec!["lower_case".into()]));
        assert!(broken(|harness| harness.env = vec!["PATH".into()]));
        assert!(broken(|harness| harness.env = vec!["LD_PRELOAD".into()]));
        assert!(broken(
            |harness| harness.env = vec!["REDDINGTON_AUTH_FILE".into()]
        ));
        assert!(broken(|harness| harness.turn_seconds = 5));
        assert!(broken(|harness| harness.name.clear()));

        let listed = parse_listing(
            r#"{"harnesses":[{"id":"a","name":"A","command":["/bin/a"]},{"id":"b","name":"B","command":["/bin/b"],"turn_seconds":30}]}"#,
        )
        .unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[1].turn_seconds, 30);
        for refused in [
            r#"{"harnesses":[{"id":"a","name":"A","command":["/bin/a"]},{"id":"a","name":"B","command":["/bin/b"]}]}"#,
            r#"{"harnesses":[{"id":"a","name":"A","command":["/bin/a"],"api_key":"x"}]}"#,
            r#"{"harnesses":[{"id":"a","name":"A","command":["/bin/a","--header","Authorization: abc"]}]}"#,
            r#"{"harnesses":[],"extra":1}"#,
        ] {
            assert!(parse_listing(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn settings_default_to_a_user_per_thread_and_refuse_bad_values() {
        let from = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            Settings::from_lookup(
                |name| {
                    pairs
                        .iter()
                        .find(|pair| pair.0 == name)
                        .map(|pair| pair.1.clone())
                },
                |path| match path {
                    "/etc/harnesses.json" => {
                        Ok(r#"{"harnesses":[{"id":"a","name":"A","command":["/bin/a"]}]}"#.into())
                    }
                    _ => Err(std::io::Error::other("missing")),
                },
            )
        };
        let defaults = from(&[]).unwrap();
        assert_eq!(defaults.require, Level::User);
        assert_eq!(defaults.idle_ms, 14 * 86_400_000);
        assert!(defaults.harnesses.is_empty());
        assert_eq!(defaults.thread_seconds, None);
        let set = from(&[
            (REQUIRE_ENV, "none"),
            (IDLE_DAYS_ENV, "3"),
            (THREAD_SECONDS_ENV, "35"),
            (FILE_ENV, "/etc/harnesses.json"),
        ])
        .unwrap();
        assert_eq!(set.require, Level::None);
        assert_eq!(set.idle_ms, 3 * 86_400_000);
        assert_eq!(set.thread_seconds, Some(35));
        assert_eq!(set.harnesses[0].id, "a");
        assert!(from(&[(REQUIRE_ENV, "strong")]).is_err());
        assert!(from(&[(IDLE_DAYS_ENV, "0")]).is_err());
        for bad in ["", "9", "604801", "soon"] {
            assert!(from(&[(THREAD_SECONDS_ENV, bad)]).is_err());
        }
        assert!(from(&[(FILE_ENV, "relative.json")]).is_err());
        assert!(from(&[(FILE_ENV, "/etc/missing.json")]).is_err());
    }

    #[test]
    fn a_mode_answers_requests_and_grants_only_once() {
        assert_eq!(decide(Mode::Plan, Some("read")), Decision::Deny);
        assert_eq!(decide(Mode::Manual, Some("read")), Decision::Ask);
        assert_eq!(decide(Mode::Auto, Some("edit")), Decision::Allow);
        assert_eq!(decide(Mode::Auto, Some("execute")), Decision::Ask);
        assert_eq!(decide(Mode::Auto, Some("fetch")), Decision::Ask);
        assert_eq!(decide(Mode::Auto, None), Decision::Ask);
        assert_eq!(decide(Mode::FullAccess, Some("execute")), Decision::Allow);
        for mode in [Mode::Plan, Mode::Manual, Mode::Auto, Mode::FullAccess] {
            assert_eq!(Mode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(Mode::parse("root"), None);

        let option = |id: &str, kind: &str| PermissionOption {
            id: id.into(),
            name: id.into(),
            kind: kind.into(),
        };
        let offered = [
            option("always", "allow_always"),
            option("once", "allow_once"),
            option("no", "reject_once"),
        ];
        assert_eq!(outcome(&offered, true)["outcome"]["optionId"], "once");
        assert_eq!(outcome(&offered, false)["outcome"]["optionId"], "no");
        // Only a standing grant on offer: nothing is granted.
        let standing = [option("always", "allow_always")];
        assert_eq!(outcome(&standing, true)["outcome"]["outcome"], "cancelled");
        assert_eq!(outcome(&[], false)["outcome"]["outcome"], "cancelled");
    }

    #[test]
    fn lines_from_the_harness_are_read_for_this_session_only() {
        let update = |session: &str, update: Value| {
            json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": session, "update": update } })
                .to_string()
        };
        let text = json!({ "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": "hi" } });
        assert_eq!(
            parse(&update("s1", text.clone()), Some("s1")).unwrap(),
            Incoming::Update(Update::Text("hi".into()))
        );
        assert_eq!(
            parse(&update("other", text.clone()), Some("s1")).unwrap(),
            Incoming::Ignored
        );
        assert_eq!(parse(&update("s1", text), None).unwrap(), Incoming::Ignored);
        let tool = json!({ "sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Run \u{1b}[31mtests", "kind": "execute", "status": "pending" });
        let Incoming::Update(Update::Tool(call)) = parse(&update("s1", tool), Some("s1")).unwrap()
        else {
            panic!("tool call expected")
        };
        assert_eq!(call.title.as_deref(), Some("Run tests"));
        assert_eq!(call.kind.as_deref(), Some("execute"));

        let permission = json!({
            "jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
            "params": { "sessionId": "s1", "toolCall": { "toolCallId": "t1", "kind": "execute" },
                        "options": [{ "optionId": "y", "name": "Yes", "kind": "allow_once" }, { "optionId": 3 }] },
        })
        .to_string();
        let Incoming::Permission { id, request } = parse(&permission, Some("s1")).unwrap() else {
            panic!("permission expected")
        };
        assert_eq!(id, json!(7));
        assert_eq!(request.options.len(), 1);
        // The same request about another session, and any other request, is not served.
        assert!(matches!(
            parse(&permission, Some("s2")).unwrap(),
            Incoming::Request { .. }
        ));
        let read = json!({ "jsonrpc": "2.0", "id": 8, "method": "fs/read_text_file", "params": { "sessionId": "s1", "path": "/etc/passwd" } }).to_string();
        assert!(matches!(
            parse(&read, Some("s1")).unwrap(),
            Incoming::Request { .. }
        ));

        assert_eq!(
            parse(
                r#"{"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}"#,
                Some("s1")
            )
            .unwrap(),
            Incoming::Response {
                id: 2,
                result: Ok(json!({ "stopReason": "end_turn" }))
            }
        );
        assert_eq!(
            parse(
                r#"{"jsonrpc":"2.0","id":2,"error":{"code":-1,"message":"auth\u0007 required"}}"#,
                None
            )
            .unwrap(),
            Incoming::Response {
                id: 2,
                result: Err("auth required".into())
            }
        );
        assert!(parse("not json", None).is_err());
        assert!(parse(r#"{"jsonrpc":"2.0","result":1}"#, None).is_err());
    }

    #[test]
    fn a_reply_is_stored_printable_and_without_what_looks_like_a_key() {
        let key = format!("sk-{}", "a1B2".repeat(6));
        let said = format!(
            "\u{1b}[32mdone\u{1b}[0m: task-1 and disk-usage stay.\r\nkey {key} and Bearer {} and api_key=abcdefgh1234\nAuthorization: Basic abc123\nBearer of news",
            "t0ken".repeat(5)
        );
        let stored = scrub(&said, 16_384);
        assert!(stored.starts_with("done: task-1 and disk-usage stay.\nkey [redacted] and Bearer [redacted] and api_key=[redacted]\n"));
        assert!(stored.contains("Authorization: [redacted]"));
        assert!(stored.ends_with("Bearer of news"));
        assert!(!stored.contains(&key));
        assert!(!stored.contains('\u{1b}'));

        let long = "é".repeat(20_000);
        let cut = scrub(&long, 16_384);
        assert!(cut.len() <= 16_384);
        assert!(cut.ends_with("holds]"));

        let secrets = Secrets::new(["hunter2-hunter2".to_owned(), "short".to_owned()]);
        assert_eq!(
            secrets.hide("the key is hunter2-hunter2."),
            "the key is [redacted]."
        );
        assert_eq!(secrets.hide("short stays"), "short stays");
        assert_eq!(quoted("it's"), "'it'\\''s'");
    }

    #[test]
    fn a_value_cut_between_two_pieces_is_still_hidden() {
        let secrets = Secrets::new(["hunter2-very-long-password".to_string()]);
        let pieces = [
            "The password is hunter2-very",
            "-long-password, and the key is sk-abcdefgh",
            "ijklmnopqrstuvwx. Send Bearer ",
            "abcdefghijklmnopqrstuvwxyz012345",
            " to résumé-service, then stop.",
        ];
        let mut veil = Veil::default();
        let mut shown = String::new();
        for piece in pieces {
            let part = veil.push(piece, &secrets);
            // Nothing shown so far holds a value or the start of one.
            shown.push_str(&part);
            assert!(!shown.contains("hunter2"), "{shown}");
            assert!(!shown.contains("sk-abcdefgh"), "{shown}");
            assert!(
                !shown.contains("abcdefghijklmnopqrstuvwxyz012345"),
                "{shown}"
            );
        }
        shown.push_str(&veil.flush(&secrets));
        // The full stop after the key is taken with it: a key may end in one.
        assert_eq!(
            shown,
            format!(
                "The password is {REDACTED}, and the key is {REDACTED} Send Bearer {REDACTED} to résumé-service, then stop."
            )
        );
        // Without values to hide, only the word being written waits.
        let none = Secrets::default();
        let mut veil = Veil::default();
        assert_eq!(veil.push("Hello wor", &none), "Hello ");
        assert_eq!(veil.push("ld. ", &none), "world. ");
        assert_eq!(veil.flush(&none), "");
    }
}
