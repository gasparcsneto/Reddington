//! Plan a partial run with saved values from provably compatible pure steps.
use crate::model::{Admission, Error, Node, NodeKind, Payload, Result, StartRun, Workflow};
use crate::sqlite::{SqliteStore, check_admission, decode, encode, open_run_count, seed_run};
use crate::workflow_checkpoint_resume::SavedStepOutput;
use crate::workflow_conditions::Port;
use crate::workflow_nodes::TriggerType;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_REUSED_BYTES: usize = 512 * 1024;
pub(crate) const PARTIAL_REUSE: &str = "run.partial_reuse";

#[derive(Serialize)]
pub struct PartialRunPlan {
    pub target: String,
    pub reusable: Vec<String>,
    pub recompute: Vec<String>,
    pub blocked: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

struct PriorAdmission {
    run: i64,
    revision: i64,
    origin: Option<i64>,
    input: String,
    domain: Option<String>,
}

struct SourceExecution {
    workflow_id: String,
    input: Payload,
    steps: BTreeMap<String, SavedStepOutput>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartialRequest {
    pub revision: i64,
    pub target: String,
    pub input: Option<Payload>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunPartialRequest {
    pub revision: i64,
    pub target: String,
    pub input: Option<Payload>,
    pub idempotency_key: String,
}

pub(crate) struct PlannedPartialRun {
    pub preview: PartialRunPlan,
    pub outputs: Vec<(String, SavedStepOutput)>,
}

fn literal(value: &Value) -> bool {
    match value {
        Value::String(text) => {
            !text.contains("{{") && !text.contains('$') && !text.starts_with('=')
        }
        Value::Object(fields) => fields.values().all(literal),
        Value::Array(values) => values.iter().all(literal),
        _ => true,
    }
}

fn safe_ancestor(workflow: &Workflow, node: &Node) -> bool {
    let mode = crate::permission::effective_mode(workflow, node);
    if node.disabled
        || node.pin_enabled
        || node.pinned_output.is_some()
        || crate::permission::is_plan(mode)
        || crate::permission::requires_approval(mode, crate::permission::action_class_for(node))
    {
        return false;
    }
    match node.kind {
        NodeKind::Manual => true,
        NodeKind::Trigger => node
            .trigger
            .as_ref()
            .is_some_and(|trigger| trigger.trigger_type == TriggerType::Manual),
        NodeKind::Set => node
            .fields
            .as_ref()
            .is_some_and(|fields| fields.values().all(literal)),
        NodeKind::Condition | NodeKind::Switch | NodeKind::Join => {
            workflow.schema_version >= crate::workflow_join::IR_VERSION
        }
        _ => false,
    }
}

fn input_edges<'a>(workflow: &'a Workflow, id: &str) -> Vec<&'a crate::model::Edge> {
    workflow.edges.iter().filter(|edge| edge.to == id).collect()
}

fn supported_input(workflow: &Workflow, node: &Node, edges: &[&crate::model::Edge]) -> bool {
    let named = node
        .inputs
        .as_deref()
        .filter(|_| node.kind == NodeKind::Join);
    if named.map_or(edges.len() > 1, |ports| edges.len() != ports.len()) {
        return false;
    }
    edges.iter().all(|edge| {
        let port = edge.from_port.as_ref().unwrap_or(&Port::Main);
        let destination = edge.to_port.as_deref();
        named.map_or_else(
            || destination.is_none_or(|port| port == "main"),
            |ports| destination.is_some_and(|port| ports.iter().any(|name| name == port)),
        ) && match workflow.node(&edge.from).map(|node| node.kind) {
            Some(NodeKind::Condition) => matches!(port, Port::True | Port::False),
            Some(NodeKind::Switch) => switch_output_matches(workflow, &edge.from, port),
            Some(_) => *port == Port::Main,
            None => false,
        }
    })
}

fn switch_output_matches(workflow: &Workflow, node: &str, port: &Port) -> bool {
    workflow
        .node(node)
        .and_then(|node| node.switch.as_ref())
        .is_some_and(|binding| binding.branches().iter().any(|name| name == port.as_str()))
}

fn validated_output(workflow: &Workflow, node: &Node, saved: &SavedStepOutput) -> bool {
    match (&node.kind, saved.port.as_ref()) {
        (NodeKind::Condition, Some(Port::True | Port::False)) => true,
        (NodeKind::Switch, Some(port)) => {
            switch_output_matches(workflow, &node.id, port)
                && saved.payload.get("switch_branch").and_then(Value::as_str) == Some(port.as_str())
        }
        (NodeKind::Condition | NodeKind::Switch, _) => false,
        (_, None | Some(Port::Main)) => true,
        _ => false,
    }
}

#[derive(Default)]
struct RecordedRoutes {
    chosen: BTreeMap<String, Port>,
    skipped: BTreeSet<String>,
}

impl RecordedRoutes {
    fn excludes(&self, edge: &crate::model::Edge) -> bool {
        self.skipped.contains(&edge.from)
            || self
                .chosen
                .get(&edge.from)
                .is_some_and(|port| edge.from_port.as_ref().unwrap_or(&Port::Main) != port)
    }

