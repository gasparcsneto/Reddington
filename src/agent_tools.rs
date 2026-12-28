//! Native tools for the agent tool loop: catalog, turn parsing, and the
//! workspace-scoped file and shell tools. Tools that need the store or the
//! network (memory, skills, web, MCP) are dispatched by the worker.
use crate::model::{Error, Result};
use crate::permission::PermissionMode;
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

/// Directory the file and shell tools are confined to. Unset disables them.
pub const WORKSPACE_ENV: &str = "REDDINGTON_AGENT_WORKSPACE";
/// Must be `1` for `shell_run` to execute anything.
pub const SHELL_ENV: &str = "REDDINGTON_AGENT_SHELL";
pub const DEFAULT_ITERATIONS: u32 = 6;
pub const MAX_ITERATIONS: u32 = 16;
const MAX_FILE_BYTES: u64 = 262_144;
const MAX_READ_CHARS: usize = 24_000;
const MAX_LIST_ENTRIES: usize = 200;
const MAX_SHELL_OUTPUT: usize = 16_000;
const MAX_RESULT_CHARS: usize = 6_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Read,
    Write,
    Exec,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ToolSpec {
    pub id: &'static str,
    pub description: &'static str,
    /// JSON shape of the arguments object, shown to the model and the Studio.
    pub arguments: &'static str,
    pub effect: Effect,
}

pub const NATIVE_TOOLS: &[ToolSpec] = &[
    ToolSpec {
        id: "calculator",
        description: "Evaluate bounded decimal arithmetic (+, -, *, /, %, parentheses); binary64, not exact decimal accounting.",
        arguments: r#"{"expression": "2 + 3 * (4 - 1)"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "todo_list",
        description: "Read this attempt's agent-reported task list.",
        arguments: r#"{}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "todo_write",
        description: "Replace this attempt's task list (at most 12 tasks and one in progress). Completion is self-reported.",
        arguments: r#"{"items":[{"id":"review","title":"Review the input","status":"pending|in_progress|completed"}]}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "fs_list",
        description: "List a directory inside the agent workspace.",
        arguments: r#"{"path": "relative dir, default ."}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "fs_read",
        description: "Read a UTF-8 text file inside the agent workspace.",
        arguments: r#"{"path": "relative file"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "fs_find",
        description: "Find literal, case-sensitive file or directory names recursively inside the workspace; no file contents or symlinks.",
        arguments: r#"{"path": "relative dir, default .", "query": "literal name fragment"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "fs_search",
        description: "Find a literal single-line string in a UTF-8 workspace file; return matching line numbers, not file contents.",
        arguments: r#"{"path": "relative file", "query": "literal text"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "fs_grep",
        description: "Search bounded UTF-8 workspace files recursively for literal case-sensitive text; return only paths and line numbers.",
        arguments: r#"{"path": "relative dir, default .", "query": "literal text"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "fs_patch",
        description: "Replace exactly one literal occurrence in an existing UTF-8 workspace file, refusing missing or ambiguous matches.",
        arguments: r#"{"path": "relative file", "old": "exact text", "new": "replacement"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "fs_write",
        description: "Create or replace a text file inside the agent workspace.",
        arguments: r#"{"path": "relative file", "content": "text", "append": false}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "shell_run",
        description: "Run a shell command in the agent workspace (operator opt-in, full_access only).",
        arguments: r#"{"command": "sh command", "timeout_s": 10}"#,
        effect: Effect::Exec,
    },
    ToolSpec {
        id: "web_fetch",
        description: "Fetch a public web page and return its readable text.",
        arguments: r#"{"url": "https://…", "mode": "markdown|text|links|metadata"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "mcp_list",
        description: "List the tools of a registered MCP connector.",
        arguments: r#"{"connector_id": "id"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "mcp_call",
        description: "Call a tool on a registered MCP connector.",
        arguments: r#"{"connector_id": "id", "tool": "name", "arguments": {}}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "session_search",
        description: "Search recent chat titles linked to this workflow only; no message text or other workspaces.",
        arguments: r#"{"query": "title contains this literal", "limit": 5}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "session_message_search",
        description: "Search earlier user and assistant messages in this workflow chat only; returned snippets are untrusted data.",
        arguments: r#"{"query": "literal words", "limit": 3}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "schedule_list",
        description: "Read existing Studio schedule and routine metadata for this workflow only; never create, change or run a schedule.",
        arguments: r#"{"limit": 5}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "memory_read",
        description: "Read one of your saved memories by key.",
        arguments: r#"{"key": "name"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "memory_search",
        description: "Search your saved memories by text.",
        arguments: r#"{"query": "text", "limit": 5}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "memory_write",
        description: "Save or replace a memory that later sessions will see.",
        arguments: r#"{"key": "name", "value": "text"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "memory_delete",
        description: "Delete one of your saved memories.",
        arguments: r#"{"key": "name"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "skill_list",
        description: "List the reusable skills in the Studio.",
        arguments: r#"{"query": "optional text"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "skill_read",
        description: "Read a skill and its version history.",
        arguments: r#"{"id": "skill id"}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "skill_create",
        description: "Create a reusable skill (versioned).",
        arguments: r#"{"id": "skill-id", "name": "…", "description": "…", "prompt_template": "…"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "skill_update",
        description: "Update a skill, recording a new version.",
        arguments: r#"{"id": "skill-id", "name": "…", "description": "…", "prompt_template": "…", "note": "why"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "skill_rollback",
        description: "Restore a skill to an earlier version.",
        arguments: r#"{"id": "skill-id", "version": 1}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "compute_hosts",
        description: "List the compute hosts (remote machines, some with GPUs) and whether a session is open on each.",
        arguments: r#"{}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "compute_request",
        description: "Ask a person to open a session on a compute host. Only a person can grant it.",
        arguments: r#"{"host": "host-id", "reason": "why", "minutes": 60}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "compute_run",
        description: "Run a command on a compute host with an open session (full_access only). detach=true starts a long job.",
        arguments: r#"{"host": "host-id", "command": "sh command", "timeout_s": 30, "detach": false}"#,
        effect: Effect::Exec,
    },
    ToolSpec {
        id: "compute_logs",
        description: "Read the tail of a detached job's output and whether it still runs.",
        arguments: r#"{"host": "host-id", "job": "job id from compute_run", "lines": 40}"#,
        effect: Effect::Read,
    },
    ToolSpec {
        id: "compute_push",
        description: "Copy a file from the agent workspace to the session's folder on a compute host.",
        arguments: r#"{"host": "host-id", "local": "relative file", "remote": "relative file"}"#,
        effect: Effect::Write,
    },
    ToolSpec {
        id: "compute_pull",
        description: "Copy a file from the session's folder on a compute host into the agent workspace.",
        arguments: r#"{"host": "host-id", "remote": "relative file", "local": "relative file"}"#,
        effect: Effect::Write,
    },
];

pub fn spec(id: &str) -> Option<&'static ToolSpec> {
    NATIVE_TOOLS.iter().find(|tool| tool.id == id)
}

