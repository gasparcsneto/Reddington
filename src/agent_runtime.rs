//! Agent tool loop for `agent` nodes: the model asks for a tool, the worker
//! runs it under the node's permission mode, and the result goes back to the
//! model until it gives a final answer. Also serves the Studio views for the
//! tool catalog, agent memory, and skill versions.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::agent_loop_guard;
use reddington::agent_profiles::AgentDispatch;
use reddington::agent_todo::TodoList;
use reddington::agent_tools::{self, Invocation, ToolSpec, Turn};
use reddington::command_guard;
use reddington::compute;
use reddington::dispatch_receipts::{EffectAdmission, EffectOrigin, reconciliation_reason};
use reddington::model::{Claim, Error, Node, Payload};
use reddington::model_providers::{Locality, ModelProvider, ProviderKind, validate_base_url};
use reddington::permission::PermissionMode;
use reddington::ports::Failure;
use reddington::sandbox::{self, Session};
use reddington::workflow_mcp_tool::{self, McpCall, McpFailure};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Everything one agent step needs to run tools.
pub struct ToolContext {
    pub workspace_id: String,
    pub agent_id: String,
    pub actor: String,
    pub mode: PermissionMode,
    pub tools: Vec<&'static ToolSpec>,
    pub max_iterations: u32,
    pub deadline: Instant,
    /// The run this step belongs to: with the sandbox scope `run`, its file
    /// and shell tools work in that run's own sandbox.
    pub run_id: i64,
    pub sandboxed: bool,
}

fn loopback_search_model(provider: &ModelProvider) -> bool {
    if !provider.enabled
        || provider.locality != Locality::Local
        || provider.api_key_env.is_some()
        || !matches!(
            provider.kind,
            ProviderKind::OpenaiCompatible | ProviderKind::LlamaLocal
        )
    {
        return false;
    }
    let Some(url) = provider.base_url.as_deref() else {
        return false;
    };
    if validate_base_url(url, provider.locality, provider.kind).is_err() {
        return false;
    }
    url.parse::<axum::http::Uri>()
        .ok()
        .and_then(|uri| uri.host().map(str::to_owned))
        .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
        .is_some_and(|ip| ip.is_loopback())
}

/// Resolves the tools an agent step may use and primes the dispatch with the
/// tool protocol and the agent's saved memories. `None` means "no tools".
pub async fn prepare(
    store: Store,
    workflow_id: String,
    run_id: i64,
    node: &Node,
    dispatch: &mut AgentDispatch,
) -> Option<ToolContext> {
    let binding = node.agent.clone()?;
    let shared_search = binding.allowed_tools.as_ref().is_some_and(|tools| {
        tools
            .iter()
            .any(|id| id == agent_tools::SHARED_SESSION_SEARCH)
    }) && loopback_search_model(&dispatch.provider)
        && dispatch.fallback.as_ref().is_none_or(loopback_search_model);
    // The instance can put every agent in a sandbox of its run; a node can ask
    // for one, and cannot opt out of the instance's choice.
    let sandboxed = sandbox::settings().scope == sandbox::Scope::Run
        || binding.sandbox.as_deref() == Some("run");
    let profile_id = dispatch.route.agent_id.clone();
    let agent_id = profile_id.clone().unwrap_or_else(|| node.id.clone());
    let lookup = agent_id.clone();
    let (allowed, workspace_id, memories) = db(store, move |store| {
        let allowed = match binding.allowed_tools {
            Some(tools) => tools,
            None => match profile_id.as_deref() {
                Some(id) => store.agent_profile(id).map(|p| p.allowed_tools)?,
                None => Vec::new(),
            },
        };
        let workspace_id = store.workspace_for_workflow(&workflow_id)?;
        let memories = if allowed.iter().any(|tool| tool.starts_with("memory_")) {
            store.agent_memory_context(&workspace_id, &lookup)?
        } else {
            Vec::new()
        };
        Ok((allowed, workspace_id, memories))
    })
    .await
    .ok()?;
    let mut tools = agent_tools::enabled(&allowed);
    if !shared_search {
        tools.retain(|tool| tool.id != agent_tools::SHARED_SESSION_SEARCH);
    }
    if tools.is_empty() {
        return None;
    }
    let max_iterations = node
        .agent
        .as_ref()
        .and_then(|binding| binding.max_tool_iterations)
        .unwrap_or(agent_tools::DEFAULT_ITERATIONS)
        .clamp(1, agent_tools::MAX_ITERATIONS);
    dispatch.system_prompt = Some(agent_tools::preamble(&tools, &memories));
    let per_turn = dispatch.timeout_ms.clamp(5_000, 120_000) as u64;
    Some(ToolContext {
        workspace_id,
        agent_id,
        actor: dispatch.route.agent_name.clone(),
        mode: dispatch.route.permission_mode,
        tools,
        max_iterations,
        deadline: Instant::now()
            + Duration::from_millis(per_turn.saturating_mul(u64::from(max_iterations) + 1)),
        run_id,
        sandboxed,
    })
}