    fn excludes_all(&self, edges: &[&crate::model::Edge]) -> bool {
        !edges.is_empty() && edges.iter().all(|edge| self.excludes(edge))
    }
}

fn plan(
    baseline: &Workflow,
    selected: &Workflow,
    source: &SourceExecution,
    input: &Payload,
    target: &str,
) -> Result<PlannedPartialRun> {
    crate::workflow_stop_after::validate(selected, target)?;
    let selected_node = selected.node(target).ok_or(Error::NotFound)?;
    if selected_node.disabled
        || selected_node.pin_enabled
        || crate::permission::is_plan(crate::permission::effective_mode(selected, selected_node))
    {
        return Err(Error::Conflict(
            "Choose an active step without a pin or plan-only permission.".into(),
        ));
    }
    let target_edges = input_edges(selected, target);
    if !supported_input(selected, selected_node, &target_edges) {
        return Err(Error::Conflict(
            "Choose a step with a supported scalar input or named join inputs.".into(),
        ));
    }
    if baseline.id != selected.id || source.workflow_id != baseline.id {
        return Err(Error::Conflict(
            "Select a succeeded run of this workflow.".into(),
        ));
    }
    if selected.item_mode || baseline.item_mode {
        return Err(Error::Conflict(
            "Item batches cannot reuse partial-run outputs yet.".into(),
        ));
    }
    let mut remaining = crate::workflow_stop_after::scope(selected, target);
    remaining.remove(target);
    let mut visited = BTreeSet::new();
    let mut reusable = BTreeSet::new();
    let mut routes = RecordedRoutes::default();
    let mut result = PlannedPartialRun {
        preview: PartialRunPlan {
            target: target.to_owned(),
            reusable: Vec::new(),
            recompute: Vec::new(),
            blocked: Vec::new(),
            skipped: Vec::new(),
        },
        outputs: Vec::new(),
    };
    let same_input = source.input == *input;
    while !remaining.is_empty() {
        let id = remaining
            .iter()
            .find(|id| {
                input_edges(selected, id)
                    .iter()
                    .all(|edge| visited.contains(&edge.from))
            })
            .cloned()
            .ok_or_else(|| Error::Invalid("partial-run dependencies cannot be ordered".into()))?;
        let node = selected.node(&id).ok_or(Error::NotFound)?;
        let edges = input_edges(selected, &id);
        remaining.remove(&id);
        visited.insert(id.clone());
        // The same proven branch decision propagates through a skipped input.
        // A join may still run as long as another input produces a value.
        if routes.excludes_all(&edges) {
            routes.skipped.insert(id.clone());
            result.preview.skipped.push(id);
            continue;
        }
        if !safe_ancestor(selected, node) || !supported_input(selected, node, &edges) {
            result.preview.blocked.push(id);
            continue;
        }
        let same_node = baseline
            .node(&id)
            .is_some_and(|before| before.execution_shape() == node.execution_shape());
        let suitable = same_input
            && baseline.schema_version == selected.schema_version
            && same_node
            && input_edges(baseline, &id) == edges
            && edges
                .iter()
                .all(|edge| reusable.contains(&edge.from) || routes.excludes(edge));
        let output = suitable
            .then(|| source.steps.get(&id))
            .flatten()
            .filter(|saved| validated_output(selected, node, saved));
        if let Some(output) = output {
            crate::model::validate_payload(&output.payload)?;
            crate::workflow_nodes::reject_secret_value(&serde_json::json!(output.payload))?;
            if let Some(port) = &output.port {
                routes.chosen.insert(id.clone(), port.clone());
            }
            reusable.insert(id.clone());
            result.preview.reusable.push(id.clone());
            result.outputs.push((
                id,
                SavedStepOutput {
                    payload: output.payload.clone(),
                    port: output.port.clone(),
                },
            ));
        } else {
            result.preview.recompute.push(id);
        }
    }
    if routes.excludes_all(&target_edges) {
        result.preview.blocked.push(target.to_owned());
    }
    Ok(result)
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('runs') WHERE name='reuse_workspace_id')",
        [],
        |row| row.get(0),
    )?;
    if !exists {
        tx.execute_batch("ALTER TABLE runs ADD COLUMN reuse_workspace_id TEXT;")?;
    }
    Ok(())
}

