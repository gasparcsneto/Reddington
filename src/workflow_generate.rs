//! Natural-language workflow generation: provider JSON synthesis with a deterministic PT/EN planner.
use crate::model::{Error, Position, Result, Workflow, valid_id, valid_text};
use crate::model_providers::{Classification, ModelProvider, contains_secret_material};
use crate::workflow_compare::CompareCandidate;
use crate::workflow_model::DispatchRequest;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PROMPT: usize = 4_096;
const LAYOUT_X: i32 = 230;
const LAYOUT_Y: i32 = 140;
const LAYOUT_ORIGIN_X: i32 = 40;
const LAYOUT_ORIGIN_Y: i32 = 48;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerateMode {
    #[default]
    Replace,
    Patch,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenerateRequest {
    pub workspace_id: String,
    pub prompt: String,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub current_graph: Option<Value>,
    #[serde(default)]
    pub mode: GenerateMode,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeSummary {
    pub id: String,
    pub kind: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GenerateResponse {
    pub workflow: Workflow,
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub nodes: Vec<crate::model::Node>,
    pub edges: Vec<crate::model::Edge>,
    pub summary: String,
    pub source: String,
    pub node_summary: Vec<NodeSummary>,
}

#[derive(Clone, Debug, Default)]
struct Intents {
    knowledge: bool,
    http: bool,
    transform: bool,
    switch: bool,
    condition: bool,
    llm: bool,
    agent: bool,
    compare: bool,
    crew: bool,
    router: bool,
    human_input: bool,
    code: bool,
    loop_items: bool,
    guardrail: bool,
    media: bool,
    notify: bool,
    cache: bool,
    web_extract: bool,
    data_table: bool,
    memory: bool,
    checkpoint: bool,
    webhook_trigger: bool,
    schedule_trigger: bool,
}

impl GenerateRequest {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.workspace_id) {
            return Err(Error::Invalid("invalid workspace id".into()));
        }
        if !valid_text(&self.prompt, MAX_PROMPT, true) {
            return Err(Error::Invalid(
                "prompt must contain 1 to 4096 characters".into(),
            ));
        }
        if contains_secret_material(&self.prompt) {
            return Err(Error::Invalid(
                "prompt cannot include raw secret material".into(),
            ));
        }
        if let Some(provider_id) = &self.provider_id
            && !valid_id(provider_id)
        {
            return Err(Error::Invalid("invalid provider id".into()));
        }
        Ok(())
    }
}

pub fn planner_response(
    request: &GenerateRequest,
    providers: &[ModelProvider],
) -> Result<GenerateResponse> {
    request.validate()?;
    let mut workflow = plan_workflow(&request.prompt, providers)?;
    apply_identity(&mut workflow, request)?;
    if request.mode == GenerateMode::Patch {
        workflow = patch_graph(request.current_graph.as_ref(), workflow)?;
    } else if let Some(current) = request.current_graph.as_ref() {
        preserve_current_identity(&mut workflow, current);
    }
    layout_workflow(&mut workflow);
    workflow.schema_version = generated_schema(&workflow);
    workflow.validate_manual()?;
    let schema_version = workflow.schema_version;
    Ok(response_from(
        workflow,
        planner_summary(&request.prompt, schema_version),
        "planner",
    ))
}

pub fn provider_prompt(user_prompt: &str, providers: &[ModelProvider]) -> String {
    let catalog = providers
        .iter()
        .filter(|provider| provider.enabled)
        .map(|provider| {
            format!(
                "{} ({:?}, {:?})",
                provider.id, provider.classification, provider.locality
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "You generate Reddington schema-18, schema-19, or schema-20 N8N-style workflow graphs as JSON only.\n\
         Return a single JSON object with keys schema_version, id, name, permission_mode, nodes, edges.\n\
         schema_version must be 18, 19 when a code node or sticky annotations are present, 20 when a loop node or output_schema is present, 21 when a guardrail node is present, 22 when a media node is present, 23 when a notify node is present, 24 when a cache node is present, 25 when a web_extract node is present, 26 when a data_table node or canvas groups are present, 27 when a transform node uses a list operation (sort, limit, dedupe, summarize, split_out), 28 when it uses a date, hash, encode, uuid, merge_lists or compare_lists operation, or 29 when it uses a stop_error or respond operation or a webhook trigger has a response_mode. Node kinds: trigger, knowledge, http, transform, switch, condition, llm, agent, compare, crew, router, human_input, code, loop, guardrail, media, notify, cache, web_extract, data_table, memory, checkpoint, set.\n
         Every node needs a unique id, kind, and position {{x,y}}. Edges need from, from_port, to, to_port.\n\
         Bind llm/compare nodes to registered providers when present: {catalog}.\n\
         Never include secrets, API keys, or Authorization headers.\n\
         User request:\n{user_prompt}"
    )
}

pub fn dispatch_request(provider: &ModelProvider, prompt: &str) -> DispatchRequest {
    DispatchRequest {
        system_prompt: None,
        provider: provider.clone(),
        model_id: provider.model_id.clone(),
        prompt: prompt.to_owned(),
        skill_markdown: None,
        images: Vec::new(),
    }
}

pub fn provider_reachable(provider: &ModelProvider) -> bool {
    provider.enabled
        && provider.kind != crate::model_providers::ProviderKind::Acp
        && (!provider.secret_required || provider.secret_configured)
}

pub fn normalize_provider_graph(
    reply: &str,
    request: &GenerateRequest,
    providers: &[ModelProvider],
) -> Result<GenerateResponse> {
    let value =
        extract_json(reply).ok_or_else(|| Error::Invalid("provider reply was not JSON".into()))?;
    let mut workflow = workflow_from_value(value)?;
    bind_providers(&mut workflow, providers);
    apply_identity(&mut workflow, request)?;
    if request.mode == GenerateMode::Patch {
        workflow = patch_graph(request.current_graph.as_ref(), workflow)?;
    } else if let Some(current) = request.current_graph.as_ref() {
        preserve_current_identity(&mut workflow, current);
    }
    layout_workflow(&mut workflow);
    workflow.schema_version = generated_schema(&workflow);
    workflow.validate_manual()?;
    Ok(response_from(
        workflow,
        format!(
            "Generated from provider for: {}",
            truncate(&request.prompt, 120)
        ),
        "provider",
    ))
}

pub fn layout_workflow(workflow: &mut Workflow) {
    let incoming: BTreeMap<_, _> = workflow
        .nodes
        .iter()
        .map(|node| (node.id.clone(), 0usize))
        .collect();
    let mut incoming = incoming;
    let mut children: BTreeMap<String, Vec<String>> = workflow
        .nodes
        .iter()
        .map(|node| (node.id.clone(), Vec::new()))
        .collect();
    for edge in &workflow.edges {
        *incoming.entry(edge.to.clone()).or_insert(0) += 1;
        children
            .entry(edge.from.clone())
            .or_default()
            .push(edge.to.clone());
    }
    let mut rank: BTreeMap<String, i32> = BTreeMap::new();
    let mut queue: Vec<String> = workflow
        .nodes
        .iter()
        .filter(|node| incoming.get(&node.id).copied().unwrap_or(0) == 0)
        .map(|node| node.id.clone())
        .collect();
    for id in &queue {
        rank.insert(id.clone(), 0);
    }
    let mut index = 0;
    while index < queue.len() {
        let id = queue[index].clone();
        index += 1;
        for child in children.get(&id).cloned().unwrap_or_default() {
            let next = rank.get(&id).copied().unwrap_or(0) + 1;
            rank.entry(child.clone())
                .and_modify(|value| *value = (*value).max(next))
                .or_insert(next);
            if let Some(count) = incoming.get_mut(&child) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    queue.push(child);
                }
            }
        }
    }
    let mut columns: BTreeMap<i32, Vec<String>> = BTreeMap::new();
    for node in &workflow.nodes {
        columns
            .entry(rank.get(&node.id).copied().unwrap_or(0))
            .or_default()
            .push(node.id.clone());
    }
    let mut positions = BTreeMap::new();
    for (column, ids) in columns {
        for (row, id) in ids.into_iter().enumerate() {
            positions.insert(
                id,
                Position {
                    x: LAYOUT_ORIGIN_X + column * LAYOUT_X,
                    y: LAYOUT_ORIGIN_Y + (row as i32) * LAYOUT_Y,
                },
            );
        }
    }
    for node in &mut workflow.nodes {
        if let Some(position) = positions.get(&node.id) {
            node.position = Some(position.clone());
        }
    }
}

fn plan_workflow(prompt: &str, providers: &[ModelProvider]) -> Result<Workflow> {
    let intents = detect_intents(prompt);
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    nodes.push(json!({
        "id": "start",
        "kind": "trigger",
        "trigger": { "trigger_type": "manual" }
    }));
    let mut previous = "start".to_string();
    let mut previous_port = "main".to_string();

    let mut chain: Vec<Value> = Vec::new();
    if intents.knowledge {
        chain.push(json!({
            "id": "retrieve",
            "kind": "knowledge",
            "knowledge": {
                "operation": "search",
                "query": "{{input.prompt}}",
                "top_k": 5
            }
        }));
    }
    if intents.http {
        chain.push(json!({
            "id": "fetch",
            "kind": "http",
            "http": {
                "method": "GET",
                "url": "https://example.com/api",
                "timeout_ms": 10000
            }
        }));
    }
    if intents.transform
        || (chain.is_empty()
            && !intents.llm
            && !intents.agent
            && !intents.compare
            && !intents.crew
            && !intents.router
            && !intents.human_input
            && !intents.code
            && !intents.loop_items
            && !intents.guardrail
            && !intents.media
            && !intents.notify
            && !intents.cache
            && !intents.web_extract
            && !intents.data_table)
    {
        chain.push(json!({
            "id": "shape",
            "kind": "transform",
            "transform": {
                "operation": "template",
                "template": "Generated {{input.source}}",
                "output_field": "transformed"
            }
        }));
    }
    if intents.code {
        chain.push(code_node());
    }
    if intents.loop_items {
        chain.push(json!({
            "id": "seed",
            "kind": "set",
            "fields": {
                "items": [
                    {"id": "a1", "text": "Invoice 104 is overdue"},
                    {"id": "b2", "text": "Customer asked for a refund"}
                ]
            }
        }));
        chain.push(loop_node());
    }
    if intents.media {
        chain.push(media_node());
    }
    if intents.guardrail {
        chain.push(guardrail_node());
    }
    if intents.router {
        chain.push(router_node(providers, prompt));
    } else if intents.crew {
        chain.push(crew_node(providers, &request_prompt_mode(&intents, prompt)));
    } else if intents.compare {
        chain.push(compare_node(providers));
    } else if intents.agent {
        chain.push(agent_node(providers));
    } else if intents.llm {
        chain.push(llm_node(providers));
    }
    if intents.human_input {
        if !intents.llm && !intents.agent && !intents.compare && !intents.crew && !intents.router {
            chain.push(llm_node(providers));
        }
        chain.push(human_input_node());
    }
    if intents.memory && !intents.switch && !intents.condition {
        chain.push(memory_node());
    }
    if intents.checkpoint && !intents.switch && !intents.condition {
        chain.push(checkpoint_node());
    }
    if intents.web_extract {
        chain.push(web_extract_node());
    }
    if intents.data_table {
        chain.push(data_table_node());
    }
    if intents.cache {
        chain.push(cache_node());
    }
    if intents.notify {
        chain.push(notify_node());
    }

    for node in chain {
        let id = node["id"].as_str().unwrap_or("node").to_string();
        edges.push(json!({
            "from": previous,
            "from_port": previous_port,
            "to": id,
            "to_port": "main"
        }));
        previous = id;
        previous_port = "main".into();
        nodes.push(node);
    }

    if intents.switch {
        nodes.push(json!({
            "id": "route",
            "kind": "switch",
            "switch": {
                "rules": [{
                    "branch": "match",
                    "path": ["prompt"],
                    "op": "exists"
                }],
                "default_branch": "fallback"
            }
        }));
        edges.push(json!({
            "from": previous,
            "from_port": previous_port,
            "to": "route",
            "to_port": "main"
        }));
        let match_tail = if intents.memory {
            memory_node_with_id("remember")
        } else if intents.checkpoint {
            checkpoint_node_with_id("checkpoint")
        } else {
            json!({"id": "matched", "kind": "set", "fields": {"route": "match"}})
        };
        let fallback_tail =
            json!({"id": "fallback", "kind": "set", "fields": {"route": "fallback"}});
        let match_id = match_tail["id"].as_str().unwrap_or("matched").to_string();
        nodes.push(match_tail);
        nodes.push(fallback_tail);
        edges.push(json!({
            "from": "route",
            "from_port": "match",
            "to": match_id,
            "to_port": "main"
        }));
        edges.push(json!({
            "from": "route",
            "from_port": "fallback",
            "to": "fallback",
            "to_port": "main"
        }));
        if intents.checkpoint && intents.memory {
            nodes.push(checkpoint_node());
            edges.push(json!({
                "from": "remember",
                "from_port": "main",
                "to": "checkpoint",
                "to_port": "main"
            }));
        }
    } else if intents.condition {
        nodes.push(json!({
            "id": "decide",
            "kind": "condition",
            "predicate": { "op": "exists", "path": ["prompt"] }
        }));
        edges.push(json!({
            "from": previous,
            "from_port": previous_port,
            "to": "decide",
            "to_port": "main"
        }));
        let yes = if intents.memory {
            memory_node_with_id("remember")
        } else {
            json!({"id": "accepted", "kind": "set", "fields": {"branch": "true"}})
        };
        let yes_id = yes["id"].as_str().unwrap_or("accepted").to_string();
        nodes.push(yes);
        nodes.push(json!({"id": "rejected", "kind": "set", "fields": {"branch": "false"}}));
        edges.push(json!({
            "from": "decide",
            "from_port": "true",
            "to": yes_id,
            "to_port": "main"
        }));
        edges.push(json!({
            "from": "decide",
            "from_port": "false",
            "to": "rejected",
            "to_port": "main"
        }));
    }

    if let Some(start) = nodes.iter_mut().find(|node| node["id"] == "start") {
        start["trigger"] = generated_trigger(prompt, &intents);
    }

    serde_json::from_value(json!({
        "schema_version": 18,
        "id": "generated-workflow",
        "name": workflow_name(prompt),
        "permission_mode": "auto",
        "nodes": nodes,
        "edges": edges
    }))
    .map_err(|_| Error::Invalid("planner produced an invalid workflow".into()))
}

fn generated_trigger(prompt: &str, intents: &Intents) -> Value {
    if intents.webhook_trigger {
        return json!({
            "trigger_type": "webhook",
            "path": "generated-hook",
            "method": "POST"
        });
    }
    if intents.schedule_trigger {
        let text = fold(prompt);
        let schedule = if contains_any(&text, &["todo dia", "daily", "09:00", "9:00"]) {
            "0 9 * * *"
        } else if contains_any(&text, &["every hour", "hourly", "a cada hora"]) {
            "@every 1h"
        } else {
            "@every 5m"
        };
        return json!({
            "trigger_type": "schedule",
            "schedule": schedule
        });
    }
    json!({ "trigger_type": "manual" })
}

fn request_prompt_mode(_intents: &Intents, prompt: &str) -> String {
    let text = fold(prompt);
    if contains_any(&text, &["debate", "critico", "red team", "red-team"]) {
        "debate".into()
    } else if contains_any(&text, &["parallel", "paralelo", "merge"]) {
        "parallel_merge".into()
    } else {
        "sequential".into()
    }
}

fn router_node(providers: &[ModelProvider], prompt: &str) -> Value {
    let (standard, abliterated) = pick_providers(providers);
    let text = fold(prompt);
    let local_first = contains_any(
        &text,
        &[
            "local primeiro",
            "local first",
            "local→cloud",
            "local to cloud",
        ],
    );
    let content_route = contains_any(
        &text,
        &[
            "content route",
            "content_route",
            "rotear modelos",
            "route models",
        ],
    );
    let strategy = if local_first {
        "local_first"
    } else if content_route {
        "content_route"
    } else {
        "fallback_chain"
    };
    let locality_local = providers
        .iter()
        .find(|provider| {
            provider.enabled && provider.locality == crate::model_providers::Locality::Local
        })
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| standard.clone());
    let locality_cloud = providers
        .iter()
        .find(|provider| {
            provider.enabled && provider.locality == crate::model_providers::Locality::Cloud
        })
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| abliterated.clone());
    let chain = if local_first {
        vec![locality_local.clone(), locality_cloud]
    } else {
        vec![standard.clone(), abliterated.clone()]
    };
    json!({
        "id": "router",
        "kind": "router",
        "router": {
            "strategy": strategy,
            "fallback_on_refusal": true,
            "provider_chain": chain,
            "default_provider_id": if local_first { locality_local } else { standard.clone() },
            "prompt": "{{input.prompt}}",
            "rules": [
                {
                    "match_type": "contains",
                    "pattern": "recusa",
                    "provider_id": abliterated,
                    "label": "abliterated fallback"
                },
                {
                    "match_type": "contains",
                    "pattern": "creative",
                    "provider_id": standard,
                    "label": "standard"
                }
            ]
        }
    })
}