fn clock_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn joined<T>(result: Result<Result<T, Error>, tokio::task::JoinError>) -> Result<T, Error> {
    result.map_err(|_| Error::Invalid("sandbox task failed".into()))?
}

/// The folder this step's file and shell tools work in: the shared one, or
/// the sandbox of the step's run, created on first use.
///
/// A sandbox comes with its lock held, taken before its row is read: a
/// session is never removed, nor its user id given to another, between the
/// moment a tool call learns its user id and the moment it stops using it.
async fn place(
    store: &Store,
    context: &ToolContext,
) -> Result<(Session, Option<std::fs::File>), Error> {
    let workspace = agent_tools::workspace_root()?;
    if !context.sandboxed {
        return Ok((Session::shared(&workspace), None));
    }
    let key = sandbox::run_key(context.run_id);
    let level = sandbox::offered();
    let (root, locked) = (workspace.clone(), key.clone());
    let guard = joined(tokio::task::spawn_blocking(move || sandbox::lock(&root, &locked)).await)?;
    let (workspace_id, run_id, stored_key) =
        (context.workspace_id.clone(), context.run_id, key.clone());
    let slot = stored(store, move |store| {
        store.open_sandbox(&stored_key, &workspace_id, Some(run_id), level, clock_ms())
    })
    .await?;
    let session = joined(
        tokio::task::spawn_blocking(move || {
            let session = sandbox::prepare(&workspace, &key, level, slot)?;
            // Nothing of the session runs while a tool call holds its lock.
            if !sandbox::stop_processes(&session) {
                return Err(Error::Conflict(
                    "the sandbox is still running a command".into(),
                ));
            }
            Ok(session)
        })
        .await,
    )?;
    Ok((session, Some(guard)))
}

const OVER_ALLOWANCE: &str = "this run's sandbox is over its disk allowance; delete the sandbox in the Studio or raise REDDINGTON_SANDBOX_MAX_MB";

/// Runs a file tool. In a sandbox it holds the session's lock, touches only
/// what the session's user owns, and hands what it wrote to that user.
async fn file_tool(
    store: &Store,
    context: &ToolContext,
    tool: String,
    arguments: Map<String, Value>,
) -> Result<Value, Error> {
    let (session, guard) = place(store, context).await?;
    let sandboxed = guard.is_some();
    let key = session.key.clone();
    let (value, measured) = joined(
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let root = session.dir.as_path();
            if let Some(relative) = arguments.get("path").and_then(Value::as_str)
                && let Ok(target) = agent_tools::resolve_path(root, relative)
            {
                sandbox::owned(&session, &target)?;
            }
            let value = match tool.as_str() {
                "fs_list" => agent_tools::fs_list_scoped(root, &arguments, |entry| {
                    sandbox::owned(&session, entry).is_ok()
                })?,
                "fs_read" => agent_tools::fs_read(root, &arguments)?,
                "fs_search" => agent_tools::fs_search(root, &arguments)?,
                "fs_write" | "fs_patch" => {
                    if sandboxed && sandbox::measure(&session).1 {
                        return Err(Error::Invalid(OVER_ALLOWANCE.into()));
                    }
                    let written = if tool == "fs_patch" {
                        agent_tools::fs_patch(root, &arguments)?
                    } else {
                        agent_tools::fs_write(root, &arguments)?
                    };
                    if let Some(relative) = written.get("path").and_then(Value::as_str) {
                        sandbox::hand_over(&session, &agent_tools::resolve_path(root, relative)?)?;
                    }
                    written
                }
                _ => return Err(Error::Invalid("unknown file tool".into())),
            };
            Ok((value, sandboxed.then(|| sandbox::measure(&session))))
        })
        .await,
    )?;
    if let Some((bytes, over)) = measured {
        let _ = stored(store, move |store| {
            store.measure_sandbox(&key, bytes, over, clock_ms())
        })
        .await;
    }
    Ok(value)
}

