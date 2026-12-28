//! Workflow preflight health checks for providers, env refs, variables, and topology.
use crate::model::{Node, NodeKind, Result, Workflow};
use crate::model_providers::secret_configured;
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreflightRequest {
    pub workspace_id: String,
    pub graph: Workflow,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreflightSummary {
    pub pass: usize,
    pub warn: usize,
    pub fail: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreflightCheck {
    pub severity: String,
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    pub message: String,
    pub remediation: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreflightReport {
    pub ok: bool,
    pub summary: PreflightSummary,
    pub checks: Vec<PreflightCheck>,
}

impl SqliteStore {
    pub fn preflight_workflow(&self, request: &PreflightRequest) -> Result<PreflightReport> {
        let workspace_id = resolve_workspace_id(Some(&request.workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut checks = Vec::new();
        check_topology(&request.graph, &mut checks);
        check_bindings(&request.graph, &mut checks);
        check_providers(self, &request.graph, &mut checks)?;
        check_http_env(&request.graph, &mut checks);
        check_credential_profiles(self, &workspace_id, &request.graph, &mut checks)?;
        check_variables(self, &workspace_id, &request.graph, &mut checks)?;
        check_code_scripts(&request.graph, &mut checks);
        check_loop_nodes(&request.graph, &mut checks);
        check_guardrail_nodes(&request.graph, &mut checks);
        check_media_nodes(&request.graph, &mut checks);
        check_notify_nodes(&request.graph, &mut checks);
        check_cache_nodes(&request.graph, &mut checks);
        check_web_extract_nodes(&request.graph, &mut checks);
        check_data_table_nodes(&request.graph, &mut checks);
        check_output_schemas(&request.graph, &mut checks);
        if checks.iter().all(|check| check.severity != "fail")
            && request.graph.validate_manual().is_err()
        {
            checks.push(fail(
                "graph_invalid",
                None,
                "Workflow graph failed schema validation.",
                "Fix node bindings, ports, and schema_version, then run preflight again.",
            ));
        }
        if checks.is_empty() {
            checks.push(pass(
                "graph_ok",
                None,
                "Workflow graph passed preflight.",
                "No action needed.",
            ));
        }
        let summary = PreflightSummary {
            pass: checks
                .iter()
                .filter(|check| check.severity == "pass")
                .count(),
            warn: checks
                .iter()
                .filter(|check| check.severity == "warn")
                .count(),
            fail: checks
                .iter()
                .filter(|check| check.severity == "fail")
                .count(),
        };
        Ok(PreflightReport {
            ok: summary.fail == 0,
            summary,
            checks,
        })
    }
}

fn check_topology(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    let ids: BTreeSet<_> = graph.nodes.iter().map(|node| node.id.as_str()).collect();
    if graph.nodes.is_empty() {
        checks.push(fail(
            "empty_graph",
            None,
            "Workflow has no nodes.",
            "Add a trigger or manual root and at least one downstream node.",
        ));
        return;
    }
    let mut incoming: BTreeMap<&str, usize> = ids.iter().map(|id| (*id, 0)).collect();
    let mut outgoing: BTreeMap<&str, usize> = ids.iter().map(|id| (*id, 0)).collect();
    for edge in &graph.edges {
        if !ids.contains(edge.from.as_str()) || !ids.contains(edge.to.as_str()) {
            checks.push(fail(
                "missing_edge_endpoint",
                Some(edge.from.clone()),
                format!(
                    "Edge {} → {} references a missing node.",
                    edge.from, edge.to
                ),
                "Reconnect the edge to existing nodes or delete it.",
            ));
            continue;
        }
        *incoming.entry(edge.to.as_str()).or_default() += 1;
        *outgoing.entry(edge.from.as_str()).or_default() += 1;
    }
    let roots: Vec<_> = graph
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Manual | NodeKind::Trigger))
        .collect();
    if roots.len() != 1 {
        checks.push(fail(
            "missing_root",
            roots.first().map(|node| node.id.clone()),
            "Workflow needs exactly one manual or trigger root.",
            "Keep a single start node and connect every other node from it.",
        ));
    }
    if let Some(root) = roots.first() {
        let reachable = reachable_from(graph, &root.id);
        for node in &graph.nodes {
            if node.id != root.id && incoming.get(node.id.as_str()).copied().unwrap_or(0) == 0 {
                checks.push(fail(
                    "orphan_node",
                    Some(node.id.clone()),
                    format!("Node {} has no incoming edge.", node.id),
                    "Connect the node from an upstream output or delete it.",
                ));
            }
            if !reachable.contains(&node.id) {
                checks.push(fail(
                    "unreachable_node",
                    Some(node.id.clone()),
                    format!("Node {} is unreachable from the root.", node.id),
                    "Connect the node into the main path or delete it.",
                ));
            }
        }
        if has_cycle(graph) {
            checks.push(fail(
                "cycle",
                Some(root.id.clone()),
                "Workflow graph contains a cycle.",
                "Remove the looping edge so execution can finish.",
            ));
        } else if reachable.len() == graph.nodes.len()
            && checks.iter().all(|check| {
                !matches!(
                    check.code.as_str(),
                    "orphan_node" | "unreachable_node" | "missing_edge_endpoint"
                )
            })
        {
            checks.push(pass(
                "topology_ok",
                Some(root.id.clone()),
                "Graph topology is connected and acyclic.",
                "No action needed.",
            ));
        }
    }
}

fn check_bindings(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    // A deactivated node does not run: what it would need is not checked.
    for node in graph.nodes.iter().filter(|node| !node.disabled) {
        match node.kind {
            NodeKind::Crew => {
                let empty = node
                    .crew
                    .as_ref()
                    .map(|binding| binding.members.is_empty())
                    .unwrap_or(true);
                if empty {
                    checks.push(fail(
                        "empty_crew_members",
                        Some(node.id.clone()),
                        format!("Crew node {} has no members.", node.id),
                        "Add at least two crew members in the inspector.",
                    ));
                }
            }
            NodeKind::Router => {
                let empty = node
                    .router
                    .as_ref()
                    .map(|binding| binding.provider_chain.is_empty())
                    .unwrap_or(true);
                if empty {
                    checks.push(fail(
                        "empty_router_chain",
                        Some(node.id.clone()),
                        format!("Router node {} has an empty provider chain.", node.id),
                        "Add at least one provider to the router chain.",
                    ));
                }
            }
            NodeKind::HumanInput => {
                let empty = node
                    .human_input
                    .as_ref()
                    .map(|binding| binding.fields.is_empty())
                    .unwrap_or(true);
                if empty {
                    checks.push(fail(
                        "empty_human_input_fields",
                        Some(node.id.clone()),
                        format!("Human input node {} has no form fields.", node.id),
                        "Add at least one form field in the inspector.",
                    ));
                }
            }
            NodeKind::Code => {
                let empty = node
                    .code
                    .as_ref()
                    .map(|binding| binding.script.trim().is_empty())
                    .unwrap_or(true);
                if empty {
                    checks.push(fail(
                        "empty_code_script",
                        Some(node.id.clone()),
                        format!("Code node {} has an empty script.", node.id),
                        "Write a Python snippet that assigns result or defines run(input, vars).",
                    ));
                }
            }
            NodeKind::Loop => {
                let empty = node.loop_node.is_none();
                if empty {
                    checks.push(fail(
                        "empty_loop_binding",
                        Some(node.id.clone()),
                        format!("Loop node {} has no loop binding.", node.id),
                        "Configure items_path, action_kind, and max_iterations in the inspector.",
                    ));
                }
            }
            NodeKind::Guardrail => {
                let empty = node.guardrail.is_none();
                if empty {
                    checks.push(fail(
                        "empty_guardrail_binding",
                        Some(node.id.clone()),
                        format!("Guardrail node {} has no guardrail binding.", node.id),
                        "Configure PII redaction, blocked patterns, and an action in the inspector.",
                    ));
                }
            }
            NodeKind::Media => {
                let empty = node.media.is_none();
                if empty {
                    checks.push(fail(
                        "empty_media_binding",
                        Some(node.id.clone()),
                        format!("Media node {} has no media binding.", node.id),
                        "Choose a workspace file, extraction mode, and max_chars in the inspector.",
                    ));
                }
            }
            NodeKind::Notify => {
                let empty = node.notify.is_none();
                if empty {
                    checks.push(fail(
                        "empty_notify_binding",
                        Some(node.id.clone()),
                        format!("Notify node {} has no notify binding.", node.id),
                        "Choose a channel, title, message, and dry-run setting in the inspector.",
                    ));
                }
            }
            NodeKind::Cache => {
                let empty = node.cache.is_none();
                if empty {
                    checks.push(fail(
                        "empty_cache_binding",
                        Some(node.id.clone()),
                        format!("Cache node {} has no cache binding.", node.id),
                        "Choose a cache mode, namespace, key template, and TTL in the inspector.",
                    ));
                }
            }
            NodeKind::WebExtract => {
                let empty = node.web_extract.is_none();
                if empty {
                    checks.push(fail(
                        "empty_web_extract_binding",
                        Some(node.id.clone()),
                        format!("Web extract node {} has no web_extract binding.", node.id),
                        "Set a URL template or inline HTML in the inspector.",
                    ));
                }
            }
            NodeKind::DataTable => {
                let empty = node.data_table.is_none();
                if empty {
                    checks.push(fail(
                        "empty_data_table_binding",
                        Some(node.id.clone()),
                        format!("Data table node {} has no data_table binding.", node.id),
                        "Choose a table name, operation, and record template in the inspector.",
                    ));
                }
            }
            _ => {}
        }
    }
}

fn check_providers(
    store: &SqliteStore,
    graph: &Workflow,
    checks: &mut Vec<PreflightCheck>,
) -> Result<()> {
    let providers = store.list_model_providers()?;
    let known: BTreeMap<_, _> = providers
        .iter()
        .map(|provider| (provider.id.as_str(), provider))
        .collect();
    for node in graph.nodes.iter().filter(|node| !node.disabled) {
        for provider_id in referenced_providers(node) {
            match known.get(provider_id.as_str()) {
                None => checks.push(fail(
                    "missing_provider",
                    Some(node.id.clone()),
                    format!(
                        "Node {} references provider {} which is not registered.",
                        node.id, provider_id
                    ),
                    "Register the provider in Model Providers or pick an existing provider_id.",
                )),
                Some(provider) => {
                    checks.push(pass(
                        "provider_registered",
                        Some(node.id.clone()),
                        format!(
                            "Provider {} is registered for node {}.",
                            provider.id, node.id
                        ),
                        "No action needed.",
                    ));
                    if !provider.enabled {
                        checks.push(fail(
                            "provider_disabled",
                            Some(node.id.clone()),
                            format!(
                                "Provider {} is disabled, so node {} cannot call it.",
                                provider.id, node.id
                            ),
                            "Enable the provider in Model Providers or pick another one for this node.",
                        ));
                    } else if provider.kind == crate::model_providers::ProviderKind::Acp {
                        checks.push(fail(
                            "provider_acp_unsupported",
                            Some(node.id.clone()),
                            format!(
                                "ACP provider {} cannot execute workflow node {}.",
                                provider.id, node.id
                            ),
                            "Use a non-ACP model provider in the workflow. ACP harnesses run in direct chat sessions.",
                        ));
                    } else if !crate::agent_profiles::can_dispatch(provider) {
                        // Nothing answers at this provider: the step gets a
                        // stand-in reply marked `simulated`, or fails. The
                        // check used to pass without a word.
                        checks.push(check(
                            "warn",
                            "provider_not_callable",
                            Some(node.id.clone()),
                            format!(
                                "Provider {} has no address this server can call, so node {} gets a stand-in reply or fails.",
                                provider.id, node.id
                            ),
                            "Give the provider a base URL in Model Providers (for a local runtime, the address it listens on), or pick another provider for this node.",
                        ));
                    }
                    if let Some(env_name) = provider.api_key_env.as_deref() {
                        let present = secret_configured(Some(env_name));
                        if present {
                            checks.push(pass(
                                "provider_env_set",
                                Some(node.id.clone()),
                                format!(
                                    "Provider {} api_key_env {} is Set.",
                                    provider.id, env_name
                                ),
                                "No action needed.",
                            ));
                        } else {
                            checks.push(fail(
                                "provider_env_missing",
                                Some(node.id.clone()),
                                format!(
                                    "Provider {} api_key_env {} is Missing.",
                                    provider.id, env_name
                                ),
                                "Set the environment variable in the process environment. Preflight never returns secret values.",
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn check_http_env(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    // A deactivated node does not run: what it would need is not checked.
    for node in graph.nodes.iter().filter(|node| !node.disabled) {
        let Some(binding) = node.http.as_ref() else {
            continue;
        };
        let Some(name) = binding.auth_env_var.as_deref() else {
            continue;
        };
        if secret_configured(Some(name)) {
            checks.push(pass(
                "http_env_set",
                Some(node.id.clone()),
                format!("HTTP node {} auth_env_var {} is Set.", node.id, name),
                "No action needed.",
            ));
        } else {
            checks.push(fail(
                "http_env_missing",
                Some(node.id.clone()),
                format!("HTTP node {} auth_env_var {} is Missing.", node.id, name),
                "Set the environment variable. Preflight reports presence only.",
            ));
        }
    }
}

fn node_credential_profile_id(node: &Node) -> Option<&str> {
    node.http
        .as_ref()
        .and_then(|binding| binding.credential_profile_id.as_deref())
        .or_else(|| {
            node.web_extract
                .as_ref()
                .and_then(|binding| binding.credential_profile_id.as_deref())
        })
        .or_else(|| {
            node.notify
                .as_ref()
                .and_then(|binding| binding.credential_profile_id.as_deref())
        })
}

fn check_credential_profiles(
    store: &SqliteStore,
    workspace_id: &str,
    graph: &Workflow,
    checks: &mut Vec<PreflightCheck>,
) -> Result<()> {
    for node in &graph.nodes {
        let Some(profile_id) = node_credential_profile_id(node) else {
            continue;
        };
        if let Some(oauth) = store.find_oauth_connection(profile_id)? {
            let status = crate::oauth_connections::status(&oauth);
            let usable = status["authorized"] == serde_json::json!(true)
                || status["renewable"] == serde_json::json!(true);
            if status["client_id_present"] == serde_json::json!(true) && usable {
                checks.push(pass(
                    "oauth_connection_ready",
                    Some(node.id.clone()),
                    format!(
                        "Node {} OAuth2 connection {} can obtain a token.",
                        node.id, oauth.name
                    ),
                    "No action needed.",
                ));
            } else {
                checks.push(check(
                    "warn",
                    "oauth_connection_not_authorized",
                    Some(node.id.clone()),
                    format!("Node {} OAuth2 connection {} holds no token yet.", node.id, oauth.name),
                    "Set its client environment variables and authorize it in Explorer > Integrations.",
                ));
            }
            continue;
        }
        match store.credential_profile(profile_id) {
            Ok(profile) => {
                if profile.workspace_id != workspace_id {
                    checks.push(fail(
                        "credential_profile_workspace",
                        Some(node.id.clone()),
                        format!(
                            "Node {} references credential profile {} from another workspace.",
                            node.id, profile_id
                        ),
                        "Pick a credential profile from this workspace.",
                    ));
                    continue;
                }
                if profile.env_present && profile.secondary_env_present {
                    checks.push(pass(
                        "credential_profile_ready",
                        Some(node.id.clone()),
                        format!(
                            "Node {} credential profile {} environment is Set.",
                            node.id, profile.name
                        ),
                        "No action needed.",
                    ));
                } else {
                    checks.push(check(
                        "warn",
                        "credential_profile_env_missing",
                        Some(node.id.clone()),
                        format!(
                            "Node {} credential profile {} is missing a referenced environment variable.",
                            node.id, profile.name
                        ),
                        "Set the named environment variable. Preflight reports presence only.",
                    ));
                }
            }
            Err(_) => checks.push(fail(
                "credential_profile_missing",
                Some(node.id.clone()),
                format!(
                    "Node {} references unknown credential profile {}.",
                    node.id, profile_id
                ),
                "Create the credential profile or clear credential_profile_id.",
            )),
        }
    }
    Ok(())
}

fn check_variables(
    store: &SqliteStore,
    workspace_id: &str,
    graph: &Workflow,
    checks: &mut Vec<PreflightCheck>,
) -> Result<()> {
    let vars = store.variable_map(workspace_id)?;
    let mut missing = BTreeSet::new();
    for node in &graph.nodes {
        for name in template_vars(node) {
            if vars.contains_key(&name) {
                checks.push(pass(
                    "variable_present",
                    Some(node.id.clone()),
                    format!("Variable {{{{vars.{name}}}}} exists for node {}.", node.id),
                    "No action needed.",
                ));
            } else if missing.insert((node.id.clone(), name.clone())) {
                checks.push(fail(
                    "missing_variable",
                    Some(node.id.clone()),
                    format!(
                        "Node {} references missing workspace variable {}.",
                        node.id, name
                    ),
                    "Create the variable in Workspace Variables or update the template.",
                ));
            }
        }
    }
    Ok(())
}

fn referenced_providers(node: &Node) -> Vec<String> {
    let mut ids = Vec::new();
    if let Some(binding) = &node.model {
        ids.push(binding.provider_id.clone());
    }
    if let Some(binding) = &node.agent
        && let Some(provider_id) = &binding.provider_id
    {
        ids.push(provider_id.clone());
    }
    if let Some(binding) = &node.compare {
        for candidate in &binding.candidates {
            if let Some(provider_id) = &candidate.provider_id {
                ids.push(provider_id.clone());
            }
        }
    }
    if let Some(binding) = &node.crew {
        for member in &binding.members {
            ids.push(member.provider_id.clone());
        }
    }
    if let Some(binding) = &node.router {
        ids.extend(binding.provider_chain.iter().cloned());
        if let Some(provider_id) = &binding.default_provider_id {
            ids.push(provider_id.clone());
        }
        for rule in &binding.rules {
            ids.push(rule.provider_id.clone());
        }
    }
    if let Some(binding) = &node.loop_node {
        if let Some(provider_id) = &binding.provider_id {
            ids.push(provider_id.clone());
        }
        if let Some(router) = &binding.router {
            ids.extend(router.provider_chain.iter().cloned());
            if let Some(provider_id) = &router.default_provider_id {
                ids.push(provider_id.clone());
            }
            for rule in &router.rules {
                ids.push(rule.provider_id.clone());
            }
        }
    }
    ids.sort();
    ids.dedup();
    ids
}

fn template_vars(node: &Node) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let encoded = serde_json::to_value(node).unwrap_or(Value::Null);
    collect_vars(&encoded, &mut names);
    names
}

fn collect_vars(value: &Value, names: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            let mut rest = text.as_str();
            while let Some(start) = rest.find("{{") {
                let after = &rest[start + 2..];
                if let Some(end) = after.find("}}") {
                    // The variable is what stands before the functions, if any.
                    let raw = after[..end].split('|').next().unwrap_or("").trim();
                    if let Some(name) = raw.strip_prefix("vars.")
                        && !name.is_empty()
                    {
                        names.insert(name.to_owned());
                    }
                    rest = &after[end + 2..];
                } else {
                    break;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_vars(item, names);
            }
        }
        Value::Object(map) => {
            for item in map.values() {
                collect_vars(item, names);
            }
        }
        _ => {}
    }
}

fn reachable_from(graph: &Workflow, root: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut stack = vec![root.to_owned()];
    while let Some(id) = stack.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        for edge in &graph.edges {
            if edge.from == id {
                stack.push(edge.to.clone());
            }
        }
    }
    seen
}

fn has_cycle(graph: &Workflow) -> bool {
    let mut incoming: BTreeMap<&str, usize> = graph
        .nodes
        .iter()
        .map(|node| (node.id.as_str(), 0))
        .collect();
    for edge in &graph.edges {
        if let Some(count) = incoming.get_mut(edge.to.as_str()) {
            *count += 1;
        }
    }
    let mut ready: Vec<&str> = incoming
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut seen = 0;
    while let Some(id) = ready.pop() {
        seen += 1;
        for edge in &graph.edges {
            if edge.from == id
                && let Some(count) = incoming.get_mut(edge.to.as_str())
            {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    ready.push(edge.to.as_str());
                }
            }
        }
    }
    seen != graph.nodes.len()
}

fn check_code_scripts(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Code {
            continue;
        }
        let Some(binding) = node.code.as_ref() else {
            continue;
        };
        match crate::workflow_code::validate_script(&binding.script, binding.timeout_ms()) {
            Ok(()) => checks.push(pass(
                "code_ast_ok",
                Some(node.id.clone()),
                format!("Code node {} passed AST safety validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "unsafe_code_script",
                Some(node.id.clone()),
                format!("Code node {} failed AST validation: {error}", node.id),
                "Remove blocked imports, dunder attributes, and dangerous calls such as open, eval, or exec.",
            )),
        }
    }
}

fn check_loop_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Loop {
            continue;
        }
        let Some(binding) = node.loop_node.as_ref() else {
            continue;
        };
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "loop_ok",
                Some(node.id.clone()),
                format!("Loop node {} passed configuration validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_loop",
                Some(node.id.clone()),
                format!("Loop node {} is invalid: {error}", node.id),
                "Fix items_path, max_iterations, and the selected action binding.",
            )),
        }
        if binding.action_kind == crate::workflow_loop::LoopActionKind::Code
            && let Some(code) = &binding.code
        {
            match crate::workflow_code::validate_script(&code.script, code.timeout_ms()) {
                Ok(()) => checks.push(pass(
                    "loop_code_ast_ok",
                    Some(node.id.clone()),
                    format!("Loop node {} code action passed AST safety validation.", node.id),
                    "No action needed.",
                )),
                Err(error) => checks.push(fail(
                    "unsafe_code_script",
                    Some(node.id.clone()),
                    format!("Loop node {} code action failed AST validation: {error}", node.id),
                    "Remove blocked imports, dunder attributes, and dangerous calls such as open, eval, or exec.",
                )),
            }
        }
    }
}

fn check_media_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Media {
            continue;
        }
        let Some(binding) = node.media.as_ref() else {
            continue;
        };
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "media_ok",
                Some(node.id.clone()),
                format!("Media node {} passed file extraction validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_media",
                Some(node.id.clone()),
                format!("Media node {} is invalid: {error}", node.id),
                "Fix file_id, mode, max_chars, and knowledge_collection in the inspector.",
            )),
        }
    }
}

