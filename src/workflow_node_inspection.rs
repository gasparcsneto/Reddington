//! Read-only checkpoint inspection scoped to the publication of an actual run.

use crate::model::{Error, LATEST_WORKFLOW_IR, MAX_PAYLOAD_BYTES, Payload, Result, valid_id};
use crate::skills::SkillAccess;
use crate::sqlite::{SqliteStore, decode, revision};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub enum Selection {
    Metadata,
    Input(String),
    Output,
}

#[derive(Serialize)]
pub struct Inspection {
    pub run: i64,
    pub workflow: String,
    pub revision: i64,
    pub node: String,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub inputs: Vec<Input>,
    pub output: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint: Option<Payload>,
}

#[derive(Serialize)]
pub struct Input {
    pub port: String,
    pub state: String,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    WorkflowInput,
    Step {
        node: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        from_port: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        from_route: Option<String>,
    },
}

struct Step {
    state: String,
    attempt: u32,
    failure: Option<String>,
    skipped_by: Option<String>,
}

impl SqliteStore {
    pub fn inspect_workflow_node(
        &self,
        access: SkillAccess<'_>,
        run: i64,
        node: &str,
        selection: Selection,
    ) -> Result<Inspection> {
        access.operator()?;
        if !valid_id(node) || matches!(&selection, Selection::Input(port) if !valid_id(port)) {
            return Err(Error::Invalid(
                "invalid workflow inspection node or port".into(),
            ));
        }
        let tx = self.connection.unchecked_transaction()?;
        let (workflow, number, expired, ir, partial): (String, i64, Option<i64>, u32, bool) = tx
            .query_row(
                "SELECT r.workflow_id,r.revision,r.expired_ms,v.ir_version,
                        EXISTS(SELECT 1 FROM workflow_partial_runs p WHERE p.run_id=r.id)
                 FROM runs r JOIN revisions v ON v.workflow_id=r.workflow_id AND v.revision=r.revision
                 WHERE r.id=?1",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        if expired.is_some() {
            return Err(Error::Gone);
        }
        if !matches!(ir, 1 | 3..=LATEST_WORKFLOW_IR) {
            return Err(Error::Forbidden);
        }
        let selected = revision(&tx, &workflow, Some(number))?.workflow;
        let spec = selected.node(node).ok_or(Error::NotFound)?;
        let step = tx
            .query_row(
                "SELECT state,attempt,failure,skipped_by FROM steps WHERE run_id=?1 AND node_id=?2",
                params![run, node],
                |row| {
                    Ok(Step {
                        state: row.get(0)?,
                        attempt: row.get(1)?,
                        failure: row.get(2)?,
                        skipped_by: row.get(3)?,
                    })
                },
            )
            .optional()?;
        let mut result = Inspection {
            run,
            workflow,
            revision: number,
            node: node.to_owned(),
            state: "outside_projection".into(),
            attempt: None,
            failure: None,
            inputs: Vec::new(),
            output: "unavailable",
            checkpoint: None,
        };
        if let Some(step) = step {
            result.inputs = if spec.kind == crate::model::NodeKind::Manual {
                vec![Input {
                    port: "main".into(),
                    state: "produced".into(),
                    source: Source::WorkflowInput,
                    decision: None,
                }]
            } else if partial || ir >= crate::workflow_join::IR_VERSION {
                materialized_inputs(&tx, run, node)?
            } else {
                vec![legacy_input(&tx, run, &step, &selected, node)?]
            };
            result.failure = step.failure.as_deref().map(safe_failure).map(str::to_owned);
            result.attempt = Some(step.attempt);
            if step.state == "succeeded" {
                result.output = "produced";
            }
            result.state = step.state;
            result.checkpoint = match selection {
                Selection::Metadata => None,
                Selection::Input(port) => {
                    let input = result
                        .inputs
                        .iter()
                        .find(|item| item.port == port)
                        .ok_or(Error::NotFound)?;
                    if input.state == "produced" {
                        Some(checkpoint(
                            &tx,
                            run,
                            match &input.source {
                                Source::Step { node, .. } => Some(node.as_str()),
                                Source::WorkflowInput => None,
                            },
                        )?)
                    } else {
                        None
                    }
                }
                Selection::Output if result.output == "produced" => {
                    Some(checkpoint(&tx, run, Some(node))?)
                }
                Selection::Output => None,
            };
        } else if !partial
            || crate::workflow_partial::read(&tx, run)?
                .is_some_and(|plan| plan.nodes.iter().any(|member| member == node))
        {
            return Err(Error::Storage(
                "workflow step missing from the persisted execution scope".into(),
            ));
        }
        tx.commit()?;
        Ok(result)
    }
}