/// The native tools an agent may use: the known ids among its allow-list.
pub fn enabled(allowed: &[String]) -> Vec<&'static ToolSpec> {
    NATIVE_TOOLS
        .iter()
        .filter(|tool| allowed.iter().any(|id| id == tool.id))
        .collect()
}

/// Permission gate applied before every invocation.
pub fn permits(tool: &ToolSpec, mode: PermissionMode) -> Result<()> {
    match (tool.effect, mode) {
        (_, PermissionMode::Plan) => Err(Error::Invalid("plan mode does not run tools".into())),
        (Effect::Exec, PermissionMode::FullAccess) => Ok(()),
        (Effect::Exec, _) => Err(Error::Invalid(format!(
            "{} requires the full_access permission mode",
            tool.id
        ))),
        _ => Ok(()),
    }
}

/// One executed tool call, as recorded in the agent step trace.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Invocation {
    pub tool: String,
    pub arguments: Value,
    pub ok: bool,
    pub result: Value,
    pub duration_ms: i64,
    /// The call was turned down before anything ran: the tool is not enabled for
    /// this agent, or the permission mode does not allow it.
    pub refused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Turn {
    Call {
        tool: String,
        arguments: Map<String, Value>,
    },
    Final(String),
}

fn fenced(reply: &str) -> Option<&str> {
    let start = reply.find("```")?;
    let rest = &reply[start + 3..];
    let rest = rest.strip_prefix("json").unwrap_or(rest);
    let end = rest.find("```")?;
    Some(rest[..end].trim())
}

/// Reads a model reply as a tool call (`{"tool": …, "arguments": {…}}`, bare
/// or in a code fence) or as the final answer.
pub fn parse_turn(reply: &str, tools: &[&ToolSpec]) -> Turn {
    let trimmed = reply.trim();
    let candidates = [Some(trimmed), fenced(trimmed)];
    for candidate in candidates.into_iter().flatten() {
        let Ok(Value::Object(object)) = serde_json::from_str::<Value>(candidate) else {
            continue;
        };
        if let Some(Value::String(text)) = object.get("final") {
            return Turn::Final(text.clone());
        }
        let Some(name) = object.get("tool").and_then(Value::as_str) else {
            continue;
        };
        if !tools.iter().any(|tool| tool.id == name) {
            continue;
        }
        let arguments = match object.get("arguments") {
            Some(Value::Object(arguments)) => arguments.clone(),
            _ => Map::new(),
        };
        return Turn::Call {
            tool: name.to_owned(),
            arguments,
        };
    }
    Turn::Final(trimmed.to_owned())
}

/// System text that teaches the model the tool protocol.
pub fn preamble(tools: &[&ToolSpec], memories: &[(String, String)]) -> String {
    let mut text = String::from(
        "You can use tools. To call one, reply with ONLY a JSON object and nothing else:\n\
         {\"tool\": \"<name>\", \"arguments\": {…}}\n\
         You will then receive the result and may call another tool. When you are done, \
         reply with the final answer as plain text (not JSON).\n\nTools:\n",
    );
    for tool in tools {
        text.push_str(&format!(
            "- {}: {} Arguments: {}\n",
            tool.id, tool.description, tool.arguments
        ));
    }
    if !memories.is_empty() {
        text.push_str("\nYour saved memories from earlier sessions:\n");
        for (key, value) in memories {
            text.push_str(&format!("- {key}: {value}\n"));
        }
    }
    text
}

/// Truncates a tool result for the transcript and the trace.
pub fn clip(value: &Value) -> Value {
    let encoded = value.to_string();
    if encoded.len() <= MAX_RESULT_CHARS {
        return value.clone();
    }
    let kept: String = encoded.chars().take(MAX_RESULT_CHARS).collect();
    json!({ "truncated": true, "preview": kept })
}

/// The user prompt for the next model turn: the task plus every tool result so far.
pub fn transcript(prompt: &str, calls: &[Invocation]) -> String {
    let mut text = prompt.to_owned();
    if calls.is_empty() {
        return text;
    }
    text.push_str("\n\n## Tool results so far\n");
    for (index, call) in calls.iter().enumerate() {
        text.push_str(&format!(
            "[{}] {} {} -> {} {}\n",
            index + 1,
            call.tool,
            call.arguments,
            if call.ok { "ok" } else { "error" },
            call.result
        ));
    }
    text.push_str("\nCall another tool with a JSON object, or reply with the final answer.");
    text
}

/// The configured agent workspace directory, canonicalised.
pub fn workspace_root() -> Result<PathBuf> {
    let raw = std::env::var(WORKSPACE_ENV).unwrap_or_default();
    if raw.trim().is_empty() {
        return Err(Error::Invalid(format!(
            "agent workspace is not configured; set {WORKSPACE_ENV}"
        )));
    }
    let root = Path::new(raw.trim())
        .canonicalize()
        .map_err(|_| Error::Invalid("agent workspace directory does not exist".into()))?;
    if !root.is_dir() || root == Path::new("/") {
        return Err(Error::Invalid(
            "agent workspace must be a dedicated directory".into(),
        ));
    }
    Ok(root)
}

/// Resolves a relative path inside `root`, refusing `..`, absolute paths, and
/// symlinks that leave the workspace.
pub fn resolve_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let outside = || Error::Invalid("path must stay inside the agent workspace".into());
    if relative.len() > 512 || relative.contains('\0') {
        return Err(outside());
    }
    let mut joined = root.to_path_buf();
    for part in Path::new(relative).components() {
        match part {
            // Where the sandboxes of the other sessions are kept: the shared
            // folder's file tools do not reach into them.
            Component::Normal(name) if joined == root && name == crate::sandbox::SESSIONS_DIR => {
                return Err(outside());
            }
            Component::Normal(name) => joined.push(name),
            Component::CurDir => {}
            _ => return Err(outside()),
        }
    }
    // Canonicalise the deepest name that exists, so links cannot lead out.
    // A link is a name that exists even when what it points at does not: such
    // a dangling link fails here, where a write through it would have created
    // the file it names, anywhere.
    let mut existing = joined.as_path();
    while existing.symlink_metadata().is_err() {
        existing = existing.parent().ok_or_else(outside)?;
    }
    let canonical = existing.canonicalize().map_err(|_| outside())?;
    if !canonical.starts_with(root) {
        return Err(outside());
    }
    // A different name must not bypass the private session directory.
    // Check both the normal location and its canonical location (if present).
    let sessions = root.join(crate::sandbox::SESSIONS_DIR);
    if canonical.starts_with(&sessions)
        || sessions
            .canonicalize()
            .is_ok_and(|private| canonical.starts_with(private))
    {
        return Err(outside());
    }
    Ok(joined)
}

fn text_arg<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<&'a str> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid(format!("missing string argument `{name}`")))
}

pub fn fs_list(root: &Path, arguments: &Map<String, Value>) -> Result<Value> {
    fs_list_scoped(root, arguments, |_| true)
}