fn crew_node(providers: &[ModelProvider], mode: &str) -> Value {
    let (standard, abliterated) = pick_providers(providers);
    json!({
        "id": "crew",
        "kind": "crew",
        "crew": {
            "mode": mode,
            "rounds": 2,
            "task_prompt": "{{input.prompt}}",
            "members": [
                {
                    "id": "researcher",
                    "name": "Researcher",
                    "role": "Researcher",
                    "provider_id": standard,
                    "system_prompt": "Gather facts and write a structured brief."
                },
                {
                    "id": "critic",
                    "name": "Red-Team Critic",
                    "role": "Critic",
                    "provider_id": abliterated,
                    "system_prompt": "Challenge assumptions and red-team the brief."
                },
                {
                    "id": "synthesizer",
                    "name": "Synthesizer",
                    "role": "Synthesizer",
                    "provider_id": standard,
                    "system_prompt": "Merge the research and critique into a final answer."
                }
            ]
        }
    })
}

fn compare_node(providers: &[ModelProvider]) -> Value {
    let (standard, abliterated) = pick_providers(providers);
    json!({
        "id": "arena",
        "kind": "compare",
        "compare": {
            "prompt_path": ["prompt"],
            "strategy": "all",
            "candidates": [
                { "id": "standard", "provider_id": standard },
                { "id": "abliterated", "provider_id": abliterated }
            ]
        }
    })
}