fn check_guardrail_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Guardrail {
            continue;
        }
        let Some(binding) = node.guardrail.as_ref() else {
            continue;
        };
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "guardrail_ok",
                Some(node.id.clone()),
                format!("Guardrail node {} passed policy validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_guardrail",
                Some(node.id.clone()),
                format!("Guardrail node {} is invalid: {error}", node.id),
                "Fix blocked_patterns, required_patterns, max_length, and action in the inspector.",
            )),
        }
        for pattern in binding
            .blocked_patterns
            .iter()
            .chain(binding.required_patterns.iter())
        {
            if pattern.chars().any(|ch| {
                matches!(
                    ch,
                    '.' | '*'
                        | '+'
                        | '?'
                        | '^'
                        | '$'
                        | '['
                        | ']'
                        | '('
                        | ')'
                        | '|'
                        | '{'
                        | '}'
                        | '\\'
                )
            }) && crate::workflow_guardrail::compile_regex(pattern).is_err()
            {
                checks.push(fail(
                    "invalid_guardrail_regex",
                    Some(node.id.clone()),
                    format!(
                        "Guardrail node {} has an invalid regex pattern: {pattern}",
                        node.id
                    ),
                    "Fix or remove the invalid blocked_patterns / required_patterns regex.",
                ));
            }
        }
    }
}