/// Inspect a bounded number of directory entries. The worker also checks
/// each entry against its dedicated-UID sandbox ownership policy.
pub fn fs_list_scoped(
    root: &Path,
    arguments: &Map<String, Value>,
    permitted: impl Fn(&Path) -> bool,
) -> Result<Value> {
    const MAX_SCAN: usize = 1000;
    let relative = arguments.get("path").and_then(Value::as_str).unwrap_or(".");
    let directory = resolve_path(root, relative)?;
    let mut entries = Vec::new();
    let listing = std::fs::read_dir(&directory)
        .map_err(|_| Error::Invalid("directory cannot be listed".into()))?;
    let mut truncated = false;
    for (index, entry) in listing.enumerate() {
        if index == MAX_SCAN {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let candidate = Path::new(relative).join(name);
        let Some(candidate) = candidate.to_str() else {
            continue;
        };
        let Ok(path) = resolve_path(root, candidate) else {
            continue;
        };
        if !permitted(&path) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        entries.push(json!({
            "name": name,
            "kind": if metadata.is_dir() { "dir" } else { "file" },
            "bytes": metadata.len(),
        }));
    }
    entries.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    truncated |= entries.len() > MAX_LIST_ENTRIES;
    entries.truncate(MAX_LIST_ENTRIES);
    Ok(json!({ "path": relative, "entries": entries, "truncated": truncated }))
}

/// A bounded name-only walk. Never follow symlinks, including a symlink
/// in the supplied starting path, and apply the sandbox policy at every hop.
pub fn fs_find_scoped(
    root: &Path,
    arguments: &Map<String, Value>,
    permitted: impl Fn(&Path) -> bool,
) -> Result<Value> {
    walk_search(root, arguments, permitted, false)
}

/// Recursive text lookup shares the same path and traversal policy as name lookup.
pub fn fs_grep_scoped(
    root: &Path,
    arguments: &Map<String, Value>,
    permitted: impl Fn(&Path) -> bool,
) -> Result<Value> {
    walk_search(root, arguments, permitted, true)
}

fn walk_search(
    root: &Path,
    arguments: &Map<String, Value>,
    permitted: impl Fn(&Path) -> bool,
    content: bool,
) -> Result<Value> {
    const MAX_SCAN: usize = 1000;
    const MAX_DEPTH: usize = 8;
    const MAX_MATCHES: usize = 100;
    const MAX_MATCH_BYTES: usize = 4000;
    let relative = match arguments.get("path") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| Error::Invalid("path must be a string".into()))?,
        None => ".",
    };
    let query = text_arg(arguments, "query")?;
    let safe = |value: &str| {
        !value.chars().any(char::is_control)
            && !crate::model_providers::contains_secret_material(value)
    };
    if arguments
        .keys()
        .any(|key| !matches!(key.as_str(), "path" | "query"))
        || query.is_empty()
        || query.len() > 256
        || !safe(query)
        || !safe(relative)
    {
        return Err(Error::Invalid(
            if content {
                "search requires a non-secret single-line literal of 1–256 bytes and an optional directory"
            } else {
                "find requires a non-secret literal name of 1–256 bytes and an optional directory"
            }
            .into(),
        ));
    }
    let directory = resolve_path(root, relative)?;
    let denied = || Error::Invalid("directory cannot be searched".into());
    let plain_dir = |directory: &Path| {
        directory
            .ancestors()
            .take_while(|path| path.starts_with(root))
            .all(|path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir()))
    };
    if !plain_dir(&directory) || !permitted(&directory) {
        return Err(denied());
    }
    let start = directory.strip_prefix(root).map_err(|_| denied())?;
    let mut pending = vec![(start.to_path_buf(), 0_usize)];
    let mut matches = Vec::<Value>::new();
    let mut bytes = 0;
    let mut remaining = 1_048_576;
    let mut files = 0;
    let mut scanned = 0;
    let mut truncated = false;
    'walk: while let Some((path, depth)) = pending.pop() {
        let Some(relative_dir) = path.to_str() else {
            continue;
        };
        let Ok(directory) = resolve_path(root, relative_dir) else {
            continue;
        };
        if !plain_dir(&directory) || !permitted(&directory) {
            continue;
        }
        let listing = match std::fs::read_dir(&directory) {
            Ok(listing) => listing,
            Err(_) if depth == 0 => return Err(denied()),
            Err(_) => {
                truncated = true;
                continue;
            }
        };
        for entry in listing {
            if scanned == MAX_SCAN {
                truncated = true;
                break 'walk;
            }
            scanned += 1;
            let Ok(entry) = entry else {
                truncated = true;
                continue;
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let candidate = path.join(name);
            let Some(relative) = candidate.to_str() else {
                continue;
            };
            if relative.len() > 512 {
                truncated = true;
                continue;
            }
            if !safe(relative) {
                continue;
            }
            let Ok(target) = resolve_path(root, relative) else {
                continue;
            };
            if !permitted(&target) {
                continue;
            }
            let Ok(metadata) = target.symlink_metadata() else {
                continue;
            };
            if !metadata.is_dir() && !metadata.is_file() {
                continue;
            }
            let found = if content && metadata.is_file() {
                if files == 64 || remaining == 0 {
                    truncated = true;
                    break 'walk;
                }
                files += 1;
                match search_text_file(&target, &metadata, &permitted, query, &mut remaining) {
                    Some(lines) => lines
                        .into_iter()
                        .map(|line| json!({ "path": relative, "line": line }))
                        .collect(),
                    None => {
                        truncated = true;
                        Vec::new()
                    }
                }
            } else if !content && name.contains(query) {
                vec![json!(relative)]
            } else {
                Vec::new()
            };
            for result in found {
                let cost = result.to_string().len() + 1;
                if matches.len() == MAX_MATCHES || bytes + cost > MAX_MATCH_BYTES {
                    truncated = true;
                    break 'walk;
                }
                bytes += cost;
                matches.push(result);
            }
            if metadata.is_dir() {
                if depth + 1 < MAX_DEPTH {
                    pending.push((candidate, depth + 1));
                } else {
                    truncated = true;
                }
            }
        }
    }
    if content {
        matches.sort_by(|a, b| {
            a["path"]
                .as_str()
                .cmp(&b["path"].as_str())
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
        });
    } else {
        matches.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
    }
    Ok(json!({ "path": relative, "matches": matches, "truncated": truncated }))
}