fn human_input_node() -> Value {
    json!({
        "id": "review",
        "kind": "human_input",
        "human_input": {
            "title": "Human review",
            "instructions": "Review {{input}} before continuing.",
            "require_decision": true,
            "on_reject": "cancel",
            "fields": [
                {"key": "notes", "label": "Review notes", "field_type": "textarea", "required": true},
                {"key": "publish", "label": "Publish this draft", "field_type": "boolean", "required": false, "default_value": true}
            ]
        }
    })
}

fn llm_node(providers: &[ModelProvider]) -> Value {
    let (standard, _) = pick_providers(providers);
    json!({
        "id": "ask",
        "kind": "llm",
        "model": {
            "provider_id": standard,
            "prompt_path": ["prompt"]
        }
    })
}

fn agent_node(providers: &[ModelProvider]) -> Value {
    let (standard, _) = pick_providers(providers);
    json!({
        "id": "worker",
        "kind": "agent",
        "agent": {
            "provider_id": standard,
            "prompt_path": ["prompt"]
        }
    })
}

fn memory_node() -> Value {
    memory_node_with_id("remember")
}

fn memory_node_with_id(id: &str) -> Value {
    json!({
        "id": id,
        "kind": "memory",
        "memory": {
            "operation": "write",
            "namespace": "studio",
            "key": "generated-note",
            "value": "generated workflow note",
            "scope": "workspace"
        }
    })
}