pub(crate) fn used_saved_inputs(connection: &Connection, run: i64) -> Result<bool> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE run_id=?1 AND kind=?2)",
        params![run, PARTIAL_REUSE],
        |row| row.get(0),
    )?)
}

pub(crate) fn record_workspace(tx: &Transaction<'_>, run: i64) -> Result<()> {
    tx.execute(
        "UPDATE runs SET reuse_workspace_id=(SELECT COALESCE(workspace_id,'default')
             FROM workflows WHERE id=runs.workflow_id) WHERE id=?1",
        [run],
    )?;
    Ok(())
}

fn prepare(
    connection: &Connection,
    source_id: i64,
    workspace: &str,
    request: PartialRequest,
) -> Result<(crate::model::Revision, Payload, PlannedPartialRun)> {
    let (workflow_id, prior_revision, raw_input, saved_workspace): (
        String,
        i64,
        String,
        Option<String>,
    ) = connection
        .query_row(
            "SELECT workflow_id,revision,input,reuse_workspace_id FROM runs
             WHERE id=?1 AND state='succeeded' AND COALESCE(trigger_source,'manual')='manual'",
            [source_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    if saved_workspace.as_deref() != Some(workspace)
        || SqliteStore::read_workflow_workspace_id(connection, &workflow_id)? != workspace
    {
        return Err(Error::NotFound);
    }
    crate::run_expiry::require_content(
        connection,
        source_id,
        "this run cannot supply reusable data",
    )?;
    let baseline = crate::sqlite::revision(connection, &workflow_id, Some(prior_revision))?;
    let selected = crate::sqlite::revision(connection, &workflow_id, Some(request.revision))?;
    check_admission(&selected, None)?;
    if crate::permission::workflow_blocks_execution(&selected.workflow) {
        return Err(Error::Conflict(
            "Plan mode does not execute workflows.".into(),
        ));
    }
    if !crate::run_limits::effective(&selected.workflow).is_empty() {
        return Err(Error::Conflict(
            "Partial reuse requires cumulative budget accounting for this workflow.".into(),
        ));
    }
    let source_input: Payload = decode(&raw_input)?;
    let input = request.input.unwrap_or_else(|| source_input.clone());
    crate::model::validate_payload(&input)?;
    crate::workflow_nodes::reject_secret_value(&serde_json::json!(input))?;
    let scope: Vec<_> = crate::workflow_stop_after::scope(&selected.workflow, &request.target)
        .into_iter()
        .filter(|id| id != &request.target)
        .filter(|id| {
            selected
                .workflow
                .node(id)
                .is_some_and(|node| safe_ancestor(&selected.workflow, node))
        })
        .collect();
    let mut query = connection.prepare(
        "SELECT s.node_id,s.output,COALESCE(s.chosen_branch,s.chosen_port) FROM steps s WHERE s.run_id=?1
         AND s.state='succeeded' AND s.attempt>0
         AND length(CAST(s.output AS BLOB))<=?3
         AND s.node_id IN (SELECT value FROM json_each(?2))
         AND NOT EXISTS (SELECT 1 FROM events e WHERE e.run_id=s.run_id AND e.node_id=s.node_id
             AND e.kind IN ('step.restored','step.not_run','step.planned'))",
    )?;
    let rows = query.query_map(
        params![source_id, encode(&scope)?, MAX_REUSED_BYTES],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )?;
    let mut steps = BTreeMap::new();
    let mut reused_bytes = 0;
    if input == source_input {
        for row in rows {
            let (id, raw, port) = row?;
            let Some(raw) = raw else { continue };
            let Ok(port) = port.as_deref().map(Port::parse).transpose() else {
                continue;
            };
            let bytes = reused_bytes + raw.len();
            if bytes > MAX_REUSED_BYTES {
                break;
            }
            reused_bytes = bytes;
            steps.insert(
                id,
                SavedStepOutput {
                    payload: decode(&raw)?,
                    port,
                },
            );
        }
    }
    let source = SourceExecution {
        workflow_id,
        input: source_input,
        steps,
    };
    let plan = plan(
        &baseline.workflow,
        &selected.workflow,
        &source,
        &input,
        &request.target,
    )?;
    Ok((selected, input, plan))
}

impl SqliteStore {
    pub fn preview_partial_run(
        &mut self,
        source: i64,
        workspace: &str,
        request: PartialRequest,
    ) -> Result<PartialRunPlan> {
        let tx = self.connection.transaction()?;
        let (_, _, planned) = prepare(&tx, source, workspace, request)?;
        tx.commit()?;
        Ok(planned.preview)
    }

    pub fn execute_partial_run(
        &mut self,
        source: i64,
        workspace: &str,
        request: RunPartialRequest,
        now: i64,
    ) -> Result<Admission> {
        if !crate::model::valid_id(&request.idempotency_key) {
            return Err(Error::Invalid("invalid partial-run idempotency key".into()));
        }
        // Ordinary manual and published requests cannot claim this namespace.
        let key = format!("partial:{}", request.idempotency_key);
        let tx = self.write()?;
        let selected_target = request.target;
        let (selected, input, planned) = prepare(
            &tx,
            source,
            workspace,
            PartialRequest {
                revision: request.revision,
                target: selected_target.clone(),
                input: request.input,
            },
        )?;
        if !planned.preview.blocked.is_empty() {
            return Err(Error::Conflict(
                "An upstream step cannot be reused or rerun by partial execution.".into(),
            ));
        }
        if planned.outputs.is_empty() {
            return Err(Error::Conflict(
                "No compatible input is saved for this partial run.".into(),
            ));
        }
        let encoded = encode(&input)?;
        let domain = format!("studio-partial-{workspace}");
        let prior = tx
            .query_row(
                "SELECT id,revision,replay_of,input,idempotency_domain FROM runs
             WHERE workflow_id=?1 AND idempotency_key=?2",
                params![selected.workflow.id, key],
                |row| {
                    Ok(PriorAdmission {
                        run: row.get(0)?,
                        revision: row.get(1)?,
                        origin: row.get(2)?,
                        input: row.get(3)?,
                        domain: row.get(4)?,
                    })
                },
            )
            .optional()?;
        if let Some(prior) = prior {
            crate::run_expiry::require_content(
                &tx,
                prior.run,
                "its partial-run key cannot be used again",
            )?;
            if prior.origin != Some(source)
                || prior.revision != selected.revision
                || prior.input != encoded
                || prior.domain.as_deref() != Some(domain.as_str())
                || crate::workflow_stop_after::target(&tx, prior.run)?.as_deref()
                    != Some(&selected_target)
            {
                return Err(Error::Conflict(
                    "The partial-run key is already used for another request.".into(),
                ));
            }
            tx.commit()?;
            return Ok(Admission {
                run_id: prior.run,
                revision: prior.revision,
                reused: true,
            });
        }
        if open_run_count(&tx)? >= crate::model::MAX_OPEN_RUNS {
            return Err(Error::Capacity);
        }
        if !crate::run_month::admit(&tx, &selected.workflow.id, now)? {
            return Err(Error::Capacity);
        }
        let start = StartRun {
            stop_after: Some(selected_target.clone()),
            workflow_id: selected.workflow.id.clone(),
            input,
            idempotency_key: Some(key),
            revision: Some(selected.revision),
        };
        let run = seed_run(&tx, &start, &selected, &encoded, now, Some(source))?;
        tx.execute(
            "UPDATE runs SET idempotency_domain=?2 WHERE id=?1",
            params![run, domain],
        )?;
        crate::sqlite::event(&tx, run, Some(&selected_target), PARTIAL_REUSE, now)?;
        crate::workflow_checkpoint_resume::restore_outputs(
            &tx,
            run,
            &selected.workflow,
            planned.outputs,
            now,
        )?;
        crate::permission::settle_run(&tx, run, now)?;
        crate::workflow_resilience::refresh_run_telemetry(&tx, run, now)?;
        tx.commit()?;
        self.refresh_delegation_traces(run, now)?;
        Ok(Admission {
            run_id: run,
            revision: selected.revision,
            reused: false,
        })
    }
}
