//! Opt-in item envelopes with links to the preceding node and output port.
use crate::model::{
    Error, MAX_PAYLOAD_BYTES, Node, NodeKind, Payload, Result, Workflow, validate_payload,
};
use crate::ports::{Failure, NodeExecutor};
use crate::sqlite::decode;
use crate::workflow_conditions::Port;
use crate::workflow_switch::ItemSwitchRouting;
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_ITEMS: usize = 256;
const MAX_PREVIEW_ITEMS: usize = 16;
const ITEM_SCHEMA_VERSION: u32 = 32;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Link {
    node: String,
    port: String,
    index: usize,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct LineagePreview {
    total: usize,
    items: Vec<LineageItem>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct LineageItem {
    port: String,
    index: usize,
    paired: Vec<Link>,
}

pub(crate) fn lineage_preview(output: &Payload) -> Option<LineagePreview> {
    let batch = output.get("items")?.as_array()?;
    let mut counters = BTreeMap::<&str, usize>::new();
    let mut items = Vec::with_capacity(batch.len().min(MAX_PREVIEW_ITEMS));
    for item in batch.iter().take(MAX_PREVIEW_ITEMS) {
        let port = item.get("port").and_then(Value::as_str).unwrap_or("main");
        let index = counters.entry(port).or_default();
        let paired = serde_json::from_value(item.get("paired")?.clone()).ok()?;
        items.push(LineageItem {
            port: port.into(),
            index: *index,
            paired,
        });
        *index += 1;
    }
    Some(LineagePreview {
        total: batch.len(),
        items,
    })
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    json: Payload,
    paired: Vec<Link>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    port: Option<Port>,
}

pub(crate) fn validate_workflow(workflow: &Workflow) -> Result<()> {
    for node in &workflow.nodes {
        if !workflow.item_mode
            && node
                .switch
                .as_ref()
                .is_some_and(|switch| switch.item_routing.is_some())
        {
            return Err(Error::Invalid(
                "switch item routing requires item mode".into(),
            ));
        }
        if node
            .http
            .as_ref()
            .is_some_and(|binding| binding.max_mutating_items.is_some())
            && (!workflow.item_mode || node.execute_once)
        {
            return Err(Error::Invalid(
                "max_mutating_items requires item mode with Execute Once turned off".into(),
            ));
        }
        if (node.execute_once || node.always_output_data)
            && (!workflow.item_mode || crate::workflow_nodes::node_is_root(node.kind))
        {
            return Err(Error::Invalid(
                "Execute Once and Always Output Data require an item-mode action node".into(),
            ));
        }
    }
    if !workflow.item_mode {
        return Ok(());
    }
    if workflow.schema_version < ITEM_SCHEMA_VERSION {
        return Err(Error::Invalid(
            "item mode requires workflow schema 32 or later".into(),
        ));
    }
    let plan = crate::permission::is_plan(crate::permission::workflow_mode(workflow));
    for node in &workflow.nodes {
        if crate::permission::is_plan(crate::permission::effective_mode(workflow, node)) != plan {
            return Err(Error::Invalid(
                "item mode requires a uniformly planned or executable workflow".into(),
            ));
        }
        // Until the corresponding adapters exist, another node must not
        // silently consume a batch as one payload or repeat an external effect.
        if !matches!(
            node.kind,
            NodeKind::Manual
                | NodeKind::Trigger
                | NodeKind::Set
                | NodeKind::Join
                | NodeKind::Condition
                | NodeKind::Switch
                | NodeKind::Batch
                | NodeKind::Code
                | NodeKind::Loop
                | NodeKind::Wait
                | NodeKind::Transform
                | NodeKind::Http
        ) || crate::workflow_pin::is_pinned(node)
            || node.output_schema.is_some()
        {
            return Err(Error::Invalid(format!(
                "node {} is not supported in item mode",
                node.id
            )));
        }
        if node.kind == NodeKind::Transform
            && !node
                .transform
                .as_ref()
                .is_some_and(crate::workflow_transform::supports_item_transform)
        {
            return Err(Error::Invalid(
                "item mode supports local templates and selected item-local transforms".into(),
            ));
        }
        if node.kind == NodeKind::Http && !crate::workflow_http::supports_item_dispatch(node) {
            return Err(Error::Invalid(
                "item-mode HTTP requires GET without a body or an explicit mutating mode (Execute Once or max_mutating_items); pagination and saved files are unavailable".into(),
            ));
        }
        if node.kind == NodeKind::Batch
            && !node
                .item_path
                .as_deref()
                .is_some_and(|path| matches!(path, [only] if only == "items"))
        {
            return Err(Error::Invalid("item mode batch path must be items".into()));
        }
        if node
            .code
            .as_ref()
            .is_some_and(|binding| binding.static_data)
        {
            return Err(Error::Invalid(
                "static data is unavailable on code nodes in item mode".into(),
            ));
        }
        if node.loop_node.as_ref().is_some_and(|binding| {
            !matches!(
                binding.action_kind,
                crate::workflow_loop::LoopActionKind::Template
                    | crate::workflow_loop::LoopActionKind::Code
            ) || !matches!(binding.items_path.as_str(), "" | "items")
                || binding.fallback_items.is_some()
        }) {
            return Err(Error::Invalid(
                "item loops require their input items and a template or code action".into(),
            ));
        }
    }
    Ok(())
}

fn input_values(input: &Payload) -> Result<Option<&[Value]>> {
    let Some(items) = input.get("items") else {
        return Ok(None);
    };
    let items = items
        .as_array()
        .filter(|items| {
            input.len() == 1 && items.len() <= MAX_ITEMS && items.iter().all(Value::is_object)
        })
        .ok_or_else(|| {
            Error::Invalid("item input must be a list of up to 256 JSON objects".into())
        })?;
    Ok(Some(items))
}

pub(crate) fn validate_input(input: &Payload, stop_after: Option<&str>) -> Result<()> {
    if stop_after.is_some() {
        return Err(Error::Invalid(
            "partial execution is not yet supported in item mode".into(),
        ));
    }
    input_values(input)?;
    Ok(())
}

fn pack(items: Vec<Item>) -> Result<Payload> {
    if items.len() > MAX_ITEMS {
        return Err(Error::Invalid("item batch exceeds 256 items".into()));
    }
    let items =
        serde_json::to_value(items).map_err(|_| Error::Invalid("invalid item batch".into()))?;
    let result = Payload::from_iter([("items".into(), items)]);
    validate_payload(&result)?;
    Ok(result)
}

fn unpack(mut payload: Payload) -> Result<Vec<Item>> {
    let items = payload
        .remove("items")
        .ok_or_else(|| Error::Storage("item envelope is missing".into()))?;
    if !payload.is_empty() {
        return Err(Error::Storage("invalid item envelope".into()));
    }
    serde_json::from_value(items).map_err(|_| Error::Storage("invalid item envelope".into()))
}

pub(crate) fn claim_input(
    tx: &Transaction<'_>,
    run: i64,
    node: &Node,
    run_input: &str,
) -> Result<Payload> {
    let mut items = Vec::new();
    if crate::workflow_nodes::node_is_root(node.kind) {
        let input: Payload = decode(run_input)?;
        let input = match input_values(&input)? {
            Some(values) => values
                .iter()
                .map(|value| {
                    value
                        .as_object()
                        .cloned()
                        .ok_or_else(|| Error::Invalid("item must be a JSON object".into()))
                })
                .collect::<Result<Vec<_>>>()?,
            None => vec![input],
        };
        items.extend(input.into_iter().map(|json| Item {
            json,
            paired: Vec::new(),
            port: None,
        }));
    } else {
        let mut sources = tx.prepare(
            "SELECT i.source_id,i.source_port,s.output FROM workflow_inputs i JOIN steps s
               ON s.run_id=i.run_id AND s.node_id=i.source_id
             WHERE i.run_id=?1 AND i.node_id=?2 AND i.state='produced' ORDER BY i.ordinal",
        )?;
        let mut rows = sources.query(params![run, node.id])?;
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let port: String = row.get(1)?;
            let output: String = row.get(2)?;
            let matching = unpack(decode(&output)?)?
                .into_iter()
                .filter(|item| item.port.as_ref().map_or("main", Port::as_str) == port);
            for (index, item) in matching.enumerate() {
                let link = Link {
                    node: source.clone(),
                    port: port.clone(),
                    index,
                };
                if node.item_merge_by_index
                    && let Some(merged) = items.get_mut(index)
                {
                    merged.json.extend(item.json);
                    if !merged.paired.contains(&link) {
                        merged.paired.push(link);
                    }
                } else {
                    items.push(Item {
                        json: item.json,
                        paired: vec![link],
                        port: None,
                    });
                }
            }
        }
    }
    if node.execute_once {
        items.truncate(1);
    }
    // The incoming envelopes are still bounded. An oversized fan-in is sent
    // to the worker as a failed batch rather than clogging the ready queue.
    let items =
        serde_json::to_value(items).map_err(|_| Error::Storage("invalid item batch".into()))?;
    Ok(Payload::from_iter([("items".into(), items)]))
}

pub(crate) fn execute(
    executor: &impl NodeExecutor,
    node: &Node,
    input: Payload,
) -> std::result::Result<Payload, Failure> {
    validate_payload(&input).map_err(|_| Failure::InvalidOutput)?;
    let mut items = unpack(input).map_err(|_| Failure::InvalidOutput)?;
    if items.len() > MAX_ITEMS {
        return Err(Failure::InvalidOutput);
    }
    let discard_unmatched = node.kind == NodeKind::Switch
        && node
            .switch
            .as_ref()
            .is_some_and(|switch| switch.item_routing == Some(ItemSwitchRouting::DiscardUnmatched));
    for item in &mut items {
        item.json = executor.execute(node, std::mem::take(&mut item.json))?;
        match node.kind {
            NodeKind::Condition => {
                let predicate = node.predicate.as_ref().ok_or(Failure::InvalidOutput)?;
                item.port = Some(if predicate.holds(&item.json) {
                    Port::True
                } else {
                    Port::False
                });
            }
            NodeKind::Switch => {
                let binding = node.switch.as_ref().ok_or(Failure::InvalidOutput)?;
                let (branch, matched) = binding.select(&item.json);
                item.port = if discard_unmatched && matched.is_none() {
                    None
                } else {
                    Some(Port::parse(&branch).map_err(|_| Failure::InvalidOutput)?)
                };
            }
            _ => {}
        }
    }
    if discard_unmatched {
        items.retain(|item| item.port.is_some());
    }
    pack(items).map_err(|_| Failure::InvalidOutput)
}

/// Builds an item result without holding replies beyond the storage limit.
pub struct BoundedItemOutput {
    pending: std::vec::IntoIter<Item>,
    items: Vec<Item>,
    encoded_bytes: usize,
    expected: usize,
}

impl BoundedItemOutput {
    pub(crate) fn start(input: &Payload) -> Result<(Vec<Payload>, Self)> {
        validate_payload(input)?;
        let mut items = unpack(input.clone())?;
        if items.len() > MAX_ITEMS {
            return Err(Error::Invalid("item batch exceeds 256 items".into()));
        }
        let inputs: Vec<Payload> = items
            .iter_mut()
            .map(|item| std::mem::take(&mut item.json))
            .collect();
        let expected = inputs.len();
        Ok((
            inputs,
            Self {
                items: Vec::with_capacity(items.len()),
                pending: items.into_iter(),
                encoded_bytes: br#"{"items":[]}"#.len(),
                expected,
            },
        ))
    }

    pub fn push(&mut self, output: Payload) -> Result<()> {
        let mut item = self
            .pending
            .next()
            .ok_or_else(|| Error::Storage("item output count exceeds dispatched inputs".into()))?;
        item.json = output;
        // Count the whole item, including its port and paired links. Compact
        // JSON inserts only a comma between consecutive items of the array.
        let length = serde_json::to_vec(&item)
            .map_err(|_| Error::Invalid("invalid item output".into()))?
            .len();
        let total = self.encoded_bytes + length + usize::from(!self.items.is_empty());
        if total > MAX_PAYLOAD_BYTES {
            return Err(Error::Invalid(
                "item results exceed the 64 KiB batch output limit".into(),
            ));
        }
        self.encoded_bytes = total;
        self.items.push(item);
        Ok(())
    }

    pub fn finish(self) -> Result<Payload> {
        if self.items.len() != self.expected {
            return Err(Error::Storage(
                "item output count differs from dispatched inputs".into(),
            ));
        }
        pack(self.items)
    }
}

pub(crate) fn transform(
    input: &Payload,
    mut apply: impl FnMut(&Payload) -> Result<Payload>,
) -> Result<Payload> {
    let (inputs, mut output) = BoundedItemOutput::start(input)?;
    for item in &inputs {
        output.push(apply(item)?)?;
    }
    output.finish()
}

pub(crate) fn ensure_output(
    node: &Node,
    input: Option<&Payload>,
    output: &mut Payload,
) -> Result<()> {
    if node.always_output_data
        && output
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
    {
        let paired = if node
            .switch
            .as_ref()
            .is_some_and(|switch| switch.item_routing.is_some())
        {
            let input =
                input.ok_or_else(|| Error::Storage("switch item input is missing".into()))?;
            let mut seen = BTreeSet::new();
            unpack(input.clone())?
                .into_iter()
                .flat_map(|item| item.paired)
                .filter(|link| seen.insert(link.clone()))
                .collect()
        } else {
            Vec::new()
        };
        *output = pack(vec![Item {
            json: Payload::new(),
            paired,
            port: primary_port(node)?,
        }])?;
    }
    Ok(())
}

fn primary_port(node: &Node) -> Result<Option<Port>> {
    match node.kind {
        NodeKind::Condition => Ok(Some(Port::True)),
        NodeKind::Switch => {
            let binding = node
                .switch
                .as_ref()
                .ok_or_else(|| Error::Invalid("switch binding is missing".into()))?;
            let branch = if binding.item_routing.is_some() {
                &binding
                    .rules
                    .first()
                    .ok_or_else(|| Error::Invalid("switch requires a first rule".into()))?
                    .branch
            } else {
                &binding.default_branch
            };
            Ok(Some(Port::parse(branch)?))
        }
        _ => Ok(None),
    }
}

pub(crate) fn continued_output(
    node: &Node,
    input: &Payload,
    failure: &str,
    routed: bool,
) -> Result<Payload> {
    let mut details = Payload::from_iter([
        ("error".into(), Value::Bool(true)),
        (
            "error_code".into(),
            Value::String(crate::workflow_resilience::redact_summary(failure)),
        ),
    ]);
    let port = if routed {
        details.insert("routed_port".into(), Value::String("error".into()));
        Some(Port::parse("error")?)
    } else {
        details.insert("continued".into(), Value::Bool(true));
        primary_port(node)?
    };
    // A rejected batch may itself exceed the storage bound. Preserve its
    // failure without attempting to write the same oversized payload again.
    if let Ok(mut items) = unpack(input.clone())
        && !items.is_empty()
        && items.len() <= MAX_ITEMS
    {
        for item in &mut items {
            item.json.extend(details.clone());
            item.port.clone_from(&port);
        }
        if let Ok(output) = pack(items) {
            return Ok(output);
        }
    }
    pack(vec![Item {
        json: details,
        paired: Vec::new(),
        port,
    }])
}

pub(crate) fn resolved_ports(node: &Node, output: &Payload) -> Result<Vec<Port>> {
    let switch = match node.kind {
        NodeKind::Condition => None,
        NodeKind::Switch => Some(
            node.switch
                .as_ref()
                .ok_or_else(|| Error::Invalid("switch binding is missing".into()))?
                .branches(),
        ),
        _ => return Ok(vec![Port::Main]),
    };
    let mut ports = Vec::new();
    for item in unpack(output.clone())? {
        let port = item
            .port
            .filter(|port| match &switch {
                Some(branches) => branches.iter().any(|branch| branch == port.as_str()),
                None => matches!(port, Port::True | Port::False),
            })
            .ok_or_else(|| Error::Invalid("item has no declared branch port".into()))?;
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(ports)
}

/// Send plain objects to code and local loops; the runtime owns the links.
pub(crate) fn local_action_input(input: &Payload) -> Result<Payload> {
    let items = unpack(input.clone())?;
    Ok(Payload::from_iter([(
        "items".into(),
        Value::Array(
            items
                .into_iter()
                .map(|item| Value::Object(item.json))
                .collect(),
        ),
    )]))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalResult {
    pub json: Payload,
    #[serde(default)]
    pub sources: Option<Vec<usize>>,
}

pub(crate) fn finish_local_action(input: &Payload, results: Vec<LocalResult>) -> Result<Payload> {
    if results.len() > MAX_ITEMS {
        return Err(Error::Invalid("item batch exceeds 256 items".into()));
    }
    let input = unpack(input.clone())?;
    let same_count = input.len() == results.len();
    let items = results
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            let sources = match result.sources {
                Some(sources) => sources,
                None if same_count => vec![index],
                None => {
                    return Err(Error::Invalid(
                        "item output needs source indexes when its count changes".into(),
                    ));
                }
            };
            let mut seen = BTreeSet::new();
            let mut linked = BTreeSet::new();
            let mut paired = Vec::new();
            for source in sources {
                let original = input.get(source).ok_or_else(|| {
                    Error::Invalid("item source index is outside the input batch".into())
                })?;
                if !seen.insert(source) {
                    return Err(Error::Invalid(
                        "an item source index can only appear once".into(),
                    ));
                }
                for link in &original.paired {
                    if linked.insert(link) {
                        paired.push(link.clone());
                    }
                }
            }
            Ok(Item {
                json: result.json,
                paired,
                port: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    pack(items)
}

#[cfg(test)]
mod size_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bounded_output_applies_the_exact_cap_with_lineage() {
        let input = Payload::from_iter([(
            "items".into(),
            json!([{"json": {}, "paired": [{"node": "predecessor", "port": "main", "index": 17}]}]),
        )]);
        let response = |size| Payload::from_iter([("data".into(), json!("z".repeat(size)))]);
        let (_, mut baseline) = BoundedItemOutput::start(&input).unwrap();
        baseline.push(response(0)).unwrap();
        let overhead = serde_json::to_vec(&baseline.finish().unwrap())
            .unwrap()
            .len();

        let (_, mut exact) = BoundedItemOutput::start(&input).unwrap();
        exact.push(response(MAX_PAYLOAD_BYTES - overhead)).unwrap();
        assert_eq!(
            serde_json::to_vec(&exact.finish().unwrap()).unwrap().len(),
            MAX_PAYLOAD_BYTES
        );

        let body = response(MAX_PAYLOAD_BYTES - overhead + 1);
        assert!(validate_payload(&body).is_ok());
        let (_, mut oversized) = BoundedItemOutput::start(&input).unwrap();
        assert!(matches!(oversized.push(body), Err(Error::Invalid(_))));
        assert!(oversized.finish().is_err());
    }

    #[test]
    fn transform_stops_after_the_aggregate_output_bound() {
        let input = Payload::from_iter([(
            "items".into(),
            json!([
                {"json": {}, "paired": []},
                {"json": {}, "paired": []},
                {"json": {}, "paired": []}
            ]),
        )]);
        let expansion = Payload::from_iter([("data".into(), json!("a".repeat(40_000)))]);
        let mut processed = 0;
        let result = transform(&input, |_| {
            processed += 1;
            Ok(expansion.clone())
        });
        assert!(matches!(result, Err(Error::Invalid(_))));
        assert_eq!(processed, 2);
    }
}