/// Runs `shell_run`. In a sandbox it holds the session's lock for the whole
/// command, and leaves nothing of the session running when it returns.
async fn shell_tool(
    store: &Store,
    context: &ToolContext,
    arguments: &Map<String, Value>,
) -> Result<Value, Error> {
    let (session, guard) = place(store, context).await?;
    let Some(guard) = guard else {
        return agent_tools::shell_run(&session, arguments).await;
    };
    sandbox::admits(session.level)?;
    let before = session.clone();
    if joined(tokio::task::spawn_blocking(move || Ok(sandbox::measure(&before).1)).await)? {
        return Err(Error::Invalid(OVER_ALLOWANCE.into()));
    }
    let outcome = agent_tools::shell_run(&session, arguments).await;
    let after = session.clone();
    let (bytes, over) = tokio::task::spawn_blocking(move || {
        // Whatever the command left behind dies before the lock is released.
        sandbox::stop_processes(&after);
        let measured = sandbox::measure(&after);
        drop(guard);
        measured
    })
    .await
    .map_err(|_| Error::Invalid("sandbox task failed".into()))?;
    let key = session.key.clone();
    let _ = stored(store, move |store| {
        store.measure_sandbox(&key, bytes, over, clock_ms())
    })
    .await;
    outcome
}

fn text<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<&'a str, Error> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid(format!("missing string argument `{name}`")))
}

/// Reads (`write` is `None`) or writes a file of the agent's tool workspace,
/// under the same rules as its file tools, for a transfer with a compute host.
fn transfer_target(metadata: &std::fs::Metadata) -> Result<(), Error> {
    if !metadata.is_file() {
        return Err(Error::Invalid(
            "transfer path must name a regular file".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 || metadata.mode() & 0o7000 != 0 {
            return Err(Error::Invalid(
                "transfer refuses multiply linked or special-mode files".into(),
            ));
        }
    }
    Ok(())
}

fn read_transfer(reader: impl std::io::Read, max: usize) -> Result<Vec<u8>, Error> {
    use std::io::Read;
    let mut bytes = Vec::new();
    reader
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| Error::Storage(error.to_string()))?;
    if bytes.len() > max {
        return Err(Error::Invalid(
            "transfer file exceeded the 64 MiB limit".into(),
        ));
    }
    Ok(bytes)
}

async fn local_file(
    store: &Store,
    context: &ToolContext,
    relative: String,
    write: Option<Vec<u8>>,
) -> Result<Vec<u8>, Error> {
    use std::io::Write;
    let (session, guard) = place(store, context).await?;
    let sandboxed = guard.is_some();
    joined(
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let path = agent_tools::resolve_path(&session.dir, &relative)?;
            sandbox::owned(&session, &path)?;
            let Some(bytes) = write else {
                let meta = std::fs::metadata(&path)
                    .map_err(|_| Error::Invalid("file does not exist".into()))?;
                transfer_target(&meta)?;
                if meta.len() > compute::MAX_TRANSFER as u64 {
                    return Err(Error::Invalid("transfer file exceeds 64 MiB".into()));
                }
                let file = std::fs::File::open(&path)
                    .map_err(|error| Error::Storage(error.to_string()))?;
                let opened = file
                    .metadata()
                    .map_err(|error| Error::Storage(error.to_string()))?;
                transfer_target(&opened)?;
                if opened.len() > compute::MAX_TRANSFER as u64 {
                    return Err(Error::Invalid("transfer file exceeds 64 MiB".into()));
                }
                return read_transfer(file, compute::MAX_TRANSFER);
            };
            if bytes.len() > compute::MAX_TRANSFER {
                return Err(Error::Invalid("transfer file exceeds 64 MiB".into()));
            }
            if sandboxed && sandbox::measure(&session).1 {
                return Err(Error::Invalid(OVER_ALLOWANCE.into()));
            }
            match path.metadata() {
                Ok(meta) => transfer_target(&meta)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(Error::Invalid("transfer path cannot be inspected".into())),
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| Error::Storage(error.to_string()))?;
            }
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
                .map_err(|error| Error::Storage(error.to_string()))?;
            transfer_target(
                &file
                    .metadata()
                    .map_err(|error| Error::Storage(error.to_string()))?,
            )?;
            file.set_len(0)
                .map_err(|error| Error::Storage(error.to_string()))?;
            file.write_all(&bytes)
                .map_err(|error| Error::Storage(error.to_string()))?;
            sandbox::hand_over(&session, &path)?;
            Ok(Vec::new())
        })
        .await,
    )
}

