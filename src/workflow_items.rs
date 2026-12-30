//! Opt-in item envelopes with links to the preceding node and output port.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, validate_payload};
use crate::ports::{Failure, NodeExecutor};
use crate::sqlite::decode;
use crate::workflow_conditions::Port;
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_ITEMS: usize = 256;
const MAX_PREVIEW_ITEMS: usize = 16;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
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
    if !workflow.item_mode {
        return Ok(());
    }
    if workflow.schema_version != crate::model::MAX_SCHEMA {
        return Err(Error::Invalid(
            "item mode requires the current workflow schema".into(),
        ));
    }
    for node in &workflow.nodes {
        // Until the corresponding adapters exist, another node must not
        // silently consume a batch as one payload or repeat an external effect.
        if !matches!(
            node.kind,
            NodeKind::Manual
                | NodeKind::Trigger
                | NodeKind::Set
                | NodeKind::Join
                | NodeKind::Condition
                | NodeKind::Batch
        ) || node.disabled
            || crate::workflow_pin::is_pinned(node)
            || node.output_schema.is_some()
            || node.on_error.is_some()
            || crate::permission::is_plan(crate::permission::effective_mode(workflow, node))
        {
            return Err(Error::Invalid(format!(
                "node {} is not supported in item mode",
                node.id
            )));
        }
        if node.kind == NodeKind::Batch
            && !node
                .item_path
                .as_deref()
                .is_some_and(|path| matches!(path, [only] if only == "items"))
        {
            return Err(Error::Invalid("item mode batch path must be items".into()));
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
                    merged.paired.push(link);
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
    for item in &mut items {
        item.json = executor.execute(node, std::mem::take(&mut item.json))?;
        if node.kind == NodeKind::Condition {
            let predicate = node.predicate.as_ref().ok_or(Failure::InvalidOutput)?;
            item.port = Some(if predicate.holds(&item.json) {
                Port::True
            } else {
                Port::False
            });
        }
    }
    pack(items).map_err(|_| Failure::InvalidOutput)
}

pub(crate) fn resolved_ports(node: &Node, output: &Payload) -> Result<Vec<Port>> {
    if node.kind != NodeKind::Condition {
        return Ok(vec![Port::Main]);
    }
    let mut ports = Vec::with_capacity(2);
    for item in unpack(output.clone())? {
        let port = item
            .port
            .filter(|port| matches!(port, Port::True | Port::False))
            .ok_or_else(|| Error::Invalid("conditional item has no branch port".into()))?;
        if !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(ports)
}
