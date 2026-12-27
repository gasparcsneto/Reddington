//! N8N-style node output pinning for mock workflow runs.
use crate::model::{Error, MAX_PAYLOAD_BYTES, Node, Payload, Result};
use crate::model_providers::contains_secret_material;
use crate::permission::{effective_mode, is_plan};
use crate::sqlite::{SqliteStore, decode, event, finish_step, revision};
use crate::workflow_resilience::reject_secrets;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value};

pub fn is_pinned(node: &Node) -> bool {
    node.pin_enabled && node.pinned_output.is_some()
}

pub fn validate_node(node: &Node) -> Result<()> {
    if node.pin_enabled && node.pinned_output.is_none() {
        return Err(Error::Invalid(
            "pin_enabled requires a pinned_output payload".into(),
        ));
    }
    if let Some(value) = &node.pinned_output {
        reject_pinned_output(value)?;
        let encoded =
            serde_json::to_vec(value).map_err(|_| Error::Invalid("invalid JSON".into()))?;
        if encoded.len() > MAX_PAYLOAD_BYTES {
            return Err(Error::Invalid("pinned_output exceeds 64 KiB".into()));
        }
    }
    Ok(())
}

pub fn reject_pinned_output(value: &Value) -> Result<()> {
    reject_secrets(value)
        .map_err(|_| Error::Invalid("pinned_output cannot include raw secret material".into()))?;
    let encoded = serde_json::to_string(value).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "pinned_output cannot include raw secret material".into(),
        ));
    }
    Ok(())
}

pub fn pinned_payload(node: &Node) -> Result<Payload> {
    let value = node
        .pinned_output
        .as_ref()
        .ok_or_else(|| Error::Invalid("pinned node is missing pinned_output".into()))?;
    reject_pinned_output(value)?;
    let mut payload = match value {
        Value::Object(map) => map.clone(),
        other => {
            let mut map = Map::new();
            map.insert("value".into(), other.clone());
            map
        }
    };
    payload.insert("pinned".into(), Value::Bool(true));
    crate::model::validate_payload(&payload)?;
    Ok(payload)
}

pub(crate) fn settle_pinned_nodes(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let runs = {
        let mut statement = tx.prepare(
            "SELECT id FROM runs WHERE state IN ('queued','running','waiting_human') ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| row.get::<_, i64>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for run in runs {
        settle_pinned_run(tx, run, now)?;
    }
    Ok(())
}

fn settle_pinned_run(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let (workflow_id, revision_number): (String, i64) = tx.query_row(
        "SELECT workflow_id, revision FROM runs WHERE id=?1",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let workflow = revision(tx, &workflow_id, Some(revision_number))?.workflow;
    for _ in 0..workflow.nodes.len().saturating_mul(2).max(1) {
        let ready = {
            let mut statement = tx.prepare(
                "SELECT node_id FROM steps WHERE run_id=?1 AND state='ready' ORDER BY node_id",
            )?;
            let rows = statement.query_map([run], |row| row.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut settled = false;
        for node_id in ready {
            let Some(node) = workflow.node(&node_id) else {
                continue;
            };
            if !is_pinned(node) {
                continue;
            }
            let mode = effective_mode(&workflow, node);
            if is_plan(mode) {
                continue;
            }
            let output = pinned_payload(node).and_then(|mut output| {
                crate::workflow_output_schema::attach(node, &mut output)?;
                Ok(output)
            });
            crate::workflow_resilience::mark_started(tx, run, &node_id, now)?;
            match output {
                Ok(output) => {
                    finish_step(tx, run, &node_id, &output, now)?;
                    event(tx, run, Some(&node_id), "step.pinned", now)?;
                }
                // Pinned data that cannot be stored fails its own run. Passed
                // up, the error would fail the claim itself, and with it
                // every run of every workflow, for as long as this one waits.
                Err(_) => {
                    crate::sqlite::terminal_failure(
                        tx,
                        run,
                        &node_id,
                        "invalid_output: pinned output cannot be stored",
                        now,
                    )?;
                    crate::workflow_resilience::refresh_run_telemetry(tx, run, now)?;
                }
            }
            settled = true;
            break;
        }
        if !settled {
            break;
        }
    }
    Ok(())
}

impl SqliteStore {
    pub fn latest_node_output(&self, workflow_id: &str, node_id: &str) -> Result<Option<Payload>> {
        if !crate::model::valid_id(workflow_id) || !crate::model::valid_id(node_id) {
            return Err(Error::Invalid("invalid workflow or node id".into()));
        }
        let encoded: Option<String> = self
            .connection
            .query_row(
                "SELECT s.output FROM steps s
                 JOIN runs r ON r.id = s.run_id
                 WHERE r.workflow_id=?1 AND s.node_id=?2 AND s.output IS NOT NULL
                 ORDER BY r.id DESC LIMIT 1",
                params![workflow_id, node_id],
                |row| row.get(0),
            )
            .optional()?;
        encoded.map(|value| decode(&value)).transpose()
    }
}