/// Runs a compute tool: work on a machine the owner registered, inside the
/// session a person opened on it. No tool here opens a session.
async fn compute_tool(
    store: &Store,
    context: &ToolContext,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, Error> {
    let workspace = context.workspace_id.clone();
    if tool == "compute_hosts" {
        let (hosts, sessions, providers) = stored(store, move |store| {
            Ok((
                store.compute_hosts(&workspace)?,
                store.compute_sessions(&workspace, 50)?,
                store.compute_providers(&workspace, now_ms())?,
            ))
        })
        .await?;
        let listed: Vec<Value> = hosts
            .iter()
            .map(|host| {
                let open = sessions.iter().find(|session| {
                    session.host_id == host.id
                        && matches!(session.status.as_str(), "active" | "requested")
                });
                json!({
                    "id": host.id,
                    "name": host.name,
                    "enabled": host.enabled,
                    // A machine rented by the hour: a person approves its price first.
                    "rented": providers.iter().find(|provider| provider.id == host.id).map(|provider| json!({
                        "hourly_usd": provider.hourly_usd,
                        "max_session_usd": provider.max_session_usd,
                    })),
                    "session": open.map(|session| json!({
                        "status": session.status,
                        "expires_ms": session.expires_ms,
                        "machine": session.info,
                    })),
                })
            })
            .collect();
        return Ok(json!({ "hosts": listed }));
    }
    let host_id = text(arguments, "host")?.to_owned();
    if tool == "compute_request" {
        let reason = arguments
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let minutes = arguments
            .get("minutes")
            .and_then(Value::as_u64)
            .map(|minutes| minutes.clamp(1, 1440) as u32);
        let by = format!("agent:{}", context.agent_id);
        let session = stored(store, move |store| {
            store.request_compute_session(&workspace, &host_id, &by, &reason, minutes, now_ms())
        })
        .await?;
        let note = if session.status == "active" {
            "a session is open: use compute_run"
        } else {
            "waiting for a person to grant it in the Studio; no tool can grant it"
        };
        return Ok(json!({ "session": session.id, "status": session.status, "note": note }));
    }
    let (session, host) = stored(store, move |store| {
        store.use_compute_session(&workspace, &host_id, now_ms())
    })
    .await?;
    let target = compute::target(&host)?;
    let outcome = match tool {
        "compute_run" => {
            let command = text(arguments, "command")?;
            if arguments.get("detach").and_then(Value::as_bool) == Some(true) {
                let job = format!("j{}", now_ms());
                compute::start_job(&target, session.id, &job, command).await
            } else {
                let timeout = arguments
                    .get("timeout_s")
                    .and_then(Value::as_u64)
                    .unwrap_or(30);
                compute::run(&target, session.id, command, timeout).await
            }
        }
        "compute_logs" => {
            let lines = arguments.get("lines").and_then(Value::as_u64).unwrap_or(40);
            compute::job_logs(&target, session.id, text(arguments, "job")?, lines).await
        }
        "compute_push" => {
            let local = text(arguments, "local")?.to_owned();
            let remote = arguments
                .get("remote")
                .and_then(Value::as_str)
                .unwrap_or(&local)
                .to_owned();
            let bytes = local_file(store, context, local, None).await?;
            compute::push(&target, session.id, &remote, bytes).await
        }
        _ => {
            let remote = text(arguments, "remote")?.to_owned();
            let local = arguments
                .get("local")
                .and_then(Value::as_str)
                .unwrap_or(&remote)
                .to_owned();
            let bytes = compute::pull(&target, session.id, &remote, compute::MAX_TRANSFER).await?;
            let size = bytes.len();
            local_file(store, context, local.clone(), Some(bytes)).await?;
            Ok(json!({ "local": local, "bytes": size }))
        }
    };
    // A command that ran for a while is use, not idleness.
    let id = session.id;
    let _ = stored(store, move |store| {
        store.touch_compute_session(id, now_ms())
    })
    .await;
    outcome
}

fn message(error: Error) -> String {
    match error {
        Error::Invalid(text) | Error::Conflict(text) => text,
        Error::NotFound => "not found".into(),
        Error::Capacity => "capacity limit reached".into(),
        Error::Forbidden => "not permitted".into(),
        _ => "tool failed".into(),
    }
}

async fn stored<T, F>(store: &Store, operation: F) -> Result<T, Error>
where
    T: Send + 'static,
    F: FnOnce(&mut reddington::sqlite::SqliteStore) -> reddington::model::Result<T>
        + Send
        + 'static,
{
    db(store.clone(), operation).await.map_err(|error| error.0)
}

async fn prepare_mcp(
    store: &Store,
    connector_id: &str,
    tool: Option<&str>,
    arguments: &Map<String, Value>,
) -> Result<McpCall, Error> {
    let connector_id = connector_id.to_owned();
    let connector = stored(store, move |store| store.mcp_connector(&connector_id)).await?;
    let mut call =
        workflow_mcp_tool::resolve(&connector, None, &Default::default(), &Payload::new())?;
    if let Some(tool) = tool {
        call.tool = Some(tool.to_owned());
        if let Some(Value::Object(inner)) = arguments.get("arguments") {
            if reddington::model_providers::contains_secret_material(
                &Value::Object(inner.clone()).to_string(),
            ) {
                return Err(Error::Invalid(
                    "MCP arguments contain secret material".into(),
                ));
            }
            call.arguments = inner.clone();
        }
    }
    Ok(call)
}

fn mcp_error(failure: McpFailure) -> Error {
    Error::Invalid(format!("{}: {}", failure.kind, failure.message))
}

fn mcp_output(call: &McpCall, reply: &Value) -> Result<Value, Error> {
    workflow_mcp_tool::apply_reply(Payload::new(), call, reply, true)
        .map(Value::Object)
        .map_err(mcp_error)
}

async fn call_mcp_effect(
    store: &Store,
    claim: &Claim,
    context: &ToolContext,
    position: u32,
    arguments: &Map<String, Value>,
) -> Result<Result<Value, Error>, LoopStop> {
    let (connector, tool) = match text(arguments, "connector_id")
        .and_then(|connector| Ok((connector, text(arguments, "tool")?)))
    {
        Ok(target) => target,
        Err(error) => return Ok(Err(error)),
    };
    let call = match prepare_mcp(store, connector, Some(tool), arguments).await {
        Ok(call) => call,
        Err(error) => return Ok(Err(error)),
    };
    if let Err(error) = workflow_mcp_tool::check_transport(&call) {
        return Ok(Err(mcp_error(error)));
    }
    if Instant::now() >= context.deadline {
        return Err(LoopStop::stopped(
            "agent reached its time limit before MCP dispatch",
        ));
    }
    let connector = connector.to_owned();
    let tool = tool.to_owned();
    let held = claim.clone();
    let workspace = context.workspace_id.clone();
    let agent = context.agent_id.clone();
    let operation = match stored(store, move |store| {
        store.begin_dispatch(
            &held,
            EffectOrigin::Agent {
                workspace: &workspace,
                agent: &agent,
                position,
                connector: &connector,
                tool: &tool,
            },
            now_ms(),
        )
    })
    .await
    {
        Ok(EffectAdmission::Dispatch(id)) => id,
        Ok(EffectAdmission::Reconcile(id)) => {
            return Err(LoopStop::stopped(&reconciliation_reason(&id)));
        }
        Err(_) => {
            return Err(LoopStop::stopped(
                "MCP effect admission could not be recorded",
            ));
        }
    };
    let remaining = context.deadline.saturating_duration_since(Instant::now());
    let reply = tokio::time::timeout(remaining, workflow_mcp_tool::dispatch(&call)).await;
    let received = matches!(&reply, Ok(Ok(_)));
    let reason = reconciliation_reason(&operation);
    let held = claim.clone();
    let pending = stored(store, move |store| {
        store.settle_mcp_effect(&held, &operation, received, now_ms())?;
        if received {
            // Retain a late acknowledgment for the operator. Only a worker
            // that still holds the lease can continue the tool loop.
            store.dispatch_to_reconcile(&held, now_ms())
        } else {
            Ok(None)
        }
    })
    .await
    .map_err(|_| LoopStop::stopped(&reason))?;
    if let Some(id) = pending {
        return Err(LoopStop::stopped(&reconciliation_reason(&id)));
    }
    match reply {
        Ok(Ok(reply)) => Ok(mcp_output(&call, &reply)),
        // A tool may have completed before its response was lost. End this
        // step before asking the model again or publishing a final answer.
        _ => Err(LoopStop::stopped(&reason)),
    }
}

async fn web_fetch(arguments: &Map<String, Value>) -> Result<Value, Error> {
    let binding: reddington::workflow_web_extract::WebExtractBinding =
        serde_json::from_value(json!({
            "url": text(arguments, "url")?,
            "mode": arguments.get("mode").and_then(Value::as_str).unwrap_or("markdown"),
            "max_chars": 8_000,
            "timeout_s": 12,
        }))
        .map_err(|_| Error::Invalid("invalid web_fetch arguments".into()))?;
    let prepared = reddington::workflow_web_extract::resolve_binding(
        &binding,
        &Default::default(),
        &Payload::new(),
    )?;
    let extracted = reddington::workflow_web_extract::dispatch(&prepared)
        .await
        .map_err(|_| Error::Invalid("the page could not be fetched".into()))?;
    Ok(reddington::workflow_nodes::redact_value(&extracted))
}

/// Whether this agent may make this call at all, decided before anything runs.
fn admit(context: &ToolContext, tool: &str, arguments: &Map<String, Value>) -> Result<(), Error> {
    let spec = context
        .tools
        .iter()
        .find(|spec| spec.id == tool)
        .ok_or_else(|| Error::Invalid("tool is not enabled for this agent".into()))?;
    agent_tools::permits(spec, context.mode)?;
    // The two tools that take a command, here or on a compute host.
    if spec.effect == agent_tools::Effect::Exec
        && let Some(command) = arguments.get("command").and_then(Value::as_str)
    {
        command_guard::admit(command)?;
    }
    Ok(())
}

/// Runs one tool. Errors come back as text the model can react to.
async fn execute(
    store: &Store,
    context: &ToolContext,
    tool: &str,
    arguments: &Map<String, Value>,
    todo: &mut TodoList,
) -> Result<Value, Error> {
    admit(context, tool, arguments)?;
    let workspace = context.workspace_id.clone();
    let agent = context.agent_id.clone();
    let author = format!("agent:{}", context.actor);
    let arguments_owned = arguments.clone();
    match tool {
        "calculator" => reddington::agent_calculator::calculate(arguments),
        "todo_list" if arguments.is_empty() => Ok(todo.read()),
        "todo_list" => Err(Error::Invalid("todo_list does not accept arguments".into())),
        "todo_write" => todo.replace(arguments),
        "fs_list" | "fs_read" | "fs_search" | "fs_write" | "fs_patch" => {
            file_tool(store, context, tool.to_owned(), arguments_owned).await
        }
        "shell_run" => shell_tool(store, context, arguments).await,
        "compute_hosts" | "compute_request" | "compute_run" | "compute_logs" | "compute_push"
        | "compute_pull" => compute_tool(store, context, tool, arguments).await,
        "web_fetch" => web_fetch(arguments).await,
        "mcp_list" => {
            let call =
                prepare_mcp(store, text(arguments, "connector_id")?, None, arguments).await?;
            let reply = workflow_mcp_tool::dispatch(&call)
                .await
                .map_err(mcp_error)?;
            mcp_output(&call, &reply)
        }
        "session_search" | "session_message_search" | agent_tools::SHARED_SESSION_SEARCH => {
            let shared = tool == agent_tools::SHARED_SESSION_SEARCH;
            let messages = tool != "session_search";
            if arguments
                .keys()
                .any(|key| !matches!(key.as_str(), "query" | "limit"))
            {
                return Err(Error::Invalid(
                    "session search accepts only query and limit".into(),
                ));
            }
            let query = text(arguments, "query")?.to_owned();
            let limit = match arguments.get("limit") {
                None => {
                    if messages {
                        3
                    } else {
                        5
                    }
                }
                Some(value) => value
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| {
                        Error::Invalid("session search limit must be an integer".into())
                    })?,
            };
            let run_id = context.run_id;
            stored(store, move |store| {
                if shared {
                    store.search_shared_chat_messages(run_id, &query, limit)
                } else if messages {
                    store.search_chat_messages(run_id, &query, limit)
                } else {
                    store.search_linked_chat_titles(run_id, &query, limit)
                }
            })
            .await
        }
        "memory_read" => {
            let key = text(arguments, "key")?.to_owned();
            let found = stored(store, move |store| {
                store.agent_memory_read(&workspace, &agent, &key)
            })
            .await?;
            Ok(match found {
                Some(memory) => json!({ "key": memory.key, "value": memory.value }),
                None => json!({ "found": false }),
            })
        }
        "memory_search" => {
            let query = arguments
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let limit = arguments.get("limit").and_then(Value::as_u64).unwrap_or(5) as u32;
            let found = stored(store, move |store| {
                store.agent_memory_search(&workspace, Some(&agent), Some(&query), limit.min(20))
            })
            .await?;
            Ok(json!({ "memories": found
                .into_iter()
                .map(|memory| json!({ "key": memory.key, "value": memory.value }))
                .collect::<Vec<_>>() }))
        }
        "memory_write" => {
            let key = text(arguments, "key")?.to_owned();
            let value = text(arguments, "value")?.to_owned();
            let saved = stored(store, move |store| {
                store.agent_memory_write(&workspace, &agent, &key, &value, now_ms())
            })
            .await?;
            Ok(json!({ "saved": saved.key }))
        }
        "memory_delete" => {
            let key = text(arguments, "key")?.to_owned();
            let deleted = stored(store, move |store| {
                store.agent_memory_delete(&workspace, &agent, &key)
            })
            .await?;
            Ok(json!({ "deleted": deleted }))
        }
        "skill_list" => {
            let query = reddington::skill_registry::SkillQuery {
                q: arguments
                    .get("query")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                enabled: None,
            };
            let skills = stored(store, move |store| store.list_studio_skills(&query)).await?;
            Ok(json!({ "skills": skills
                .into_iter()
                .take(50)
                .map(|skill| json!({ "id": skill.id, "name": skill.name, "description": skill.description }))
                .collect::<Vec<_>>() }))
        }
        "skill_read" => {
            let id = text(arguments, "id")?.to_owned();
            stored(store, move |store| {
                let skill = store.studio_skill(&id)?;
                let versions = store.list_skill_versions(&id)?;
                Ok(json!({
                    "id": skill.id, "name": skill.name, "description": skill.description,
                    "prompt_template": skill.prompt_template,
                    "versions": versions.iter().map(|v| json!({
                        "version": v.version, "author": v.author, "note": v.note })).collect::<Vec<_>>(),
                }))
            })
            .await
        }
        "skill_create" | "skill_update" => {
            let create = tool == "skill_create";
            stored(store, move |store| {
                store.agent_skill_save(&arguments_owned, create, &author, now_ms())
            })
            .await
        }
        "skill_rollback" => {
            let id = text(arguments, "id")?.to_owned();
            let version = arguments
                .get("version")
                .and_then(Value::as_i64)
                .ok_or_else(|| Error::Invalid("missing integer argument `version`".into()))?;
            stored(store, move |store| {
                let (skill, recorded) = store.rollback_skill(&id, version, &author, now_ms())?;
                Ok(json!({ "id": skill.id, "restored": version, "version": recorded.version }))
            })
            .await
        }
        _ => Err(Error::Invalid("tool is not enabled for this agent".into())),
    }
}