/// Limit actual bytes, including failed reads. The opened object must still
/// match the checked regular file. On Linux x86-64, do not follow a
/// swapped final symlink or block on a swapped FIFO.
fn search_text_file(
    path: &Path,
    before: &std::fs::Metadata,
    permitted: &impl Fn(&Path) -> bool,
    query: &str,
    remaining: &mut usize,
) -> Option<Vec<usize>> {
    use std::io::Read;
    if before.len() > MAX_FILE_BYTES || before.len() >= *remaining as u64 {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Linux O_NOFOLLOW and O_NONBLOCK (asm-generic fcntl ABI).
        options.custom_flags(0o400000 | 0o4000);
    }
    let file = options.open(path).ok()?;
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // Verify the object the kernel actually opened, not only the earlier
        // path resolution. A changed ancestor can otherwise escape the walk.
        let actual = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
        if actual.as_path() != path || !permitted(&actual) {
            return None;
        }
    }
    let opened = file.metadata().ok()?;
    if !opened.is_file() || opened.len() > MAX_FILE_BYTES || !permitted(path) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != opened.dev() || before.ino() != opened.ino() || opened.nlink() != 1 {
            return None;
        }
    }
    let cap = (*remaining).min(MAX_FILE_BYTES as usize + 1);
    let mut data = Vec::new();
    let read = file.take(cap as u64).read_to_end(&mut data);
    *remaining -= data.len();
    read.ok()?;
    if data.len() == cap || data.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&data).ok()?;
    if text.contains('\0') {
        return None;
    }
    Some(
        text.lines()
            .enumerate()
            .filter_map(|(index, line)| line.contains(query).then_some(index + 1))
            .take(101)
            .collect(),
    )
}

pub fn fs_read(root: &Path, arguments: &Map<String, Value>) -> Result<Value> {
    let relative = text_arg(arguments, "path")?;
    let path = resolve_path(root, relative)?;
    let before =
        std::fs::metadata(&path).map_err(|_| Error::Invalid("file does not exist".into()))?;
    if !before.is_file() || before.len() > MAX_FILE_BYTES {
        return Err(Error::Invalid(
            "only regular files up to 256 KiB can be read".into(),
        ));
    }
    let file = std::fs::File::open(&path)
        .map_err(|_| Error::Invalid("file does not exist or cannot be opened".into()))?;
    let metadata = file
        .metadata()
        .map_err(|_| Error::Invalid("file cannot be inspected".into()))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(Error::Invalid(
            "only regular files up to 256 KiB can be read".into(),
        ));
    }
    let content = read_bounded(file)?;
    let truncated = content.chars().count() > MAX_READ_CHARS;
    let content: String = content.chars().take(MAX_READ_CHARS).collect();
    Ok(json!({ "path": relative, "content": content, "truncated": truncated }))
}

fn read_bounded(reader: impl std::io::Read) -> Result<String> {
    use std::io::Read;
    let mut content = String::new();
    reader
        .take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut content)
        .map_err(|_| Error::Invalid("file is not UTF-8 text".into()))?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::Invalid("file grew beyond the 256 KiB limit".into()));
    }
    Ok(content)
}

/// Literal, case-sensitive search in one bounded file. Returning locations
/// instead of excerpts keeps the response small and avoids echoing file data.
pub fn fs_search(root: &Path, arguments: &Map<String, Value>) -> Result<Value> {
    use std::io::Read;
    const MAX_MATCHES: usize = 100;
    let relative = text_arg(arguments, "path")?;
    let query = text_arg(arguments, "query")?;
    if arguments.len() != 2
        || query.is_empty()
        || query.len() > 256
        || query.contains(['\r', '\n', '\0'])
        || crate::model_providers::contains_secret_material(query)
    {
        return Err(Error::Invalid(
            "search requires a non-secret, single-line literal of 1–256 bytes".into(),
        ));
    }
    let path = resolve_path(root, relative)?;
    let metadata =
        std::fs::metadata(&path).map_err(|_| Error::Invalid("file does not exist".into()))?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(Error::Invalid(
            "only regular files up to 256 KiB can be searched".into(),
        ));
    }
    let mut content = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut content))
        .map_err(|_| Error::Invalid("file cannot be read as UTF-8 text".into()))?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::Invalid("file exceeds 256 KiB".into()));
    }
    let mut lines = Vec::new();
    for (index, line) in content.lines().enumerate() {
        if line.contains(query) {
            lines.push(index + 1);
            if lines.len() > MAX_MATCHES {
                break;
            }
        }
    }
    let truncated = lines.len() > MAX_MATCHES;
    lines.truncate(MAX_MATCHES);
    Ok(json!({ "path": relative, "lines": lines, "truncated": truncated }))
}

/// Replace one unambiguous literal occurrence without writing on a rejected
/// precondition. Uses a same-directory temporary file for the final replacement.
pub fn fs_patch(root: &Path, arguments: &Map<String, Value>) -> Result<Value> {
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_PATCH: AtomicU64 = AtomicU64::new(0);

    let relative = text_arg(arguments, "path")?;
    let old = text_arg(arguments, "old")?;
    let new = text_arg(arguments, "new")?;
    if arguments.len() != 3
        || old.is_empty()
        || old == new
        || old.len() as u64 > MAX_FILE_BYTES
        || new.len() as u64 > MAX_FILE_BYTES
        || [old, new]
            .iter()
            .any(|text| crate::model_providers::contains_secret_material(text))
    {
        return Err(Error::Invalid(
            "patch requires distinct bounded, non-secret literal texts".into(),
        ));
    }
    let invalid_file =
        || Error::Invalid("patch requires an existing regular UTF-8 file up to 256 KiB".into());
    let path = resolve_path(root, relative)?
        .canonicalize()
        .map_err(|_| invalid_file())?;
    let metadata = path.metadata().map_err(|_| invalid_file())?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(invalid_file());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 || metadata.mode() & 0o7000 != 0 {
            return Err(Error::Invalid(
                "patch refuses multiply linked or special-mode files".into(),
            ));
        }
    }
    let read = || -> Result<String> {
        let mut text = String::new();
        std::fs::File::open(&path)
            .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text))
            .map_err(|_| invalid_file())?;
        if text.len() as u64 > MAX_FILE_BYTES {
            return Err(invalid_file());
        }
        Ok(text)
    };
    let source = read()?;
    let start = source
        .find(old)
        .ok_or_else(|| Error::Invalid("patch text was not found".into()))?;
    // Start after the first character, not the entire match, to reject overlaps.
    let next = start + old.chars().next().ok_or_else(invalid_file)?.len_utf8();
    if source[next..].contains(old) {
        return Err(Error::Invalid("patch text occurs more than once".into()));
    }
    let mut updated = source.clone();
    updated.replace_range(start..start + old.len(), new);
    if updated.len() as u64 > MAX_FILE_BYTES
        || crate::model_providers::contains_secret_material(&updated)
    {
        return Err(Error::Invalid(
            "patched text exceeds the bound or looks like secret material".into(),
        ));
    }
    let temp = path.with_file_name(format!(
        ".reddington-patch-{}-{}",
        std::process::id(),
        NEXT_PATCH.fetch_add(1, Ordering::Relaxed)
    ));
    let failure = || Error::Invalid("patch could not replace the file".into());
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // Only remove a temporary file this invocation successfully created.
    let mut file = options.open(&temp).map_err(|_| failure())?;
    let outcome = (|| -> Result<()> {
        file.write_all(updated.as_bytes()).map_err(|_| failure())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let created = file.metadata().map_err(|_| failure())?;
            if (created.uid(), created.gid()) != (metadata.uid(), metadata.gid()) {
                std::os::unix::fs::fchown(&file, Some(metadata.uid()), Some(metadata.gid()))
                    .map_err(|_| failure())?;
            }
        }
        file.set_permissions(metadata.permissions())
            .map_err(|_| failure())?;
        file.sync_all().map_err(|_| failure())?;
        // Detect an observed pathname replacement before rename. Neither
        // this check nor the content check is an atomic compare-and-swap.
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let created = file.metadata().map_err(|_| failure())?;
            let named = std::fs::symlink_metadata(&temp).map_err(|_| failure())?;
            let current = std::fs::symlink_metadata(&path).map_err(|_| failure())?;
            if (created.dev(), created.ino()) != (named.dev(), named.ino())
                || (metadata.dev(), metadata.ino()) != (current.dev(), current.ino())
            {
                return Err(Error::Invalid(
                    "file identity changed while preparing the patch".into(),
                ));
            }
        }
        if read()? != source {
            return Err(Error::Invalid(
                "file changed while preparing the patch".into(),
            ));
        }
        drop(file);
        std::fs::rename(&temp, &path).map_err(|_| failure())?;
        Ok(())
    })();
    if outcome.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    outcome?;
    Ok(json!({"path": relative, "bytes": updated.len(), "replacements": 1}))
}