fn materialized_inputs(db: &Connection, run: i64, node: &str) -> Result<Vec<Input>> {
    let mut query = db.prepare(
        "SELECT port,state,decision,source_id,source_port,source_route FROM workflow_inputs
         WHERE run_id=?1 AND node_id=?2 ORDER BY ordinal",
    )?;
    let rows = query.query_map(params![run, node], |row| {
        let route: Option<String> = row.get(5)?;
        Ok(Input {
            port: row.get(0)?,
            state: row.get(1)?,
            decision: row.get(2)?,
            source: Source::Step {
                node: row.get(3)?,
                from_port: if route.is_none() {
                    Some(row.get(4)?)
                } else {
                    None
                },
                from_route: route,
            },
        })
    })?;
    let inputs = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if inputs.is_empty() {
        return Err(Error::Storage(
            "materialized workflow node has no inputs".into(),
        ));
    }
    Ok(inputs)
}

fn legacy_input(
    db: &Connection,
    run: i64,
    step: &Step,
    workflow: &crate::model::Workflow,
    node: &str,
) -> Result<Input> {
    let edge = workflow
        .edges
        .iter()
        .find(|edge| edge.to == node)
        .ok_or_else(|| Error::Storage("legacy workflow node has no input edge".into()))?;
    let state = if step.state == "skipped" {
        "skipped"
    } else {
        let stored: String = db.query_row(
            "SELECT state FROM steps WHERE run_id=?1 AND node_id=?2",
            params![run, edge.from],
            |row| row.get(0),
        )?;
        if stored == "succeeded" {
            "produced"
        } else {
            "pending"
        }
    };
    Ok(Input {
        port: "main".to_owned(),
        state: state.to_owned(),
        decision: step.skipped_by.clone(),
        source: Source::Step {
            node: edge.from.clone(),
            from_port: Some(edge.source_port().unwrap_or("main").to_owned()),
            from_route: None,
        },
    })
}

fn checkpoint(db: &Connection, run: i64, node: Option<&str>) -> Result<Payload> {
    let stored: Option<String> = if let Some(node) = node {
        db.query_row(
            "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2 AND state='succeeded'
                      AND length(CAST(output AS BLOB))<=?3",
            params![run, node, MAX_PAYLOAD_BYTES],
            |row| row.get(0),
        )
        .optional()?
    } else {
        db.query_row(
            "SELECT input FROM runs WHERE id=?1 AND length(CAST(input AS BLOB))<=?2",
            params![run, MAX_PAYLOAD_BYTES],
            |row| row.get(0),
        )
        .optional()?
    };
    let data = stored.ok_or_else(|| {
        Error::Storage("workflow checkpoint is unavailable or exceeds its byte limit".into())
    })?;
    let payload =
        decode(&data).map_err(|_| Error::Storage("invalid workflow checkpoint".into()))?;
    crate::model::validate_payload(&payload)
        .map_err(|_| Error::Storage("invalid workflow checkpoint".into()))?;
    Ok(payload)
}

fn safe_failure(reason: &str) -> &str {
    match reason {
        "invalid_output"
        | "expression_missing"
        | "expression_type"
        | "expression_range"
        | "expression_budget"
        | "payload_too_large"
        | "transient"
        | "lease_attempt_limit"
        | "child_failed" => reason,
        _ => "execution_failed",
    }
}