pub struct LoopStop {
    pub cause: Failure,
    pub reason: String,
}

impl LoopStop {
    fn stopped(reason: &str) -> Self {
        Self {
            cause: Failure::Stopped,
            reason: reason.into(),
        }
    }

    fn model_failure(cause: Failure) -> Self {
        let reason = format!("agent model failed during the tool loop ({})", cause.code());
        // A retry could repeat a tool's external side effect. The run's own
        // budget refusal must still retain its stronger terminal semantics.
        Self {
            cause: if matches!(cause, Failure::LimitExceeded(_)) {
                cause
            } else {
                Failure::Stopped
            },
            reason,
        }
    }
}

/// Drives the loop from the model's first reply to its final answer.
/// `ask` sends the next transcript to the model and returns its reply.
pub async fn run<F, Fut>(
    store: &Store,
    claim: &Claim,
    context: &ToolContext,
    prompt: &str,
    first_reply: String,
    mut ask: F,
) -> (Result<String, LoopStop>, Vec<Invocation>)
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<String, Failure>>,
{
    let mut calls: Vec<Invocation> = Vec::new();
    let mut todo = TodoList::default();
    let mut reply = first_reply;
    let mut effect_context_reduced = false;
    let uses_mcp = context.tools.iter().any(|spec| spec.id == "mcp_call");
    loop {
        let (tool, arguments) = match agent_tools::parse_turn(&reply, &context.tools) {
            Turn::Final(answer) if answer.trim().is_empty() => {
                return (
                    Err(LoopStop::stopped("agent returned an empty final answer")),
                    calls,
                );
            }
            Turn::Final(answer) => return (Ok(answer), calls),
            Turn::Call { tool, arguments } => (tool, arguments),
        };
        if calls.len() as u32 >= context.max_iterations || Instant::now() >= context.deadline {
            return (
                Err(LoopStop::stopped(
                    "agent reached its tool iteration or time limit before a final answer",
                )),
                calls,
            );
        }
        let started = Instant::now();
        let remaining = context.deadline.saturating_duration_since(started);
        let refused = admit(context, &tool, &arguments).is_err();
        let effectful = !refused && agent_tools::is_effectful(&tool);
        if effect_context_reduced && effectful {
            const RECONCILE: &str = "an operator must reconcile compacted effect receipts before another write or execution";
            calls.push(Invocation {
                tool,
                arguments: reddington::workflow_nodes::redact_value(&Value::Object(arguments)),
                ok: false,
                result: json!({ "error": RECONCILE }),
                duration_ms: started.elapsed().as_millis() as i64,
                refused: true,
            });
            return (Err(LoopStop::stopped(RECONCILE)), calls);
        }
        if uses_mcp && effectful && tool != "mcp_call" {
            let held = claim.clone();
            let pending = stored(store, move |store| {
                store.dispatch_to_reconcile(&held, now_ms())
            })
            .await;
            match pending {
                Ok(None) => {}
                Ok(Some(id)) => {
                    return (Err(LoopStop::stopped(&reconciliation_reason(&id))), calls);
                }
                Err(_) => {
                    return (
                        Err(LoopStop::stopped(
                            "agent effect authorization is no longer current",
                        )),
                        calls,
                    );
                }
            }
        }
        let outcome = if tool == "mcp_call" && !refused {
            let position = calls.len() as u32 + 1;
            match call_mcp_effect(store, claim, context, position, &arguments).await {
                Ok(outcome) => outcome,
                Err(stop) => return (Err(stop), calls),
            }
        } else {
            tokio::time::timeout(
                remaining.min(context.deadline.saturating_duration_since(Instant::now())),
                execute(store, context, &tool, &arguments, &mut todo),
            )
            .await
            .unwrap_or_else(|_| Err(Error::Invalid("tool timed out".into())))
        };
        let (ok, result) = match outcome {
            Ok(value) => (
                true,
                agent_tools::clip(&reddington::workflow_nodes::redact_value(&value)),
            ),
            Err(error) => (false, json!({ "error": message(error) })),
        };
        calls.push(Invocation {
            tool,
            arguments: reddington::workflow_nodes::redact_value(&Value::Object(arguments)),
            ok,
            result: reddington::workflow_nodes::redact_value(&result),
            duration_ms: started.elapsed().as_millis() as i64,
            refused,
        });
        if agent_loop_guard::spent(&calls) {
            return (
                Err(LoopStop::stopped(
                    "agent repeated the same tool calls and got nothing new from them",
                )),
                calls,
            );
        }
        let remaining = context.deadline.saturating_duration_since(Instant::now());
        let transcript = agent_tools::tool_transcript(prompt, &calls);
        effect_context_reduced |= transcript.effects_compacted;
        match tokio::time::timeout(remaining, ask(transcript.prompt)).await {
            Ok(Ok(next)) => reply = next,
            Ok(Err(cause)) => return (Err(LoopStop::model_failure(cause)), calls),
            Err(_) => {
                return (
                    Err(LoopStop::stopped(
                        "agent reached its time limit before a final answer",
                    )),
                    calls,
                );
            }
        }
    }
}

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/agent-tools", get(catalog))
        .route("/api/agent-memory", get(list_memory).delete(delete_memory))
        .route("/api/studio-skills/{id}/versions", get(versions))
        .route("/api/studio-skills/{id}/rollback", post(rollback))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
    if (identity.is_some() && !access.authenticated_operator()) || !access.operator() {
        return Err(Error::Forbidden);
    }
    Ok(access.actor().to_owned())
}

fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    raw?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name && !value.is_empty()).then(|| value.replace('+', " "))
    })
}

async fn catalog(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    Ok(Json(json!({
        "tools": agent_tools::NATIVE_TOOLS,
        "workspace_configured": agent_tools::workspace_root().is_ok(),
        "shell_enabled": agent_tools::shell_enabled(),
        "sandbox": sandbox::snapshot(),
        "mcp_stdio_enabled": reddington::workflow_mcp_tool::stdio_enabled(),
        "default_iterations": agent_tools::DEFAULT_ITERATIONS,
        "max_iterations": agent_tools::MAX_ITERATIONS,
    })))
}

async fn list_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace = query_value(query.as_deref(), "workspace_id")
        .unwrap_or_else(|| reddington::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
    let agent = query_value(query.as_deref(), "agent_id");
    let search = query_value(query.as_deref(), "q");
    let memories = db(store, move |store| {
        store.agent_memory_search(&workspace, agent.as_deref(), search.as_deref(), 200)
    })
    .await?;
    Ok(Json(json!({ "memories": memories })))
}

async fn delete_memory(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let missing = || Error::Invalid("workspace_id, agent_id and key are required".into());
    let workspace = query_value(query.as_deref(), "workspace_id").ok_or_else(missing)?;
    let agent = query_value(query.as_deref(), "agent_id").ok_or_else(missing)?;
    let key = query_value(query.as_deref(), "key").ok_or_else(missing)?;
    let deleted = db(store, move |store| {
        store.agent_memory_delete(&workspace, &agent, &key)
    })
    .await?;
    Ok(Json(json!({ "deleted": deleted })))
}