fn check_notify_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Notify {
            continue;
        }
        let Some(binding) = node.notify.as_ref() else {
            continue;
        };
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "notify_ok",
                Some(node.id.clone()),
                format!("Notify node {} passed channel validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_notify",
                Some(node.id.clone()),
                format!("Notify node {} is invalid: {error}", node.id),
                "Fix channel, title, message, env var names, and chat_id in the inspector.",
            )),
        }
        if binding.channel.external()
            && !binding.dry_run
            && !crate::workflow_notify::notify_env_ready(binding)
        {
            let env_name = if binding.channel == crate::workflow_notify::NotifyChannel::Telegram {
                binding.bot_token_env.as_deref().unwrap_or("bot_token_env")
            } else if binding.channel == crate::workflow_notify::NotifyChannel::Email {
                binding.smtp_url_env.as_deref().unwrap_or("smtp_url_env")
            } else {
                binding
                    .webhook_url_env
                    .as_deref()
                    .unwrap_or("webhook_url_env")
            };
            checks.push(check(
                "warn",
                "notify_env_missing",
                Some(node.id.clone()),
                format!(
                    "Notify node {} is live on {} without {} set in the environment.",
                    node.id,
                    binding.channel.as_str(),
                    env_name
                ),
                "Set the named environment variable, or keep dry_run enabled until the destination is configured.",
            ));
        }
    }
}

