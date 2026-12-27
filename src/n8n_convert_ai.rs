//! n8n's AI nodes (its `langchain` package). An agent or a chain, with the
//! model, tools and memory connected under it, becomes one `llm` node,
//! or an `agent` when it has a supported calculator tool.
use super::{Expr, Notes, Piece, fits, keep_placeholder, read_expression};
use crate::model_providers::contains_secret_material;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The provider written when none here serves the model n8n used: the
/// built-in one, which every installation has.
pub const PLACE_PROVIDER: &str = "llama-local";
/// The longest prompt an `llm` node takes.
const MAX_PROMPT: usize = 4_096;
const MAX_NAMED: usize = 5;

/// The model providers a converted AI node may point at.
#[derive(Clone, Debug, Default)]
pub struct Models {
    /// Write this provider on every AI node.
    pub chosen: Option<String>,
    /// The providers here and the model each one serves: (provider id, model id).
    pub known: Vec<(String, String)>,
}

/// What n8n connected under its AI nodes: a model, tools, a memory. Such a
/// node has no place in the flow; it belongs to the node it is connected to.
pub(super) struct Attached<'a> {
    under: BTreeMap<&'a str, Vec<(&'a str, &'a Value)>>,
    subs: BTreeSet<&'a str>,
}

impl<'a> Attached<'a> {
    pub(super) fn read(source: &'a Value, nodes: &'a [Value]) -> Self {
        let by_name: BTreeMap<&str, &Value> = nodes
            .iter()
            .filter_map(|node| Some((node.get("name")?.as_str()?, node)))
            .collect();
        let mut under: BTreeMap<&str, Vec<(&str, &Value)>> = BTreeMap::new();
        let mut subs = BTreeSet::new();
        let connections = source.get("connections").and_then(Value::as_object);
        for (name, outputs) in connections.into_iter().flatten() {
            let (Some(node), Some(outputs)) = (by_name.get(name.as_str()), outputs.as_object())
            else {
                continue;
            };
            // A node that also has an ordinary output stays in the flow.
            let flows = outputs
                .get("main")
                .and_then(Value::as_array)
                .is_some_and(|groups| {
                    groups
                        .iter()
                        .any(|group| group.as_array().is_some_and(|g| !g.is_empty()))
                });
            if flows {
                continue;
            }
            for (kind, groups) in outputs.iter().filter(|(kind, _)| kind.starts_with("ai_")) {
                let targets = groups
                    .as_array()
                    .into_iter()
                    .flatten()
                    .flat_map(|group| group.as_array().into_iter().flatten());
                for parent in targets.filter_map(|target| target.get("node")?.as_str()) {
                    under.entry(parent).or_default().push((kind.as_str(), node));
                    subs.insert(name.as_str());
                }
            }
        }
        Self { under, subs }
    }

    pub(super) fn is_sub(&self, name: &str) -> bool {
        self.subs.contains(name)
    }

    fn of(&self, name: &str) -> &[(&'a str, &'a Value)] {
        self.under.get(name).map_or(&[], Vec::as_slice)
    }
}

/// A text parameter as a template, when it is one this converter reads.
fn template(value: Option<&Value>) -> Option<String> {
    match read_expression(value?) {
        Expr::Unknown => None,
        read => read.template().filter(|text| !text.trim().is_empty()),
    }
}

/// The model a node names: `model`, `modelName` or `modelId`, as a text or
/// as n8n's `{ "value": … }` picker.
fn model_of(parameters: &Value) -> Option<String> {
    ["model", "modelName", "modelId"]
        .iter()
        .filter_map(|key| parameters.get(key))
        .filter_map(|value| value.as_str().or_else(|| value.get("value")?.as_str()))
        .map(|name| name.strip_prefix("models/").unwrap_or(name))
        .find(|name| {
            !name.is_empty()
                && name.len() <= 128
                && !name.starts_with('=')
                && !name.contains('`')
                && !contains_secret_material(name)
        })
        .map(str::to_owned)
}

fn short(kind: &str) -> &str {
    kind.rsplit('.').next().unwrap_or(kind)
}

