//! Opt-in item envelopes with links to the preceding node and output port.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, validate_payload};
use crate::ports::{Failure, NodeExecutor};
use crate::sqlite::decode;
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_ITEMS: usize = 256;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Link {
    node: String,
    port: String,
    index: usize,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Item {
    json: Payload,
    paired: Vec<Link>,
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
            NodeKind::Manual | NodeKind::Trigger | NodeKind::Set | NodeKind::Join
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
            for (index, item) in unpack(decode(&output)?)?.into_iter().enumerate() {
                items.push(Item {
                    json: item.json,
                    paired: vec![Link {
                        node: source.clone(),
                        port: port.clone(),
                        index,
                    }],
                });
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
    }
    pack(items).map_err(|_| Failure::InvalidOutput)
}