fn check_web_extract_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::WebExtract {
            continue;
        }
        let Some(binding) = node.web_extract.as_ref() else {
            continue;
        };
        if !binding.has_source() {
            checks.push(check(
                "warn",
                "web_extract_source_missing",
                Some(node.id.clone()),
                format!(
                    "Web extract node {} has neither url nor html_input configured.",
                    node.id
                ),
                "Set a URL template or paste inline HTML in the inspector.",
            ));
            continue;
        }
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "web_extract_ok",
                Some(node.id.clone()),
                format!(
                    "Web extract node {} passed source and timeout validation.",
                    node.id
                ),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_web_extract",
                Some(node.id.clone()),
                format!("Web extract node {} is invalid: {error}", node.id),
                "Fix url, html_input, mode, selector, max_chars, and timeout_s in the inspector.",
            )),
        }
    }
}

fn check_data_table_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::DataTable {
            continue;
        }
        let Some(binding) = node.data_table.as_ref() else {
            continue;
        };
        if binding.table_name.trim().is_empty() {
            checks.push(check(
                "warn",
                "data_table_name_missing",
                Some(node.id.clone()),
                format!("Data table node {} has an empty table_name.", node.id),
                "Set a workspace table name in the inspector.",
            ));
            continue;
        }
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "data_table_ok",
                Some(node.id.clone()),
                format!(
                    "Data table node {} passed table name and operation validation.",
                    node.id
                ),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_data_table",
                Some(node.id.clone()),
                format!("Data table node {} is invalid: {error}", node.id),
                "Fix table_name, operation, key_field, record_template, filters, and limit in the inspector.",
            )),
        }
    }
}