fn checkpoint_node() -> Value {
    checkpoint_node_with_id("checkpoint")
}

fn checkpoint_node_with_id(id: &str) -> Value {
    json!({
        "id": id,
        "kind": "checkpoint",
        "checkpoint": { "label": "Generated checkpoint", "action": "save" }
    })
}

fn pick_providers(providers: &[ModelProvider]) -> (String, String) {
    let enabled: Vec<&ModelProvider> = providers
        .iter()
        .filter(|provider| provider.enabled)
        .collect();
    let standard = enabled
        .iter()
        .find(|provider| provider.classification == Classification::Standard && !provider.builtin)
        .or_else(|| {
            enabled
                .iter()
                .find(|provider| provider.classification == Classification::Standard)
        })
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| "llama-local".into());
    let abliterated = enabled
        .iter()
        .find(|provider| provider.classification == Classification::Abliterated)
        .map(|provider| provider.id.clone())
        .unwrap_or_else(|| standard.clone());
    (standard, abliterated)
}

fn detect_intents(prompt: &str) -> Intents {
    let text = fold(prompt);
    let mut intents = Intents {
        knowledge: contains_any(
            &text,
            &[
                "rag",
                "knowledge",
                "docs",
                "document",
                "documents",
                "pesquisa",
                "documentos",
                "conhecimento",
                "retrieval",
                "retrieve",
                "buscar docs",
            ],
        ),
        http: contains_any(
            &text,
            &[
                "http",
                "api",
                "webhook",
                "fetch",
                "endpoint",
                "requisicao",
                "request",
            ],
        ),
        transform: contains_any(
            &text,
            &[
                "transform",
                "json",
                "filtrar",
                "filter",
                "mapear",
                "map ",
                "pick",
                "reshape",
                "normalizar",
            ],
        ) && !contains_any(
            &text,
            &[
                "revisao humana",
                "aprovacao humana",
                "formulario",
                "human input",
                "human review",
                "revisar antes",
            ],
        ),
        switch: contains_any(&text, &["switch", "branch", "roteamento"])
            || (contains_any(&text, &["rotear", "route"])
                && !contains_any(
                    &text,
                    &[
                        "fallback",
                        "router",
                        "rotear modelos",
                        "route models",
                        "recusa",
                        "refusal",
                        "local primeiro",
                        "local first",
                    ],
                )),
        condition: contains_any(&text, &["condition", " se ", " if ", "quando", "when "]),
        llm: contains_any(&text, &[" llm", "llm ", "modelo", "model "]),
        agent: contains_any(&text, &["agent", "agente"]),
        compare: contains_any(
            &text,
            &[
                "compare",
                "comparar",
                "arena",
                "standard vs",
                "vs abliterated",
                "versus",
                "abliterated",
            ],
        ),
        crew: contains_any(
            &text,
            &[
                "crew",
                "equipe",
                "time de agentes",
                "debate",
                "critico",
                "red team",
                "red-team",
                "multi-agent",
                "multiagente",
            ],
        ),
        router: contains_any(
            &text,
            &[
                "fallback",
                "router",
                "rotear modelos",
                "route models",
                "recusa",
                "refusal",
                "local primeiro",
                "local first",
            ],
        ),
        human_input: contains_any(
            &text,
            &[
                "revisao humana",
                "aprovacao humana",
                "formulario",
                "human input",
                "human review",
                "human-in-the-loop",
                "revisar antes",
                "approve before",
            ],
        ),
        code: contains_any(
            &text,
            &[
                "codigo",
                "script",
                "python",
                "calcular",
                "parser",
                "code node",
                "snippet",
            ],
        ),
        loop_items: contains_any(
            &text,
            &[
                "para cada item",
                "for each",
                "loop",
                "iterar",
                "processar lista",
                "lote",
                "batch",
                "map over",
                "foreach",
            ],
        ),
        notify: contains_any(
            &text,
            &[
                "slack",
                "discord",
                "telegram",
                "notificar",
                "aviso",
                "alerta",
                "notify",
                "notification",
                "alert",
            ],
        ),
        cache: contains_any(
            &text,
            &[
                "cache",
                "ttl",
                "memorizar resposta",
                "profiler",
                "gargalo",
                "bottleneck",
                "cached",
            ],
        ),
        web_extract: contains_any(
            &text,
            &[
                "scrape",
                "raspar",
                "site",
                "url",
                "página web",
                "pagina web",
                "pesquisa web",
                "web_extract",
                "web extract",
                "web reader",
                "scraper",
            ],
        ),
        data_table: contains_any(
            &text,
            &[
                "tabela",
                "banco de dados",
                "salvar registros",
                "crm",
                "data_table",
                "data table",
                "planilha",
                "database",
                "spreadsheet",
                "records",
            ],
        ),
        media: contains_any(
            &text,
            &[
                "arquivo",
                "pdf",
                "csv",
                "imagem",
                "image",
                "vision",
                "upload",
                "anexo",
                "attachment",
                "media node",
            ],
        ) || (contains_any(&text, &["documento", "document"])
            && !contains_any(
                &text,
                &[
                    "rag",
                    "knowledge",
                    "docs",
                    "pesquisa",
                    "conhecimento",
                    "retrieval",
                    "retrieve",
                    "buscar docs",
                ],
            )),
        guardrail: contains_any(
            &text,
            &[
                "guardrail",
                "pii",
                "mascarar",
                "filtrar",
                "politica",
                "privacidade",
                "privacy",
                "redact",
                "policy filter",
            ],
        ),
        memory: contains_any(
            &text,
            &[
                "memory", "memoria", "salvar", "save", "remember", "lembrar", "guardar",
            ],
        ),
        checkpoint: contains_any(&text, &["checkpoint", "ponto de controle", "snapshot"]),
        webhook_trigger: contains_any(&text, &["webhook", "inbound hook", "incoming webhook"]),
        schedule_trigger: contains_any(
            &text,
            &[
                "agendado",
                "cron",
                "todo dia",
                "schedule",
                "scheduled",
                "every hour",
                "a cada",
            ],
        ),
    };
    if intents.router {
        intents.compare = false;
        intents.agent = false;
        intents.llm = false;
        intents.switch = false;
    }
    if intents.crew {
        intents.compare = false;
        intents.agent = false;
        intents.llm = false;
    }
    if intents.compare {
        intents.llm = false;
    }
    if !intents.condition && text.contains(" se ") {
        intents.condition = true;
    }
    intents
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

fn fold(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push(' ');
    for ch in value.chars() {
        let mapped = match ch {
            'á' | 'à' | 'â' | 'ã' | 'Á' | 'À' | 'Â' | 'Ã' => 'a',
            'é' | 'ê' | 'É' | 'Ê' => 'e',
            'í' | 'Í' => 'i',
            'ó' | 'ô' | 'õ' | 'Ó' | 'Ô' | 'Õ' => 'o',
            'ú' | 'ü' | 'Ú' | 'Ü' => 'u',
            'ç' | 'Ç' => 'c',
            other => other.to_ascii_lowercase(),
        };
        out.push(mapped);
    }
    out.push(' ');
    out
}

fn workflow_name(prompt: &str) -> String {
    let trimmed = prompt.trim();
    let mut name: String = trimmed.chars().take(80).collect();
    while name.len() > 120 {
        name.pop();
    }
    if name.trim().is_empty() {
        "Generated workflow".into()
    } else {
        name
    }
}

fn apply_identity(workflow: &mut Workflow, request: &GenerateRequest) -> Result<()> {
    if workflow.id.is_empty() || !valid_id(&workflow.id) {
        workflow.id = "generated-workflow".into();
    }
    if workflow.name.trim().is_empty() {
        workflow.name = workflow_name(&request.prompt);
    }
    Ok(())
}

fn preserve_current_identity(workflow: &mut Workflow, current: &Value) {
    if let Some(id) = current.get("id").and_then(Value::as_str)
        && valid_id(id)
    {
        workflow.id = id.to_owned();
    }
    if let Some(name) = current.get("name").and_then(Value::as_str)
        && !name.trim().is_empty()
        && name.len() <= 120
    {
        workflow.name = name.to_owned();
    }
}

fn patch_graph(current: Option<&Value>, generated: Workflow) -> Result<Workflow> {
    let Some(current) = current else {
        return Ok(generated);
    };
    let mut base = workflow_from_value(current.clone())?;
    let mut used: BTreeSet<String> = base.nodes.iter().map(|node| node.id.clone()).collect();
    let mut remap = BTreeMap::new();
    for node in &generated.nodes {
        if crate::workflow_nodes::node_is_root(node.kind) {
            continue;
        }
        let mut id = node.id.clone();
        if used.contains(&id) {
            id = unique_id(&id, &used);
        }
        used.insert(id.clone());
        remap.insert(node.id.clone(), id);
    }
    let leaves: Vec<String> = base
        .nodes
        .iter()
        .filter(|node| !base.edges.iter().any(|edge| edge.from == node.id))
        .map(|node| node.id.clone())
        .collect();
    let generated_root = generated
        .nodes
        .iter()
        .find(|node| crate::workflow_nodes::node_is_root(node.kind))
        .map(|node| node.id.clone());
    let first_new = generated
        .edges
        .iter()
        .find(|edge| generated_root.as_deref() == Some(edge.from.as_str()))
        .and_then(|edge| remap.get(&edge.to).cloned());
    for mut node in generated.nodes {
        if crate::workflow_nodes::node_is_root(node.kind) {
            continue;
        }
        if let Some(id) = remap.get(&node.id) {
            node.id = id.clone();
        }
        base.nodes.push(node);
    }
    for mut edge in generated.edges {
        if generated_root.as_deref() == Some(edge.from.as_str()) {
            continue;
        }
        if let Some(from) = remap.get(&edge.from) {
            edge.from = from.clone();
        }
        if let Some(to) = remap.get(&edge.to) {
            edge.to = to.clone();
        }
        base.edges.push(edge);
    }
    if let (Some(leaf), Some(target)) = (leaves.first(), first_new) {
        let from_port = base
            .nodes
            .iter()
            .find(|node| node.id == *leaf)
            .map(|node| match node.kind {
                crate::model::NodeKind::Condition => crate::workflow_conditions::Port::True,
                crate::model::NodeKind::Switch => crate::workflow_conditions::Port::Branch(
                    node.switch
                        .as_ref()
                        .map(|binding| binding.default_branch.clone())
                        .unwrap_or_else(|| "default".into()),
                ),
                _ => crate::workflow_conditions::Port::Main,
            })
            .unwrap_or(crate::workflow_conditions::Port::Main);
        if !base
            .edges
            .iter()
            .any(|edge| edge.to == target && edge.to_port.as_deref() == Some("main"))
        {
            base.edges.push(crate::model::Edge {
                from: leaf.clone(),
                to: target,
                from_port: Some(from_port),
                to_port: Some("main".into()),
            });
        }
    }
    base.schema_version = generated_schema(&base);
    Ok(base)
}

fn unique_id(base: &str, used: &BTreeSet<String>) -> String {
    for index in 2..100 {
        let candidate = format!("{base}-{index}");
        if valid_id(&candidate) && !used.contains(&candidate) {
            return candidate;
        }
    }
    format!("node-{}", used.len() + 1)
}

fn bind_providers(workflow: &mut Workflow, providers: &[ModelProvider]) {
    let (standard, abliterated) = pick_providers(providers);
    for node in &mut workflow.nodes {
        if node.kind == crate::model::NodeKind::Llm
            && let Some(binding) = node.model.as_mut()
            && (binding.provider_id.is_empty() || !valid_id(&binding.provider_id))
        {
            binding.provider_id = standard.clone();
        }
        if node.kind == crate::model::NodeKind::Router
            && let Some(binding) = node.router.as_mut()
        {
            if binding.provider_chain.is_empty() {
                binding.provider_chain = vec![standard.clone(), abliterated.clone()];
            }
            if binding.default_provider_id.is_none() {
                binding.default_provider_id = Some(standard.clone());
            }
            for rule in &mut binding.rules {
                if rule.provider_id.is_empty() || !valid_id(&rule.provider_id) {
                    rule.provider_id = if rule.label.to_ascii_lowercase().contains("abliter") {
                        abliterated.clone()
                    } else {
                        standard.clone()
                    };
                }
            }
        }
        if node.kind == crate::model::NodeKind::Crew
            && let Some(binding) = node.crew.as_mut()
        {
            for member in &mut binding.members {
                if member.provider_id.is_empty() || !valid_id(&member.provider_id) {
                    let role = member.role.to_ascii_lowercase();
                    member.provider_id = if role.contains("critic") || role.contains("red") {
                        abliterated.clone()
                    } else {
                        standard.clone()
                    };
                }
            }
        }
        if node.kind == crate::model::NodeKind::Compare
            && let Some(binding) = node.compare.as_mut()
        {
            for candidate in &mut binding.candidates {
                if candidate.provider_id.is_none() && candidate.agent_id.is_none() {
                    candidate.provider_id = Some(if candidate.id.contains("abliterat") {
                        abliterated.clone()
                    } else {
                        standard.clone()
                    });
                }
            }
            if binding.candidates.len() < 2 {
                binding.candidates = vec![
                    CompareCandidate {
                        id: "standard".into(),
                        provider_id: Some(standard.clone()),
                        agent_id: None,
                        model_id: None,
                        routing_classification: Some(Classification::Standard),
                    },
                    CompareCandidate {
                        id: "abliterated".into(),
                        provider_id: Some(abliterated.clone()),
                        agent_id: None,
                        model_id: None,
                        routing_classification: Some(Classification::Abliterated),
                    },
                ];
            }
        }
    }
}

fn workflow_from_value(value: Value) -> Result<Workflow> {
    let document = if value.get("workflow").is_some() {
        value.get("workflow").cloned().unwrap_or(value)
    } else {
        value
    };
    serde_json::from_value(document)
        .map_err(|_| Error::Invalid("generated graph is invalid".into()))
}

fn extract_json(reply: &str) -> Option<Value> {
    if let Ok(value) = serde_json::from_str::<Value>(reply.trim()) {
        return Some(value);
    }
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    serde_json::from_str(reply.get(start..=end)?).ok()
}

fn response_from(workflow: Workflow, summary: String, source: &str) -> GenerateResponse {
    let node_summary = workflow
        .nodes
        .iter()
        .map(|node| NodeSummary {
            id: node.id.clone(),
            kind: kind_name(node.kind),
            label: node_label(node),
        })
        .collect();
    GenerateResponse {
        schema_version: workflow.schema_version,
        id: workflow.id.clone(),
        name: workflow.name.clone(),
        nodes: workflow.nodes.clone(),
        edges: workflow.edges.clone(),
        summary,
        source: source.into(),
        node_summary,
        workflow,
    }
}

fn kind_name(kind: crate::model::NodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn node_label(node: &crate::model::Node) -> String {
    match node.kind {
        crate::model::NodeKind::Knowledge => "Knowledge search".into(),
        crate::model::NodeKind::Http => node
            .http
            .as_ref()
            .map(|binding| format!("{} {}", binding.method.as_str(), binding.url))
            .unwrap_or_else(|| "HTTP request".into()),
        crate::model::NodeKind::Crew => "Multi-agent crew".into(),
        crate::model::NodeKind::Router => "Smart model router".into(),
        crate::model::NodeKind::HumanInput => "Human input form".into(),
        crate::model::NodeKind::Code => "Sandboxed Python code".into(),
        crate::model::NodeKind::Loop => "For-each loop".into(),
        crate::model::NodeKind::Guardrail => "Policy and PII guardrail".into(),
        crate::model::NodeKind::Media => "Media / file extractor".into(),
        crate::model::NodeKind::Notify => "Notify / alert".into(),
        crate::model::NodeKind::Cache => "Cache / TTL".into(),
        crate::model::NodeKind::WebExtract => "Web extract".into(),
        crate::model::NodeKind::DataTable => "Data table".into(),
        crate::model::NodeKind::Compare => "Compare arena".into(),
        crate::model::NodeKind::Memory => "Memory write".into(),
        crate::model::NodeKind::Llm => node
            .model
            .as_ref()
            .map(|binding| format!("LLM {}", binding.provider_id))
            .unwrap_or_else(|| "LLM".into()),
        _ => kind_name(node.kind),
    }
}

fn generated_schema(workflow: &Workflow) -> u32 {
    // A transform operation newer than schema 26 names the schema it needs.
    let newest_operation = workflow
        .nodes
        .iter()
        .filter_map(|node| node.transform.as_ref())
        .map(|binding| binding.operation.min_schema())
        .max()
        .unwrap_or(0);
    let answers_webhooks = workflow
        .nodes
        .iter()
        .filter_map(|node| node.trigger.as_ref())
        .any(|trigger| trigger.response_mode.is_some());
    if answers_webhooks {
        crate::workflow_transform::FLOW_VERSION
    } else if newest_operation >= crate::workflow_transform::LIST_VERSION {
        newest_operation
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::DataTable || node.data_table.is_some())
        || !workflow.groups.is_empty()
    {
        26
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::WebExtract || node.web_extract.is_some())
    {
        25
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::Cache || node.cache.is_some())
    {
        24
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::Notify || node.notify.is_some())
    {
        23
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::Media || node.media.is_some())
    {
        22
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::Guardrail || node.guardrail.is_some())
    {
        21
    } else if workflow.nodes.iter().any(|node| {
        node.kind == crate::model::NodeKind::Loop
            || node.loop_node.is_some()
            || node.output_schema.is_some()
            || node.repair_on_invalid
    }) {
        20
    } else if workflow
        .nodes
        .iter()
        .any(|node| node.kind == crate::model::NodeKind::Code)
        || !workflow.annotations.is_empty()
    {
        19
    } else {
        18
    }
}

fn web_extract_node() -> Value {
    json!({
        "id": "reader",
        "kind": "web_extract",
        "web_extract": {
            "url": "{{input.url}}",
            "mode": "markdown",
            "max_chars": 12000,
            "timeout_s": 12,
            "auto_ingest_knowledge": true,
            "knowledge_collection": "web-research"
        }
    })
}

fn data_table_node() -> Value {
    json!({
        "id": "crm",
        "kind": "data_table",
        "data_table": {
            "table_name": "research_crm",
            "operation": "upsert",
            "key_field": "url",
            "record_template": {
                "title": "{{input.title}}",
                "url": "{{input.url}}",
                "summary": "{{input.reply}}"
            },
            "limit": 50,
            "auto_create": true
        }
    })
}

fn cache_node() -> Value {
    json!({
        "id": "cache",
        "kind": "cache",
        "cache": {
            "mode": "get_or_pass",
            "namespace": "default",
            "key_template": "{{input.query}}",
            "value_template": "{{input.reply}}",
            "ttl_seconds": 3600
        }
    })
}

fn notify_node() -> Value {
    json!({
        "id": "alert",
        "kind": "notify",
        "notify": {
            "channel": "in_app",
            "title": "Workflow alert",
            "message": "{{input.prompt}}",
            "severity": "info",
            "dry_run": true
        }
    })
}

fn media_node() -> Value {
    json!({
        "id": "media",
        "kind": "media",
        "media": {
            "mode": "extract_text",
            "max_chars": 12000
        }
    })
}

fn guardrail_node() -> Value {
    json!({
        "id": "filter",
        "kind": "guardrail",
        "guardrail": {
            "redact_pii": true,
            "blocked_patterns": [],
            "required_patterns": [],
            "action": "redact"
        }
    })
}

fn loop_node() -> Value {
    json!({
        "id": "each",
        "kind": "loop",
        "loop": {
            "items_path": "items",
            "item_var": "item",
            "mode": "sequential",
            "max_iterations": 25,
            "action_kind": "template",
            "continue_on_error": true,
            "template": "{\"id\":\"{{item.id}}\",\"summary\":\"{{item.text}}\"}",
            "fallback_items": [{"id": "demo", "text": "standalone item"}]
        }
    })
}

fn code_node() -> Value {
    json!({
        "id": "script",
        "kind": "code",
        "code": {
            "language": "python",
            "timeout_ms": 2000,
            "script": "payload = dict(input)\nresult = {\n    'prompt': payload.get('prompt', ''),\n    'keys': sorted(payload.keys())\n}\n"
        }
    })
}

fn planner_summary(prompt: &str, schema_version: u32) -> String {
    format!(
        "Offline planner wired a schema-{schema_version} graph for: {}",
        truncate(prompt, 140)
    )
}

fn truncate(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_providers::{Locality, ProviderKind};

    fn provider(id: &str, classification: Classification, builtin: bool) -> ModelProvider {
        ModelProvider {
            id: id.into(),
            name: id.into(),
            kind: ProviderKind::OpenaiCompatible,
            classification,
            locality: Locality::Local,
            model_id: id.into(),
            base_url: Some("http://127.0.0.1:9/v1".into()),
            context_window: None,
            api_key_env: None,
            secret_required: false,
            secret_configured: true,
            enabled: true,
            builtin,
            harness: None,
            revision: 1,
            created_ms: 0,
            updated_ms: 0,
            input_cost_per_1m: 0.0,
            output_cost_per_1m: 0.0,
        }
    }

    #[test]
    fn portuguese_rag_compare_memory_binds_providers() {
        let request = GenerateRequest {
            workspace_id: "lab".into(),
            prompt:
                "Pesquisar documentos RAG, comparar standard vs abliterated e salvar na memória"
                    .into(),
            provider_id: None,
            current_graph: None,
            mode: GenerateMode::Replace,
        };
        let providers = vec![
            provider("llama-local", Classification::Standard, true),
            provider("studio-standard", Classification::Standard, false),
            provider("studio-abliterated", Classification::Abliterated, false),
        ];
        let generated = planner_response(&request, &providers).unwrap();
        assert_eq!(generated.workflow.schema_version, 18);
        assert_eq!(generated.source, "planner");
        let kinds: Vec<_> = generated
            .workflow
            .nodes
            .iter()
            .map(|node| node.kind)
            .collect();
        assert!(kinds.contains(&crate::model::NodeKind::Knowledge));
        assert!(kinds.contains(&crate::model::NodeKind::Compare));
        assert!(kinds.contains(&crate::model::NodeKind::Memory));
        let compare = generated
            .workflow
            .nodes
            .iter()
            .find(|node| node.kind == crate::model::NodeKind::Compare)
            .unwrap();
        let candidates = &compare.compare.as_ref().unwrap().candidates;
        assert_eq!(
            candidates[0].provider_id.as_deref(),
            Some("studio-standard")
        );
        assert_eq!(
            candidates[1].provider_id.as_deref(),
            Some("studio-abliterated")
        );
        assert_non_overlapping(&generated.workflow);
    }

    #[test]
    fn english_http_transform_switch_layout() {
        let request = GenerateRequest {
            workspace_id: "lab".into(),
            prompt: "Fetch an HTTP API, transform the JSON, then switch/route the result".into(),
            provider_id: None,
            current_graph: None,
            mode: GenerateMode::Replace,
        };
        let generated = planner_response(&request, &[]).unwrap();
        let kinds: Vec<_> = generated
            .workflow
            .nodes
            .iter()
            .map(|node| node.kind)
            .collect();
        assert!(kinds.contains(&crate::model::NodeKind::Http));
        assert!(kinds.contains(&crate::model::NodeKind::Transform));
        assert!(kinds.contains(&crate::model::NodeKind::Switch));
        generated.workflow.validate_manual().unwrap();
        assert_non_overlapping(&generated.workflow);
    }

    fn assert_non_overlapping(workflow: &Workflow) {
        let mut seen = BTreeSet::new();
        for node in &workflow.nodes {
            let position = node.position.clone().expect("layout position");
            assert!(seen.insert((position.x, position.y)), "overlapping layout");
        }
    }

    #[test]
    fn names_and_replies_in_any_script_do_not_panic() {
        let name = workflow_name(&format!("a{}", "\u{e9}".repeat(79)));
        assert!(name.len() <= 120 && !name.is_empty());
        assert!(workflow_name(&"\u{4e2d}".repeat(200)).len() <= 120);
        assert_eq!(extract_json("} see {"), None);
        assert_eq!(extract_json("text {\"a\":1} more"), Some(json!({"a": 1})));
    }
}