fn kind_of(node: &Value) -> &str {
    short(node.get("type").and_then(Value::as_str).unwrap_or("node"))
}

/// The names of some nodes, for a note: the first few, then how many more.
fn named(nodes: &[&Value]) -> String {
    let mut names = nodes
        .iter()
        .take(MAX_NAMED)
        .filter_map(|node| node.get("name")?.as_str())
        .filter(|name| name.len() <= 64 && !contains_secret_material(name))
        .collect::<Vec<_>>()
        .join(", ");
    if nodes.len() > MAX_NAMED {
        names.push_str(&format!(", and {} more", nodes.len() - MAX_NAMED));
    }
    names
}

/// What the node asks the model, and what it tells it first.
struct Asked {
    prompt: Option<String>,
    system: Vec<String>,
    /// Where n8n wrote the reply, kept so that later steps find it.
    output: &'static str,
    left_out: Vec<&'static str>,
}

/// The prompt of an agent or a chain: the text written on the node, or the
/// one n8n fills in by itself, which an export leaves out. That default is
/// the chat message, under a name that changed with the node's version.
fn prompt_of(kind: &str, parameters: &Value, version: f64, chat: bool) -> Option<String> {
    let written = parameters.get("text").or_else(|| parameters.get("prompt"));
    let mode = parameters.get("promptType").and_then(Value::as_str);
    let prompt = match (written, mode) {
        (Some(text), _) => template(Some(text))?,
        (None, Some("define")) => return None,
        (None, Some("guardrails")) => "{{input.guardrailsInput}}".to_owned(),
        (None, _) if kind == "chainLlm" && version < 1.05 => "{{input.input}}".to_owned(),
        (None, _) if kind == "chainLlm" && version < 1.25 => "{{input.chat_input}}".to_owned(),
        (None, _) => "{{input.chatInput}}".to_owned(),
    };
    // A chat thread and a published app send the message as `prompt`.
    Some(if chat && prompt == "{{input.chatInput}}" {
        "{{input.prompt}}".to_owned()
    } else {
        prompt
    })
}

fn asked(kind: &str, parameters: &Value, version: f64, chat: bool) -> Option<Asked> {
    let mut asked = Asked {
        prompt: None,
        system: Vec::new(),
        output: "output",
        left_out: Vec::new(),
    };
    match kind {
        "agent" => {
            asked.prompt = prompt_of(kind, parameters, version, chat);
            if let Some(system) = parameters.pointer("/options/systemMessage") {
                match template(Some(system)) {
                    Some(text) => asked.system.push(text),
                    None => asked.left_out.push("the system message"),
                }
            }
        }
        "chainLlm" => {
            asked.prompt = prompt_of(kind, parameters, version, chat);
            asked.output = "text";
            let messages = parameters.pointer("/messages/messageValues");
            for message in messages.and_then(Value::as_array).into_iter().flatten() {
                let system = message
                    .get("type")
                    .and_then(Value::as_str)
                    .is_none_or(|kind| kind.starts_with("System"));
                match template(message.get("message")).filter(|_| system) {
                    Some(text) => asked.system.push(text),
                    None => asked.left_out.push("a message of the chain"),
                }
            }
        }
        "openAi" => {
            let text = |key: &str, wanted: &str| {
                parameters
                    .get(key)
                    .and_then(Value::as_str)
                    .is_none_or(|value| value == wanted)
            };
            if !text("resource", "text") || !text("operation", "message") {
                return None;
            }
            asked.output = "content";
            let mut prompts = Vec::new();
            let messages = parameters.pointer("/messages/values");
            for message in messages.and_then(Value::as_array).into_iter().flatten() {
                let role = message
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("user");
                match (role, template(message.get("content"))) {
                    ("system", Some(text)) => asked.system.push(text),
                    ("user", Some(text)) => prompts.push(text),
                    _ => asked.left_out.push("a message"),
                }
            }
            asked.prompt = (!prompts.is_empty()).then(|| prompts.join("\n\n"));
        }
        _ => return None,
    }
    Some(asked)
}