pub fn fs_write(root: &Path, arguments: &Map<String, Value>) -> Result<Value> {
    use std::io::Write;
    let relative = text_arg(arguments, "path")?;
    let content = text_arg(arguments, "content")?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::Invalid("content exceeds 256 KiB".into()));
    }
    if crate::model_providers::contains_secret_material(content) {
        return Err(Error::Invalid(
            "content looks like secret material and was not written".into(),
        ));
    }
    let path = resolve_path(root, relative)?;
    let invalid = || Error::Invalid("path must name a regular file".into());
    if path == root {
        return Err(invalid());
    }
    match path.metadata() {
        Ok(meta) if !meta.is_file() => return Err(invalid()),
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(invalid()),
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|_| Error::Invalid("parent directory cannot be created".into()))?;
    }
    let append = arguments.get("append").and_then(Value::as_bool) == Some(true);
    let failure = || Error::Invalid("file cannot be written".into());
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false);
    if append {
        options.read(true).append(true);
    } else {
        options.write(true);
    }
    let mut file = options.open(&path).map_err(|_| failure())?;
    let metadata = file.metadata().map_err(|_| failure())?;
    if !metadata.is_file() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 || metadata.mode() & 0o7000 != 0 {
            return Err(Error::Invalid(
                "write refuses multiply linked or special-mode files".into(),
            ));
        }
    }
    if append {
        if metadata.len().saturating_add(content.len() as u64) > MAX_FILE_BYTES {
            return Err(Error::Invalid("appended file would exceed 256 KiB".into()));
        }
        let mut combined = read_bounded(&file)?;
        if combined.len().saturating_add(content.len()) > MAX_FILE_BYTES as usize {
            return Err(Error::Invalid("appended file would exceed 256 KiB".into()));
        }
        combined.push_str(content);
        if crate::model_providers::contains_secret_material(&combined) {
            return Err(Error::Invalid(
                "appended text would include secret material".into(),
            ));
        }
    } else {
        // Inspect the open file before truncating, not merely the path.
        file.set_len(0).map_err(|_| failure())?;
    }
    file.write_all(content.as_bytes()).map_err(|_| failure())?;
    Ok(json!({ "path": relative, "bytes": content.len(), "appended": append }))
}

pub fn shell_enabled() -> bool {
    std::env::var(SHELL_ENV).is_ok_and(|value| value == "1")
}

fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let skip = text.chars().count().saturating_sub(MAX_SHELL_OUTPUT);
    text.chars().skip(skip).collect()
}

/// Runs `sh -c` in the session's folder with a cleared environment, CPU and
/// file-size limits, and a hard timeout. What else keeps it apart depends on
/// the session's level (`crate::sandbox`): at `none`, nothing does.
pub async fn shell_run(
    session: &crate::sandbox::Session,
    arguments: &Map<String, Value>,
) -> Result<Value> {
    let root = session.dir.as_path();
    crate::sandbox::admits(session.level)?;
    if !shell_enabled() {
        return Err(Error::Invalid(format!(
            "shell_run is disabled; the operator must start the server with {SHELL_ENV}=1"
        )));
    }
    let command = text_arg(arguments, "command")?;
    if command.len() > 4_000 || command.contains('\0') {
        return Err(Error::Invalid("invalid shell command".into()));
    }
    let timeout_s = arguments
        .get("timeout_s")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 60);
    let (program, line) = crate::sandbox::command_line(session, command, timeout_s);
    let mut child = tokio::process::Command::new(program);
    child
        .args(line)
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .env("HOME", root)
        .env("TMPDIR", "/tmp")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut running = child
        .spawn()
        .map_err(|_| Error::Invalid("shell could not start".into()))?;
    // Read as it is written and keep only the end: a command that prints
    // without stopping (`yes`) fills a small window, not the server's memory.
    let stdout = running
        .stdout
        .take()
        .map(|pipe| TailTask(tokio::spawn(keep_tail(pipe))));
    let stderr = running
        .stderr
        .take()
        .map(|pipe| TailTask(tokio::spawn(keep_tail(pipe))));
    let ended = tokio::time::timeout(Duration::from_secs(timeout_s), running.wait()).await;
    if ended.is_err() {
        let _ = running.kill().await;
    }
    // Collect both streams concurrently. If a descendant holds a pipe open,
    // stop and join its reader instead of detaching it by dropping JoinHandle.
    let grace = Duration::from_secs(2);
    let (stdout, stderr) = tokio::join!(collect_tail(stdout, grace), collect_tail(stderr, grace));
    match ended {
        Ok(Ok(status)) => Ok(json!({
            "exit_code": status.code(),
            "isolation": session.level,
            "stdout": tail(&stdout),
            "stderr": tail(&stderr),
        })),
        Ok(Err(_)) => Err(Error::Invalid("shell command failed to run".into())),
        Err(_) => Err(Error::Invalid(format!(
            "shell command timed out after {timeout_s}s"
        ))),
    }
}

/// The command owns its readers even if the surrounding future is cancelled.
struct TailTask(tokio::task::JoinHandle<Vec<u8>>);

impl Drop for TailTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn collect_tail(task: Option<TailTask>, grace: Duration) -> Vec<u8> {
    let Some(mut task) = task else {
        return Vec::new();
    };
    match tokio::time::timeout(grace, &mut task.0).await {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(_)) => Vec::new(),
        Err(_) => {
            task.0.abort();
            let _ = (&mut task.0).await;
            Vec::new()
        }
    }
}