async fn versions(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let versions = db(store, move |store| {
        store.studio_skill(&id)?;
        store.list_skill_versions(&id)
    })
    .await?;
    Ok(Json(json!({ "versions": versions })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rollback {
    version: i64,
}

async fn rollback(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<Rollback>,
) -> ApiResult<Json<Value>> {
    let actor = operator(&access, &identity)?;
    let (skill, version) = db(store, move |store| {
        store.rollback_skill(&id, request.version, &actor, now_ms())
    })
    .await?;
    Ok(Json(json!({ "skill": skill, "version": version })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_read_stops_at_the_actual_byte_limit() {
        let four = std::io::Cursor::new(vec![1, 2, 3, 4]);
        assert_eq!(super::read_transfer(four, 4).unwrap(), vec![1, 2, 3, 4]);
        assert!(super::read_transfer(std::io::repeat(7), 4).is_err());
    }

    #[test]
    fn incomplete_tool_loop_is_never_an_ordinary_retry() {
        let refused = LoopStop::model_failure(Failure::Transient);
        assert_eq!(refused.cause.code(), "stopped");
        assert!(!refused.cause.retryable());
        assert!(refused.reason.contains("transient"));
        let budget = LoopStop::model_failure(Failure::LimitExceeded(
            reddington::run_limits::LimitKind::Tokens,
        ));
        assert_eq!(budget.cause.code(), "run_limit_tokens");
    }
}