/// An n8n AI node as an `llm` or a bounded-tool `agent` node. `None` for a node that is not one of the
/// AI nodes read here; a placeholder, with the reason, for one that is but
/// cannot be written.
pub(super) fn convert(
    kind: &str,
    id: &str,
    source: &Value,
    attached: &Attached,
    models: &Models,
    chat: bool,
    pending: &mut Vec<Value>,
) -> Option<Piece> {
    if !kind.contains("langchain") {
        return None;
    }
    let empty = json!({});
    let parameters = source.get("parameters").unwrap_or(&empty);
    let name = source.get("name").and_then(Value::as_str).unwrap_or(id);
    // An export always names the version; without one, read the node as the newest.
    let version = source
        .get("typeVersion")
        .and_then(Value::as_f64)
        .unwrap_or(f64::MAX);
    let asked = asked(short(kind), parameters, version, chat)?;
    let mut notes = Notes {
        name,
        kind,
        pending,
    };
    let Some(prompt) = asked.prompt else {
        notes.add("AI node kept as a pass-through: its prompt is empty or an expression this converter does not read; write the prompt on an llm node");
        return Some(keep_placeholder(id, short(kind)));
    };
    let prompt = asked
        .system
        .iter()
        .chain([&prompt])
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n\n");
    if prompt.len() > MAX_PROMPT {
        notes.add("AI node kept as a pass-through: its prompt and system message are longer than the 4,096 characters an llm node takes");
        return Some(keep_placeholder(id, short(kind)));
    }

    let under = attached.of(name);
    let of = |wanted: &str| {
        under
            .iter()
            .filter(|(kind, _)| *kind == wanted)
            .map(|(_, node)| *node)
            .collect::<Vec<_>>()
    };
    // The model: the node's own, or the one of the model connected under it.
    let connected = of("ai_languageModel");
    let model = model_of(parameters)
        .map(|model| (model, short(kind)))
        .or_else(|| {
            connected
                .iter()
                .find_map(|node| Some((model_of(node.get("parameters")?)?, kind_of(node))))
        });
    let serves = |model: &str| models.known.iter().find(|(_, served)| served == model);
    let used = match &model {
        Some((model, from)) => format!("n8n used the model `{model}` ({from})"),
        None if connected.is_empty() => "no model was connected in n8n".to_owned(),
        None => "the model n8n used could not be read".to_owned(),
    };
    let provider = match (
        &models.chosen,
        model.as_ref().and_then(|(model, _)| serves(model)),
    ) {
        (Some(chosen), _) => {
            notes.add(&format!(
                "{used}; the provider `{chosen}` was written, as asked"
            ));
            chosen.clone()
        }
        (None, Some((provider, _))) => {
            notes.add(&format!(
                "{used}; the provider `{provider}`, which serves that model here, was written"
            ));
            provider.clone()
        }
        (None, None) => {
            notes.add(&format!("{used}; no provider here serves it: `{PLACE_PROVIDER}` was written as its place, pick the provider on the node"));
            PLACE_PROVIDER.to_owned()
        }
    };

    // The Calculator sub-node has no external credentials or side effects.
    // Do not infer permission to use general MCP, web or shell tools from
    // any attached tool definition.
    let tools = of("ai_tool");
    let is_calculator = |node: &Value| {
        kind == "@n8n/n8n-nodes-langchain.agent"
            && node.get("type").and_then(Value::as_str)
                == Some("@n8n/n8n-nodes-langchain.toolCalculator")
            && matches!(node.get("disabled"), None | Some(Value::Bool(false)))
    };
    let supports_calculator = tools.iter().any(|node| is_calculator(node));
    let node = if supports_calculator {
        json!({ "id": id, "kind": "agent",
            "agent": { "provider_id": provider, "prompt": prompt,
                "output_field": asked.output, "allowed_tools": ["calculator"] } })
    } else {
        json!({ "id": id, "kind": "llm",
            "model": { "provider_id": provider, "prompt": prompt, "output_field": asked.output } })
    };
    if !fits(&node) {
        notes.add("AI node kept as a pass-through: its prompt is not accepted by the selected Reddington node; rebuild it in the node editor");
        return Some(keep_placeholder(id, short(kind)));
    }

    if !asked.system.is_empty() {
        notes.add("the system message was written at the start of the prompt");
    }
    for part in asked.left_out.iter().collect::<BTreeSet<_>>() {
        notes.add(&format!("{part} was left out: it is not a text this converter reads, or not one sent as the prompt"));
    }
    match asked.output {
        "content" => {
            notes.add("the reply is written to `content`; n8n had it under `message.content`")
        }
        output => notes.add(&format!(
            "the reply is written to `{output}`, where n8n wrote it"
        )),
    }
    if supports_calculator {
        notes.add("the attached Calculator is converted to the explicitly allow-listed native calculator (decimal arithmetic subset, binary64); other tools are not enabled");
        let unsupported: Vec<_> = tools
            .iter()
            .copied()
            .filter(|tool| !is_calculator(tool))
            .collect();
        if !unsupported.is_empty() {
            notes.add(&format!(
                "{} unsupported or disabled tool(s) connected in n8n ({}) are left out",
                unsupported.len(),
                named(&unsupported)
            ));
        }
    } else if !tools.is_empty() {
        notes.add(&format!(
            "{} tool(s) connected in n8n ({}) are not called by an llm node; use an agent node whose profile has them",
            tools.len(),
            named(&tools)
        ));
    }
    if !of("ai_memory").is_empty() {
        notes.add("the chat memory connected in n8n is not carried over; a chat thread here keeps its own history, or add a memory node");
    }
    let other = under
        .iter()
        .map(|(kind, _)| *kind)
        .filter(|kind| !matches!(*kind, "ai_languageModel" | "ai_tool" | "ai_memory"))
        .collect::<BTreeSet<_>>();
    for kind in other {
        notes.add(&format!(
            "what n8n connected as `{}` is not carried over",
            kind.chars().take(32).collect::<String>()
        ));
    }
    Some(Piece::one(node))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_enabled_exact_calculator_attached_to_agent_grants_tool() {
        let converted = |kind: &str, tool: Value, connection: &str| {
            let source = json!({
                "name": "Tool conversion",
                "nodes": [
                    {"name": "Start", "type": "n8n-nodes-base.manualTrigger"},
                    {"name": "Agent", "type": kind, "parameters": {"text": "Calculate"}},
                    tool
                ],
                "connections": {
                    "Start": {"main": [[{"node": "Agent", "type": "main", "index": 0}]]},
                    "Tool": { (connection): [[{"node": "Agent", "type": connection, "index": 0}]]}
                }
            });
            let result = super::super::convert_n8n(&source).unwrap();
            assert_eq!(result["report"]["valid"], true, "{}", result);
            result["workflow"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|node| node["id"] == "agent")
                .unwrap()
                .clone()
        };
        let agent = "@n8n/n8n-nodes-langchain.agent";
        let tool = json!({"name": "Tool", "type": "@n8n/n8n-nodes-langchain.toolCalculator"});
        let mapped = converted(agent, tool.clone(), "ai_tool");
        assert_eq!(mapped["kind"], "agent");
        assert_eq!(mapped["agent"]["allowed_tools"], json!(["calculator"]));
        assert_eq!(mapped["agent"]["output_field"], "output");

        for disabled in [json!(true), json!("false"), Value::Null] {
            let mut node = tool.clone();
            node["disabled"] = disabled;
            assert_eq!(converted(agent, node, "ai_tool")["kind"], "llm");
        }
        let mut spoofed = tool.clone();
        spoofed["type"] = json!("other.toolCalculator");
        assert_eq!(converted(agent, spoofed, "ai_tool")["kind"], "llm");
        assert_eq!(
            converted(agent, tool.clone(), "ai_memory")["kind"],
            "llm"
        );
        assert_eq!(
            converted("@n8n/n8n-nodes-langchain.chainLlm", tool, "ai_tool")["kind"],
            "llm"
        );
    }
}