fn check_cache_nodes(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        if node.kind != NodeKind::Cache {
            continue;
        }
        let Some(binding) = node.cache.as_ref() else {
            continue;
        };
        match binding.validate() {
            Ok(()) => checks.push(pass(
                "cache_ok",
                Some(node.id.clone()),
                format!("Cache node {} passed namespace and TTL validation.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "invalid_cache",
                Some(node.id.clone()),
                format!("Cache node {} is invalid: {error}", node.id),
                "Fix mode, namespace, key_template, value_template, and ttl_seconds in the inspector.",
            )),
        }
    }
}

fn check_output_schemas(graph: &Workflow, checks: &mut Vec<PreflightCheck>) {
    for node in &graph.nodes {
        let Some(schema) = node.output_schema.as_ref() else {
            if node.repair_on_invalid {
                checks.push(fail(
                    "repair_without_schema",
                    Some(node.id.clone()),
                    format!(
                        "Node {} enables repair_on_invalid without an output_schema.",
                        node.id
                    ),
                    "Add a Structured JSON Output Schema or turn repair_on_invalid off.",
                ));
            }
            continue;
        };
        match crate::workflow_output_schema::validate_schema_syntax(schema) {
            Ok(()) => checks.push(pass(
                "output_schema_ok",
                Some(node.id.clone()),
                format!("Node {} output_schema is valid.", node.id),
                "No action needed.",
            )),
            Err(error) => checks.push(fail(
                "malformed_output_schema",
                Some(node.id.clone()),
                format!("Node {} has a malformed output_schema: {error}", node.id),
                "Use a field-to-type map or a JSON Schema object with properties and required keys.",
            )),
        }
    }
}

