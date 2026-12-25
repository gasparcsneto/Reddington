//! Agent tool loop for `agent` nodes: the model asks for a tool, the worker
//! runs it under the node's permission mode, and the result goes back to the
//! model until it gives a final answer. Also serves the Studio views for the
//! tool catalog, agent memory, and skill versions.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::agent_profiles::AgentDispatch;
use reddington::agent_tools::{self, Invocation, ToolSpec, Turn};
use reddington::model::{Error, Node, Payload};
use reddington::permission::PermissionMode;
use serde::Deserialize;
use serde_json::{Map, Value, json};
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
}

/// Resolves the tools an agent step may use and primes the dispatch with the
/// tool protocol and the agent's saved memories. `None` means "no tools".
pub async fn prepare(
    store: Store,
    workflow_id: String,
    node: &Node,
    dispatch: &mut AgentDispatch,
) -> Option<ToolContext> {
    let binding = node.agent.clone()?;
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
        let workspace_id = store
            .workflow_workspace_id(&workflow_id)
            .unwrap_or_else(|_| reddington::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
        let memories = if allowed.iter().any(|tool| tool.starts_with("memory_")) {
            store.agent_memory_context(&workspace_id, &lookup)?
        } else {
            Vec::new()
        };
        Ok((allowed, workspace_id, memories))
    })
    .await
    .ok()?;
    let tools = agent_tools::enabled(&allowed);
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
    })
}

fn text<'a>(arguments: &'a Map<String, Value>, name: &str) -> Result<&'a str, Error> {
    arguments
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid(format!("missing string argument `{name}`")))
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

async fn mcp(
    store: &Store,
    arguments: &Map<String, Value>,
    call_tool: bool,
) -> Result<Value, Error> {
    let connector_id = text(arguments, "connector_id")?.to_owned();
    let connector = stored(store, move |store| store.mcp_connector(&connector_id)).await?;
    let mut call = reddington::workflow_mcp_tool::resolve(
        &connector,
        None,
        &Default::default(),
        &Payload::new(),
    )?;
    if call_tool {
        call.tool = Some(text(arguments, "tool")?.to_owned());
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
    let reply = reddington::workflow_mcp_tool::dispatch(&call)
        .await
        .map_err(|failure| Error::Invalid(format!("{}: {}", failure.kind, failure.message)))?;
    let output = reddington::workflow_mcp_tool::apply_reply(Payload::new(), &call, &reply, true)
        .map_err(|failure| Error::Invalid(format!("tool error: {}", failure.message)))?;
    Ok(Value::Object(output))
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

/// Runs one tool. Errors come back as text the model can react to.
async fn execute(
    store: &Store,
    context: &ToolContext,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<Value, Error> {
    let spec = context
        .tools
        .iter()
        .find(|spec| spec.id == tool)
        .ok_or_else(|| Error::Invalid("tool is not enabled for this agent".into()))?;
    agent_tools::permits(spec, context.mode)?;
    let workspace = context.workspace_id.clone();
    let agent = context.agent_id.clone();
    let author = format!("agent:{}", context.actor);
    let arguments_owned = arguments.clone();
    match tool {
        "fs_list" | "fs_read" | "fs_write" => {
            let tool = tool.to_owned();
            tokio::task::spawn_blocking(move || {
                let root = agent_tools::workspace_root()?;
                match tool.as_str() {
                    "fs_list" => agent_tools::fs_list(&root, &arguments_owned),
                    "fs_read" => agent_tools::fs_read(&root, &arguments_owned),
                    _ => agent_tools::fs_write(&root, &arguments_owned),
                }
            })
            .await
            .map_err(|_| Error::Invalid("file tool failed".into()))?
        }
        "shell_run" => {
            let root = agent_tools::workspace_root()?;
            agent_tools::shell_run(&root, arguments).await
        }
        "web_fetch" => web_fetch(arguments).await,
        "mcp_list" => mcp(store, arguments, false).await,
        "mcp_call" => mcp(store, arguments, true).await,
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

/// Drives the loop from the model's first reply to its final answer.
/// `ask` sends the next transcript to the model and returns its reply.
pub async fn run<F, Fut>(
    store: &Store,
    context: &ToolContext,
    prompt: &str,
    first_reply: String,
    mut ask: F,
) -> (String, Vec<Invocation>)
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Option<String>>,
{
    let mut calls: Vec<Invocation> = Vec::new();
    let mut reply = first_reply;
    loop {
        let (tool, arguments) = match agent_tools::parse_turn(&reply, &context.tools) {
            Turn::Final(answer) => return (answer, calls),
            Turn::Call { tool, arguments } => (tool, arguments),
        };
        if calls.len() as u32 >= context.max_iterations || Instant::now() >= context.deadline {
            let note = "Stopped: the agent reached its tool iteration or time limit before a final answer.";
            return (note.into(), calls);
        }
        let started = Instant::now();
        let remaining = context.deadline.saturating_duration_since(started);
        let outcome = tokio::time::timeout(remaining, execute(store, context, &tool, &arguments))
            .await
            .unwrap_or_else(|_| Err(Error::Invalid("tool timed out".into())));
        let (ok, result) = match outcome {
            Ok(value) => (true, agent_tools::clip(&value)),
            Err(error) => (false, json!({ "error": message(error) })),
        };
        calls.push(Invocation {
            tool,
            arguments: reddington::workflow_nodes::redact_value(&Value::Object(arguments)),
            ok,
            result: reddington::workflow_nodes::redact_value(&result),
            duration_ms: started.elapsed().as_millis() as i64,
        });
        match ask(agent_tools::transcript(prompt, &calls)).await {
            Some(next) => reply = next,
            None => {
                let note = "Stopped: the model stopped answering during the tool loop.";
                return (note.into(), calls);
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