/// The last bytes a pipe carried, never more than a few times what is shown.
async fn keep_tail(mut pipe: impl tokio::io::AsyncRead + Unpin) -> Vec<u8> {
    use tokio::io::AsyncReadExt;
    const KEEP: usize = MAX_SHELL_OUTPUT * 4;
    let mut kept = Vec::new();
    let mut chunk = vec![0_u8; 16 * 1024];
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => return kept,
            Ok(read) => {
                kept.extend_from_slice(&chunk[..read]);
                if kept.len() > KEEP * 2 {
                    kept.drain(..kept.len() - KEEP);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> PathBuf {
        let unique = format!(
            "reddington-agent-tools-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let root = std::env::temp_dir().join(unique);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root.canonicalize().unwrap()
    }

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn turns_parse_bare_and_fenced_calls_and_fall_back_to_final_text() {
        let tools = enabled(&["fs_read".into(), "unknown_tool".into()]);
        assert_eq!(tools.len(), 1);
        let bare = parse_turn(
            r#"{"tool": "fs_read", "arguments": {"path": "a.txt"}}"#,
            &tools,
        );
        assert_eq!(
            bare,
            Turn::Call {
                tool: "fs_read".into(),
                arguments: args(json!({"path": "a.txt"}))
            }
        );
        let fenced = parse_turn("Sure:\n```json\n{\"tool\": \"fs_read\"}\n```", &tools);
        assert!(matches!(fenced, Turn::Call { arguments, .. } if arguments.is_empty()));
        // A tool the agent is not allowed to use is never executed.
        let denied = r#"{"tool": "shell_run", "arguments": {"command": "id"}}"#;
        assert_eq!(parse_turn(denied, &tools), Turn::Final(denied.into()));
        assert_eq!(
            parse_turn(r#"{"final": "done"}"#, &tools),
            Turn::Final("done".into())
        );
        assert_eq!(
            parse_turn(" plain answer ", &tools),
            Turn::Final("plain answer".into())
        );
    }

    #[test]
    fn permission_modes_gate_tool_effects() {
        let shell = spec("shell_run").unwrap();
        let write = spec("fs_write").unwrap();
        assert!(permits(shell, PermissionMode::FullAccess).is_ok());
        assert!(permits(shell, PermissionMode::Auto).is_err());
        assert!(permits(write, PermissionMode::Auto).is_ok());
        assert!(permits(spec("fs_read").unwrap(), PermissionMode::Plan).is_err());
        let calculator = spec("calculator").unwrap();
        assert!(permits(calculator, PermissionMode::Auto).is_ok());
        assert!(permits(calculator, PermissionMode::Plan).is_err());
        assert!(enabled(&[]).is_empty());
        assert_eq!(enabled(&["calculator".into()])[0].id, "calculator");
    }

    #[test]
    fn file_tools_stay_inside_the_workspace() {
        let root = workspace();
        let written = fs_write(
            &root,
            &args(json!({"path": "notes/a.txt", "content": "hello"})),
        )
        .unwrap();
        assert_eq!(written["bytes"], json!(5));
        fs_write(
            &root,
            &args(json!({"path": "notes/a.txt", "content": " world", "append": true})),
        )
        .unwrap();
        let read = fs_read(&root, &args(json!({"path": "notes/a.txt"}))).unwrap();
        assert_eq!(read["content"], json!("hello world"));
        let listed = fs_list(&root, &args(json!({"path": "notes"}))).unwrap();
        assert_eq!(listed["entries"][0]["name"], json!("a.txt"));

        for escape in ["../outside.txt", "/etc/passwd", "notes/../../x"] {
            assert!(
                fs_read(&root, &args(json!({"path": escape}))).is_err(),
                "{escape}"
            );
            assert!(fs_write(&root, &args(json!({"path": escape, "content": "x"}))).is_err());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", root.join("link")).unwrap();
            assert!(fs_read(&root, &args(json!({"path": "link/hostname"}))).is_err());
            assert!(fs_write(&root, &args(json!({"path": "link/x", "content": "x"}))).is_err());
        }
        let secret = json!({"path": "k.txt", "content": "sk-abcdefghijklmnopqrstuvwxyz123456"});
        assert!(fs_write(&root, &args(secret)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn file_tools_refuse_aliases_to_private_sessions() {
        let root = workspace();
        let private = root.join(crate::sandbox::SESSIONS_DIR);
        std::fs::create_dir_all(private.join("other")).unwrap();
        std::fs::write(private.join("other/note.txt"), "private").unwrap();
        std::os::unix::fs::symlink(&private, root.join("alias")).unwrap();
        std::os::unix::fs::symlink(private.join("other/note.txt"), root.join("note")).unwrap();
        std::os::unix::fs::symlink(root.join("alias"), root.join("alias2")).unwrap();
        for path in ["alias/other/note.txt", "note", "alias2/other/note.txt"] {
            assert!(fs_read(&root, &args(json!({"path": path}))).is_err());
            assert!(fs_write(&root, &args(json!({"path": path, "content": "x"}))).is_err());
        }
        assert!(fs_list(&root, &args(json!({"path": "alias/other"}))).is_err());
        assert!(
            fs_write(
                &root,
                &args(json!({"path": "alias/other/new.txt", "content": "x"}))
            )
            .is_err()
        );
        assert!(!private.join("other/new.txt").exists());
        assert_eq!(
            std::fs::read_to_string(private.join("other/note.txt")).unwrap(),
            "private"
        );
        // Ordinary in-workspace aliases are still supported.
        std::fs::write(root.join("public.txt"), "public").unwrap();
        std::os::unix::fs::symlink(root.join("public.txt"), root.join("public")).unwrap();
        assert_eq!(
            fs_read(&root, &args(json!({"path": "public"}))).unwrap()["content"],
            json!("public")
        );
        let listed = fs_list(&root, &args(json!({}))).unwrap();
        let names: Vec<_> = listed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["public", "public.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn writes_refuse_oversized_append_and_split_credentials() {
        let root = workspace();
        let write = |content: &str, append: bool| {
            args(json!({
                "path": "text.txt", "content": content, "append": append
            }))
        };
        let large = "a".repeat(MAX_FILE_BYTES as usize);
        fs_write(&root, &write(&large, false)).unwrap();
        assert!(fs_write(&root, &write("b", true)).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("text.txt")).unwrap(),
            large
        );
        fs_write(&root, &write("sk-", false)).unwrap();
        assert!(fs_write(&root, &write(&"abcd".repeat(8), true)).is_err());
        assert_eq!(
            std::fs::read_to_string(root.join("text.txt")).unwrap(),
            "sk-"
        );
        fs_write(&root, &write("replaced", false)).unwrap();
        fs_write(&root, &write(" successfully", true)).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("text.txt")).unwrap(),
            "replaced successfully"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn writes_refuse_hard_link_aliases_before_truncation() {
        let root = workspace();
        std::fs::write(root.join("first"), "keep").unwrap();
        std::fs::hard_link(root.join("first"), root.join("second")).unwrap();
        for append in [false, true] {
            assert!(
                fs_write(
                    &root,
                    &args(json!({
                        "path": "second", "content": "bad", "append": append
                    }))
                )
                .is_err()
            );
            assert_eq!(std::fs::read_to_string(root.join("first")).unwrap(), "keep");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bounded_read_rejects_growth_after_the_initial_metadata_check() {
        let mut exact = std::io::Read::take(std::io::repeat(b'a'), MAX_FILE_BYTES);
        assert_eq!(
            read_bounded(&mut exact).unwrap().len() as u64,
            MAX_FILE_BYTES
        );
        assert!(read_bounded(std::io::repeat(b'a')).is_err());
    }

    #[test]
    fn directory_listing_bounds_scanning_and_filters_before_returning() {
        use std::cell::Cell;
        let root = workspace();
        for index in 0..1005 {
            std::fs::write(root.join(format!("entry-{index:04}")), "").unwrap();
        }
        let observed = Cell::new(0);
        let result = fs_list_scoped(&root, &args(json!({})), |_| {
            observed.set(observed.get() + 1);
            true
        })
        .unwrap();
        assert_eq!(observed.get(), 1000);
        assert_eq!(
            result["entries"].as_array().unwrap().len(),
            MAX_LIST_ENTRIES
        );
        assert_eq!(result["truncated"], json!(true));
        let denied = fs_list_scoped(&root, &args(json!({})), |_| false).unwrap();
        assert_eq!(denied["entries"], json!([]));
        assert_eq!(denied["truncated"], json!(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_walk_is_literal_bounded_and_scoped() {
        let root = workspace();
        std::fs::create_dir_all(root.join("match-dir")).unwrap();
        std::fs::create_dir_all(root.join("hidden")).unwrap();
        std::fs::create_dir_all(root.join(crate::sandbox::SESSIONS_DIR)).unwrap();
        for name in [
            "match-dir/match-a.txt",
            "match-b.txt",
            "Match-case.txt",
            "hidden/match-private.txt",
            ".sessions/match-session.txt",
        ] {
            std::fs::write(root.join(name), "not returned").unwrap();
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("match-dir"), root.join("match-alias")).unwrap();
            assert!(
                fs_find_scoped(
                    &root,
                    &args(json!({"path": "match-alias", "query": "match"})),
                    |_| true,
                )
                .is_err()
            );
        }
        let result = fs_find_scoped(&root, &args(json!({"query":"match"})), |entry| {
            !entry.starts_with(root.join("hidden"))
        })
        .unwrap();
        assert_eq!(
            result["matches"],
            json!(["match-b.txt", "match-dir", "match-dir/match-a.txt"])
        );
        assert_eq!(result["truncated"], json!(false));
        for query in ["", "two\nlines", "\0"] {
            assert!(fs_find_scoped(&root, &args(json!({"query":query})), |_| true).is_err());
        }
        assert!(
            fs_find_scoped(
                &root,
                &args(json!({"path": "../", "query": "match"})),
                |_| true
            )
            .is_err()
        );
        let mut deep = root.join("deep");
        for _ in 0..9 {
            deep.push("next");
        }
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("match-too-deep"), "").unwrap();
        let result = fs_find_scoped(
            &root,
            &args(json!({"path": "deep", "query": "match"})),
            |_| true,
        )
        .unwrap();
        assert_eq!(result["matches"], json!([]));
        assert_eq!(result["truncated"], json!(true));
        let crowded = root.join("crowded");
        std::fs::create_dir(&crowded).unwrap();
        for index in 0..1005 {
            std::fs::write(crowded.join(format!("item-{index}")), "").unwrap();
        }
        let result = fs_find_scoped(
            &root,
            &args(json!({"path":"crowded","query":"absent"})),
            |_| true,
        )
        .unwrap();
        assert_eq!(result["matches"], json!([]));
        assert_eq!(result["truncated"], json!(true));
        let result = fs_find_scoped(
            &root,
            &args(json!({"path":"crowded","query":"item"})),
            |_| true,
        )
        .unwrap();
        assert_eq!(result["matches"].as_array().unwrap().len(), 100);
        assert_eq!(result["truncated"], json!(true));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn file_search_returns_bounded_literal_line_numbers() {
        let root = workspace();
        std::fs::write(
            root.join("notes.txt"),
            "other\nmatch [a]\nMatch [a]\nmatch [a]\n",
        )
        .unwrap();
        let input = |query: &str| args(json!({"path": "notes.txt", "query": query}));
        let found = fs_search(&root, &input("match [a]")).unwrap();
        assert_eq!(found["lines"], json!([2, 4]));
        assert_eq!(found["truncated"], json!(false));
        assert_eq!(
            fs_search(&root, &input("absent")).unwrap()["lines"],
            json!([])
        );
        for query in ["", "two\nlines", "\0"] {
            assert!(fs_search(&root, &input(query)).is_err());
        }
        assert!(fs_search(&root, &input(&"a".repeat(257))).is_err());
        std::fs::write(root.join("notes.txt"), "match\n".repeat(101)).unwrap();
        let found = fs_search(&root, &input("match")).unwrap();
        assert_eq!(found["lines"].as_array().unwrap().len(), 100);
        assert_eq!(found["truncated"], json!(true));
        std::fs::write(
            root.join("notes.txt"),
            vec![b'a'; MAX_FILE_BYTES as usize + 1],
        )
        .unwrap();
        assert!(fs_search(&root, &input("a")).is_err());
        std::fs::write(root.join("notes.txt"), [0xff]).unwrap();
        assert!(fs_search(&root, &input("a")).is_err());
        assert!(fs_search(&root, &args(json!({"path": "../outside", "query": "a"}))).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn literal_patch_refuses_ambiguous_matches_without_writing() {
        let root = workspace();
        let path = root.join("notes.txt");
        let patch =
            |old: &str, new: &str| args(json!({"path": "notes.txt", "old": old, "new": new}));
        std::fs::write(&path, "aaa\nunique text\n").unwrap();
        for old in ["aa", "absent", ""] {
            assert!(fs_patch(&root, &patch(old, "changed")).is_err());
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                "aaa\nunique text\n"
            );
        }
        let result = fs_patch(&root, &patch("unique text", "replaced")).unwrap();
        assert_eq!(result["replacements"], json!(1));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "aaa\nreplaced\n");
        assert!(
            fs_patch(
                &root,
                &patch("replaced", &"x".repeat(MAX_FILE_BYTES as usize))
            )
            .is_err()
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "aaa\nreplaced\n");
        #[cfg(unix)]
        {
            std::fs::hard_link(&path, root.join("other")).unwrap();
            assert!(fs_patch(&root, &patch("replaced", "bad")).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "aaa\nreplaced\n");
        }
        assert!(
            fs_patch(
                &root,
                &args(json!({"path": "../outside", "old": "a", "new": "b"}))
            )
            .is_err()
        );
        assert!(!std::fs::read_dir(&root).unwrap().flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".reddington-patch-")
        }));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn transcript_and_preamble_carry_tools_results_and_memories() {
        let tools = enabled(&["memory_write".into()]);
        let text = preamble(&tools, &[("tone".into(), "be brief".into())]);
        assert!(text.contains("memory_write") && text.contains("tone: be brief"));
        let call = Invocation {
            tool: "fs_read".into(),
            arguments: json!({"path": "a"}),
            ok: true,
            result: json!({"content": "x"}),
            duration_ms: 1,
            refused: false,
        };
        let next = transcript("Do it", &[call]);
        assert!(next.starts_with("Do it") && next.contains("[1] fs_read"));
        assert_eq!(transcript("Do it", &[]), "Do it");
        let big = json!("x".repeat(MAX_RESULT_CHARS * 2));
        assert_eq!(clip(&big)["truncated"], json!(true));
    }

    #[tokio::test]
    async fn abandoned_shell_readers_are_stopped() {
        // Holding the writer open reproduces a pipe inherited by a descendant.
        let (reader, mut writer) = tokio::io::duplex(128);
        let task = TailTask(tokio::spawn(keep_tail(reader)));
        use tokio::io::AsyncWriteExt;
        writer.write_all(b"partial").await.unwrap();
        assert!(
            collect_tail(Some(task), Duration::from_millis(20))
                .await
                .is_empty()
        );
        // After collection the read half is actually closed, not detached.
        assert!(writer.write_all(b"further").await.is_err());

        let (reader, mut writer) = tokio::io::duplex(128);
        let task = TailTask(tokio::spawn(keep_tail(reader)));
        let collection = tokio::spawn(collect_tail(Some(task), Duration::from_secs(60)));
        collection.abort();
        let _ = collection.await;
        // Cancellation aborts the inner task as well; allow it to be scheduled.
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if writer.write_all(&[0; 128]).await.is_err() {
                    break;
                }
            }
        })
        .await
        .expect("cancelled collection left its reader alive");

        let (reader, mut writer) = tokio::io::duplex(128);
        let task = TailTask(tokio::spawn(keep_tail(reader)));
        writer.write_all(b"complete").await.unwrap();
        drop(writer);
        assert_eq!(
            collect_tail(Some(task), Duration::from_secs(1)).await,
            b"complete".to_vec()
        );
    }

    #[tokio::test]
    async fn shell_is_refused_without_the_operator_opt_in() {
        if !shell_enabled() {
            let root = workspace();
            let shared = crate::sandbox::Session::shared(&root);
            let refused = shell_run(&shared, &args(json!({"command": "echo hi"}))).await;
            assert!(refused.is_err());
            let _ = std::fs::remove_dir_all(&root);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_that_does_not_exist_is_not_written_through() {
        let outer = std::env::temp_dir().join(format!("reddington-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outer);
        let root = outer.join("workspace");
        std::fs::create_dir_all(root.join(".sessions/other")).unwrap();
        let root = root.canonicalize().unwrap();
        let target = outer.canonicalize().unwrap().join("planted");
        std::os::unix::fs::symlink(&target, root.join("link")).unwrap();
        std::os::unix::fs::symlink(
            outer.canonicalize().unwrap().join("no-dir"),
            root.join("dir"),
        )
        .unwrap();

        let mut arguments = Map::new();
        arguments.insert("path".into(), json!("link"));
        arguments.insert("content".into(), json!("x"));
        assert!(fs_write(&root, &arguments).is_err());
        arguments.insert("path".into(), json!("dir/file.txt"));
        assert!(fs_write(&root, &arguments).is_err());
        assert!(!target.exists() && !outer.join("no-dir").exists());

        // The other sessions' folders are not part of the shared one.
        assert!(resolve_path(&root, ".sessions/other/notes.txt").is_err());
        assert!(resolve_path(&root, "./.sessions").is_err());
        assert!(resolve_path(&root, "notes/.sessions/a.txt").is_ok());
        arguments.insert("path".into(), json!("notes/a.txt"));
        assert!(fs_write(&root, &arguments).is_ok());
        let _ = std::fs::remove_dir_all(&outer);
    }

    #[test]
    fn recursive_content_search_returns_only_bounded_locations() {
        let root = workspace();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join(".sessions")).unwrap();
        std::fs::create_dir_all(root.join("hidden")).unwrap();
        std::fs::write(root.join("a.txt"), "needle private\nother\nneedle").unwrap();
        std::fs::write(root.join("sub/b.txt"), "NEEDLE\nneedle private").unwrap();
        std::fs::write(root.join(".sessions/private.txt"), "needle").unwrap();
        std::fs::write(root.join("hidden/private.txt"), "needle").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("sub"), root.join("alias")).unwrap();
            std::fs::hard_link(root.join("a.txt"), root.join("hard.txt")).unwrap();
            let query = args(json!({"query":"needle"}));
            let linked = fs_grep_scoped(&root, &query, |_| true).unwrap();
            assert!(linked["truncated"].as_bool().unwrap());
            assert!(!linked["matches"].to_string().contains("a.txt"));
            std::fs::remove_file(root.join("hard.txt")).unwrap();
        }
        let found = fs_grep_scoped(&root, &args(json!({"query":"needle"})), |entry| {
            !entry.starts_with(root.join("hidden"))
        })
        .unwrap();
        assert_eq!(
            found["matches"],
            json!([
                {"path":"a.txt","line":1},
                {"path":"a.txt","line":3},
                {"path":"sub/b.txt","line":2}
            ])
        );
        assert_eq!(found["truncated"], false);
        assert!(!found.to_string().contains("private"));
        #[cfg(target_os = "linux")]
        {
            // A symlinked ancestor after the walk must not let the reader
            // consume even a regular file with matching metadata.
            let alias = root.join("alias/b.txt");
            let before = std::fs::metadata(&alias).unwrap();
            let mut remaining = 100;
            assert!(
                search_text_file(&alias, &before, &|_| true, "needle", &mut remaining).is_none()
            );
            assert_eq!(remaining, 100);
        }
        let multiline = args(json!({"query":"a\nb"}));
        assert!(fs_grep_scoped(&root, &multiline, |_| true).is_err());
        std::fs::write(root.join("binary"), [0, 255]).unwrap();
        std::fs::write(root.join("large"), "x".repeat(MAX_FILE_BYTES as usize + 1)).unwrap();
        std::fs::write(root.join("many"), "needle\n".repeat(200)).unwrap();
        let bounded = fs_grep_scoped(&root, &args(json!({"query":"needle"})), |_| true).unwrap();
        assert_eq!(bounded["truncated"], true);
        assert!(bounded["matches"].as_array().unwrap().len() <= 100);
        assert!(bounded["matches"].to_string().len() <= 4002);
        let size = MAX_FILE_BYTES as usize;
        std::fs::create_dir_all(root.join("budget")).unwrap();
        for index in 0..6 {
            std::fs::write(root.join(format!("budget/{index}")), "x".repeat(size)).unwrap();
        }
        let limited = fs_grep_scoped(
            &root,
            &args(json!({"path":"budget","query":"needle"})),
            |_| true,
        )
        .unwrap();
        assert_eq!(limited["truncated"], true);
        assert_eq!(limited["matches"], json!([]));
        let _ = std::fs::remove_dir_all(&root);
    }
}