fn pass(
    code: &str,
    node_id: Option<String>,
    message: impl Into<String>,
    remediation: &str,
) -> PreflightCheck {
    check("pass", code, node_id, message, remediation)
}

fn fail(
    code: &str,
    node_id: Option<String>,
    message: impl Into<String>,
    remediation: &str,
) -> PreflightCheck {
    check("fail", code, node_id, message, remediation)
}

fn check(
    severity: &str,
    code: &str,
    node_id: Option<String>,
    message: impl Into<String>,
    remediation: &str,
) -> PreflightCheck {
    PreflightCheck {
        severity: severity.into(),
        code: code.into(),
        node_id,
        message: message.into(),
        remediation: remediation.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_providers::ProviderDraft;
    use serde_json::json;

    #[test]
    fn nested_router_references_include_default_and_rules() {
        let node: Node = serde_json::from_value(json!({
            "id": "loop", "kind": "loop",
            "loop": {
                "items_path": "items", "action_kind": "router",
                "router": {
                    "strategy": "content_route",
                    "provider_chain": ["chain-model"],
                    "default_provider_id": "fallback-model",
                    "rules": [{"pattern": "hello", "provider_id": "rule-model"}]
                }
            }
        }))
        .unwrap();
        assert_eq!(
            referenced_providers(&node),
            ["chain-model", "fallback-model", "rule-model"]
        );
    }

    #[test]
    fn workflow_preflight_refuses_acp_but_skips_disabled_nodes() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let draft: ProviderDraft = serde_json::from_value(json!({
            "id": "test-harness", "name": "Test harness", "kind": "acp",
            "classification": "standard", "locality": "local",
            "model_id": "harness", "enabled": true
        }))
        .unwrap();
        store.create_model_provider(draft, "test", 1).unwrap();
        let mut graph: Workflow = serde_json::from_value(json!({
            "schema_version": 32, "id": "test-graph", "name": "Test graph",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "ask", "kind": "llm",
                 "model": {"provider_id": "test-harness", "prompt": "Hello"}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}]
        }))
        .unwrap();
        let mut checks = Vec::new();
        check_providers(&store, &graph, &mut checks).unwrap();
        assert!(checks.iter().any(|check| {
            check.code == "provider_acp_unsupported"
                && check.severity == "fail"
                && check.node_id.as_deref() == Some("ask")
        }));
        graph.nodes[1].disabled = true;
        checks.clear();
        check_providers(&store, &graph, &mut checks).unwrap();
        assert!(checks.is_empty());
    }
}
