//! Schema-12 per-node retry, on-error routing, run telemetry, templates, and secret-safe export.
use crate::model::{
    Error, Node, NodeKind, Payload, Publication, Result, Revision, Workflow, valid_id,
};
use crate::model_providers::{Classification, contains_secret_material};
use crate::permission::{PermissionMode, effective_mode};
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, decode, encode, event, revision};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub const IR_VERSION: u32 = 12;
pub(crate) const SCHEMA_VERSION: i64 = 32;
/// Five attempts at most, and up to five seconds between two of them.
pub const MAX_RETRIES: u32 = 4;
pub const MAX_BACKOFF_MS: i64 = 5_000;
const MAX_SUMMARY: usize = 240;
pub const BUNDLE_KIND: &str = "reddington.workflow";

pub(crate) const SCHEMA: &str = "
CREATE TABLE workflow_node_telemetry (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('ok','retried','error','skipped','planned')),
    attempts INTEGER NOT NULL CHECK(attempts >= 0),
    retry_count INTEGER NOT NULL CHECK(retry_count >= 0),
    duration_ms INTEGER NOT NULL CHECK(duration_ms >= 0),
    provider_id TEXT,
    model_class TEXT CHECK(model_class IS NULL OR model_class IN ('standard','abliterated')),
    permission_decision TEXT,
    error_summary TEXT,
    output_summary TEXT,
    on_error TEXT CHECK(on_error IS NULL OR on_error IN ('fail','continue','route_error')),
    routed_port TEXT,
    started_ms INTEGER,
    finished_ms INTEGER,
    PRIMARY KEY (run_id, node_id)
);
CREATE INDEX workflow_node_telemetry_run ON workflow_node_telemetry(run_id, node_id);
PRAGMA user_version=32;
";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub backoff_ms: i64,
}

impl RetryPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.max_retries > MAX_RETRIES {
            return Err(Error::Invalid(format!(
                "max_retries must be between 0 and {MAX_RETRIES}"
            )));
        }
        if !(0..=MAX_BACKOFF_MS).contains(&self.backoff_ms) {
            return Err(Error::Invalid(format!(
                "backoff_ms must be between 0 and {MAX_BACKOFF_MS}"
            )));
        }
        Ok(())
    }

    pub fn max_attempts(&self) -> u32 {
        1 + self.max_retries
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnError {
    #[default]
    Fail,
    Continue,
    RouteError,
}

impl OnError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fail => "fail",
            Self::Continue => "continue",
            Self::RouteError => "route_error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeTelemetry {
    pub node_id: String,
    pub kind: String,
    pub status: String,
    pub attempts: u32,
    pub retry_count: u32,
    pub duration_ms: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permission_decision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routed_port: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunTelemetry {
    pub run_id: i64,
    pub workflow_id: String,
    pub revision: i64,
    pub state: String,
    pub nodes: Vec<NodeTelemetry>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkflowTemplate {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub schema_version: u32,
    pub workflow: Workflow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supporting: Vec<Workflow>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstantiatedTemplate {
    pub template_id: String,
    pub workflow: Revision,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supporting: Vec<Revision>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowBundle {
    pub format: String,
    pub workflow: Workflow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportRequest {
    pub bundle: WorkflowBundle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,
}

/// How one document handed to `SqliteStore::import_document` ended.
#[derive(Clone, Debug)]
pub enum Imported {
    /// A new workflow. `renamed_from` is the id the document had, when that
    /// id was taken and the workflow got another.
    Created {
        revision: Revision,
        renamed_from: Option<String>,
    },
    /// The next revision of the workflow that had the document's id.
    Updated(Revision),
    /// The stored workflow already was this document: nothing written.
    Unchanged(Revision),
}

/// The checks every import runs on a document, writing nothing.
pub fn check_import(workflow: &Workflow) -> Result<()> {
    reject_secrets(
        &serde_json::to_value(workflow)
            .map_err(|_| Error::Invalid("invalid workflow document".into()))?,
    )?;
    workflow.validate_manual()
}

/// Reads what an address answered as a workflow to import: an export
/// bundle, a `{"workflow": ...}` publication or a bare document, as JSON or
/// as JSON served as text. It is checked as every import is and handed back
/// as a bundle, written nowhere: the caller reads it and imports it, or not.
///
/// The refusals say what the answer was not; they do not repeat it.
pub fn bundle_from_fetched(answer: Value) -> Result<WorkflowBundle> {
    let not_a_workflow =
        || Error::Invalid("the address did not answer with a workflow document".into());
    let mut value = match answer {
        Value::String(text) => serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|_| not_a_workflow())?,
        other => other,
    };
    if !value.is_object() {
        return Err(not_a_workflow());
    }
    // An n8n export has its own shape and its own way in.
    if value.get("schema_version").is_none()
        && value.get("workflow").is_none()
        && value.get("nodes").is_some_and(Value::is_array)
        && value.get("connections").is_some_and(Value::is_object)
    {
        return Err(Error::Invalid(
            "the address answered with an n8n workflow export: convert it under Integrations, \"Convert an n8n workflow\"".into(),
        ));
    }
    if value
        .get("format")
        .is_some_and(|format| format.as_str() != Some(BUNDLE_KIND))
    {
        return Err(Error::Invalid("unsupported workflow bundle format".into()));
    }
    if let Some(nested) = value
        .get_mut("workflow")
        .filter(|nested| nested.is_object())
    {
        value = nested.take();
    }
    let workflow: Workflow = serde_json::from_value(value).map_err(|_| not_a_workflow())?;
    check_import(&workflow)?;
    Ok(WorkflowBundle {
        format: BUNDLE_KIND.into(),
        workflow,
        revision: None,
    })
}

pub fn validate_node(node: &Node, schema_version: u32) -> Result<()> {
    if node.retry.is_none() && node.on_error.is_none() {
        return Ok(());
    }
    if schema_version < IR_VERSION {
        return Err(Error::Invalid(
            "retry and on_error require workflow schema 12".into(),
        ));
    }
    if matches!(node.kind, NodeKind::Manual | NodeKind::Trigger) && node.retry.is_some() {
        return Err(Error::Invalid(
            "root trigger nodes cannot configure retry".into(),
        ));
    }
    if let Some(retry) = &node.retry {
        retry.validate()?;
    }
    if node.on_error == Some(OnError::RouteError)
        && matches!(node.kind, NodeKind::Manual | NodeKind::Trigger)
    {
        return Err(Error::Invalid(
            "root trigger nodes cannot route errors".into(),
        ));
    }
    Ok(())
}

pub fn error_port_allowed(node: &Node, port: &str) -> bool {
    port == "error" && node.on_error == Some(OnError::RouteError)
}

pub fn max_attempts(node: &Node) -> u32 {
    node.retry
        .as_ref()
        .map(RetryPolicy::max_attempts)
        .unwrap_or(crate::model::MAX_ATTEMPTS)
}

pub fn retry_backoff_ms(node: &Node, attempt: u32) -> i64 {
    node.retry
        .as_ref()
        .map(|policy| policy.backoff_ms)
        .unwrap_or_else(|| 100 * 2_i64.pow(attempt.saturating_sub(1)))
}

/// The longest a retry waits because a provider asked it to. A provider
/// that asks for longer is not called again by this step.
pub const MAX_PROVIDER_WAIT_MS: i64 = 300_000;

/// What becomes of a failed step that has attempts left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryPlan {
    /// Tried again this many milliseconds on.
    After(i64),
    /// The provider asked for longer than a step waits: not tried again.
    AskedTooLong,
    /// The wait ends when the run's time has: not tried again.
    PastRunTime,
}

/// What a failed step with attempts left does next. It waits the node's own
/// delay, or what the provider asked for when that is longer: a provider
/// cannot shorten the wait a node was given, and its wait is never cut
/// short. A step that cannot wait that long is not tried again: the provider
/// asked for more than `MAX_PROVIDER_WAIT_MS`, or the run has `left_ms`
/// before its time ceiling and the wait does not end before it.
pub fn retry_plan(
    node: &Node,
    attempt: u32,
    cause: crate::ports::Failure,
    left_ms: Option<i64>,
) -> RetryPlan {
    let own = retry_backoff_ms(node, attempt);
    let asked = match cause {
        crate::ports::Failure::Throttled(seconds) if seconds > 0 => i64::from(seconds) * 1_000,
        _ => return RetryPlan::After(own),
    };
    if asked > MAX_PROVIDER_WAIT_MS {
        return RetryPlan::AskedTooLong;
    }
    let wait = own.max(asked);
    if left_ms.is_some_and(|left| wait >= left) {
        return RetryPlan::PastRunTime;
    }
    RetryPlan::After(wait)
}

/// What a step's failure says for `cause`, before any reason: the code, and
/// the wait a provider asked for, as it was received.
pub fn failure_label(cause: crate::ports::Failure) -> String {
    match cause {
        crate::ports::Failure::Throttled(seconds) if seconds > 0 => format!(
            "{}: the provider asked for {seconds} s before another call",
            cause.code()
        ),
        _ => cause.code().to_owned(),
    }
}

/// `failure_label`, and beside the wait a provider asked for, what was done
/// about it: the wait the step was given, or why it is not tried again.
/// `plan` is `None` for a step that had no attempt left.
pub fn planned_label(cause: crate::ports::Failure, plan: Option<RetryPlan>) -> String {
    let label = failure_label(cause);
    if !matches!(cause, crate::ports::Failure::Throttled(seconds) if seconds > 0) {
        return label;
    }
    match plan {
        Some(RetryPlan::After(wait)) => {
            format!(
                "{label}; scheduled {} s after this one",
                (wait + 999) / 1_000
            )
        }
        Some(RetryPlan::AskedTooLong) => format!(
            "{label}, longer than the {} s a step waits; not tried again",
            MAX_PROVIDER_WAIT_MS / 1_000
        ),
        Some(RetryPlan::PastRunTime) => {
            format!("{label}, and the run's time ends before that; not tried again")
        }
        None => label,
    }
}

pub fn should_retry(node: &Node, retryable: bool, attempt: u32) -> bool {
    if let Some(policy) = &node.retry {
        attempt < policy.max_attempts()
    } else {
        retryable && attempt < crate::model::MAX_ATTEMPTS
    }
}

pub fn on_error(node: &Node) -> OnError {
    node.on_error.unwrap_or_default()
}

pub fn redact_summary(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if contains_secret_material(trimmed) {
        return "[redacted]".into();
    }
    trimmed.chars().take(MAX_SUMMARY).collect()
}

/// Text a node hands on to the next one: whole, up to `most` characters, with
/// what looks like a credential replaced. `redact_summary` is for one-line
/// summaries and cuts at 240 characters, so a reply must not go through it.
pub fn redact_reply(value: &str, most: usize) -> String {
    crate::workspace_knowledge::redact_secrets(value.trim())
        .chars()
        .take(most)
        .collect()
}

/// A value a node hands on: every text in it kept whole unless it looks like
/// a credential, and the fields named after one replaced.
pub fn redact_output(value: Value) -> Value {
    match value {
        Value::String(text) if contains_secret_material(&text) => {
            Value::String(crate::workspace_knowledge::redact_secrets(&text))
        }
        Value::Array(items) => Value::Array(items.into_iter().map(redact_output).collect()),
        Value::Object(map) => {
            let mut clean = Payload::new();
            let mut removed = false;
            for (key, item) in map {
                if contains_secret_material(&key) {
                    removed = true;
                    continue;
                }
                let named = matches!(
                    key.to_ascii_lowercase().as_str(),
                    "api_key" | "secret" | "token" | "password" | "authorization"
                );
                let item = if named {
                    Value::String("[redacted]".into())
                } else {
                    redact_output(item)
                };
                clean.insert(key, item);
            }
            if removed {
                crate::workflow_nodes::mark_redacted_keys(&mut clean);
            }
            Value::Object(clean)
        }
        other => other,
    }
}

fn summarize_payload(payload: &Payload) -> String {
    let encoded = serde_json::to_string(payload).unwrap_or_default();
    redact_summary(&encoded)
}

fn kind_name(kind: NodeKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "unknown".into())
}

fn node_provider(node: &Node) -> (Option<String>, Option<String>) {
    if let Some(binding) = &node.model {
        return (Some(binding.provider_id.clone()), None);
    }
    if let Some(binding) = &node.agent {
        let class = binding.routing_classification.map(|value| match value {
            Classification::Standard => "standard".into(),
            Classification::Abliterated => "abliterated".into(),
        });
        return (binding.provider_id.clone(), class);
    }
    if let Some(binding) = &node.crew {
        return (
            binding
                .members
                .first()
                .map(|member| member.provider_id.clone()),
            None,
        );
    }
    (None, None)
}

fn permission_decision(workflow: &Workflow, node: &Node, planned: bool) -> String {
    let mode = effective_mode(workflow, node);
    if planned || mode == PermissionMode::Plan {
        "plan".into()
    } else {
        mode.as_str().into()
    }
}

pub(crate) fn mark_started(tx: &Transaction<'_>, run: i64, node: &str, now: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO workflow_node_telemetry(
            run_id,node_id,kind,status,attempts,retry_count,duration_ms,started_ms
         ) VALUES(?1,?2,'unknown','ok',0,0,0,?3)
         ON CONFLICT(run_id,node_id) DO UPDATE SET started_ms=COALESCE(workflow_node_telemetry.started_ms, excluded.started_ms)",
        params![run, node, now],
    )?;
    Ok(())
}

pub(crate) fn refresh_run_telemetry(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let (workflow_id, revision_number): (String, i64) = tx.query_row(
        "SELECT workflow_id, revision FROM runs WHERE id=?1",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let workflow = revision(tx, &workflow_id, Some(revision_number))?.workflow;
    let mut statement = tx.prepare(
        "SELECT node_id,state,attempt,output,failure,chosen_branch FROM steps WHERE run_id=?1",
    )?;
    let rows = statement.query_map([run], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, u32>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    let steps = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let not_run = crate::workflow_stop_after::not_run(tx, run)?;
    for (node_id, state, attempt, output, failure, chosen_branch) in steps {
        let Some(node) = workflow.node(&node_id) else {
            continue;
        };
        let status = match state.as_str() {
            "skipped" => "skipped",
            // Outside what the run was asked for: nothing ran at this node.
            "succeeded" if not_run.contains(&node_id) => "skipped",
            "dead_letter" => "error",
            "succeeded" => {
                let planned = output
                    .as_deref()
                    .and_then(|value| decode::<Payload>(value).ok())
                    .is_some_and(|payload| payload.get("planned") == Some(&Value::Bool(true)));
                if planned {
                    "planned"
                } else if failure.is_some() {
                    "error"
                } else if attempt > 1 {
                    "retried"
                } else {
                    "ok"
                }
            }
            _ => continue,
        };
        let started: Option<i64> = tx
            .query_row(
                "SELECT started_ms FROM workflow_node_telemetry WHERE run_id=?1 AND node_id=?2",
                params![run, node_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let duration = if crate::workflow_pin::is_pinned(node) {
            0
        } else {
            started.map(|start| now.saturating_sub(start)).unwrap_or(0)
        };
        let decoded = output
            .as_deref()
            .and_then(|value| decode::<Payload>(value).ok());
        // Only a node that calls a model has a provider and a cost. A node
        // further down merely carries the reply along in its payload, and
        // must not be charged for it again.
        let calls_model = crate::run_token_relay::streams(node.kind);
        let (mut provider_id, model_class) = node_provider(node);
        if provider_id.is_none() && calls_model {
            provider_id = decoded.as_ref().and_then(|payload| {
                payload
                    .get("model_provider")
                    .or_else(|| payload.get("routed_to"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            });
        }
        let planned = status == "planned";
        tx.execute(
            "INSERT INTO workflow_node_telemetry(
                run_id,node_id,kind,status,attempts,retry_count,duration_ms,provider_id,model_class,
                permission_decision,error_summary,output_summary,on_error,routed_port,started_ms,finished_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)
             ON CONFLICT(run_id,node_id) DO UPDATE SET
                kind=excluded.kind, status=excluded.status, attempts=excluded.attempts,
                retry_count=excluded.retry_count,
                duration_ms=CASE WHEN workflow_node_telemetry.finished_ms IS NULL
                    THEN excluded.duration_ms ELSE workflow_node_telemetry.duration_ms END,
                provider_id=excluded.provider_id, model_class=excluded.model_class,
                permission_decision=excluded.permission_decision, error_summary=excluded.error_summary,
                output_summary=excluded.output_summary, on_error=excluded.on_error,
                routed_port=excluded.routed_port,
                finished_ms=COALESCE(workflow_node_telemetry.finished_ms, excluded.finished_ms)",
            params![
                run,
                node_id,
                kind_name(node.kind),
                status,
                attempt,
                attempt.saturating_sub(1),
                duration,
                provider_id,
                model_class,
                permission_decision(&workflow, node, planned),
                failure.as_deref().map(redact_summary),
                decoded.as_ref().map(summarize_payload),
                node.on_error.map(OnError::as_str),
                chosen_branch,
                started,
                now
            ],
        )?;
        let prompt_hint = node
            .model
            .as_ref()
            .and_then(|binding| binding.prompt.as_deref())
            .or_else(|| {
                node.agent
                    .as_ref()
                    .and_then(|binding| binding.prompt.as_deref())
            });
        crate::studio_budget::account_step(
            tx,
            run,
            &node_id,
            provider_id.as_deref(),
            output
                .as_deref()
                .filter(|_| calls_model && status != "skipped"),
            prompt_hint.filter(|_| calls_model && status != "skipped"),
        )?;
    }
    crate::studio_budget::account_run(tx, run)?;
    Ok(())
}

fn skip_descendants(
    tx: &Transaction<'_>,
    workflow: &Workflow,
    run: i64,
    node: &str,
    roots: &[String],
    now: i64,
) -> Result<()> {
    let mut skipped = BTreeSet::new();
    let mut pending = roots.to_vec();
    while let Some(child) = pending.pop() {
        if !skipped.insert(child.clone()) {
            continue;
        }
        pending.extend(
            workflow
                .edges
                .iter()
                .filter(|edge| edge.from == child)
                .map(|edge| edge.to.clone()),
        );
    }
    for child in skipped {
        let changed = tx.execute(
            "UPDATE steps SET state='skipped',skipped_by=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting' AND attempt=0",
            params![run, child, node],
        )?;
        if changed == 1 {
            tx.execute(
                "INSERT INTO events(run_id,node_id,kind,time_ms,decision) VALUES (?1,?2,'step.skipped',?3,?4)",
                params![run, child, now, node],
            )?;
        }
    }
    Ok(())
}

pub(crate) fn settle_node_failure(
    tx: &Transaction<'_>,
    workflow: &Workflow,
    run: i64,
    node: &Node,
    input: &Payload,
    failure: &str,
    now: i64,
) -> Result<bool> {
    match on_error(node) {
        OnError::Fail => Ok(false),
        OnError::Continue => {
            let mut output = input.clone();
            output.insert("error".into(), Value::Bool(true));
            output.insert("error_code".into(), Value::String(redact_summary(failure)));
            output.insert("continued".into(), Value::Bool(true));
            tx.execute(
                "UPDATE steps SET state='succeeded',output=?3,failure=?4,worker=NULL,deadline_ms=NULL,chosen_branch='continue'
                 WHERE run_id=?1 AND node_id=?2",
                params![run, node.id, encode(&output)?, redact_summary(failure)],
            )?;
            event(tx, run, Some(&node.id), "step.continued", now)?;
            if crate::workflow_join::enabled(tx, run)? {
                crate::workflow_join::resolve(tx, run, &node.id, None, now)?;
            } else {
                tx.execute(
                    "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND parent_id=?2 AND state='waiting'",
                    params![run, node.id, now],
                )?;
            }
            crate::permission::settle_run(tx, run, now)?;
            refresh_run_telemetry(tx, run, now)?;
            complete_if_idle(tx, run, now)?;
            Ok(true)
        }
        OnError::RouteError => {
            let error_targets: Vec<String> = workflow
                .edges
                .iter()
                .filter(|edge| {
                    edge.from == node.id
                        && edge.from_port.as_ref().map(|port| port.as_str()) == Some("error")
                })
                .map(|edge| edge.to.clone())
                .collect();
            if error_targets.is_empty() {
                return Ok(false);
            }
            let mut output = input.clone();
            output.insert("error".into(), Value::Bool(true));
            output.insert("error_code".into(), Value::String(redact_summary(failure)));
            output.insert("routed_port".into(), Value::String("error".into()));
            tx.execute(
                "UPDATE steps SET state='succeeded',output=?3,failure=?4,worker=NULL,deadline_ms=NULL,chosen_branch='error'
                 WHERE run_id=?1 AND node_id=?2",
                params![run, node.id, encode(&output)?, redact_summary(failure)],
            )?;
            event(tx, run, Some(&node.id), "step.error_routed", now)?;
            if crate::workflow_join::enabled(tx, run)? {
                crate::workflow_join::resolve(
                    tx,
                    run,
                    &node.id,
                    crate::workflow_conditions::Port::parse("error").ok(),
                    now,
                )?;
            } else {
                let mut skip = Vec::new();
                for edge in workflow.edges.iter().filter(|edge| edge.from == node.id) {
                    let port = edge
                        .from_port
                        .as_ref()
                        .map(|port| port.as_str())
                        .unwrap_or("main");
                    if port == "error" {
                        tx.execute(
                            "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting'",
                            params![run, edge.to, now],
                        )?;
                    } else {
                        skip.push(edge.to.clone());
                    }
                }
                skip_descendants(tx, workflow, run, &node.id, &skip, now)?;
            }
            crate::permission::settle_run(tx, run, now)?;
            refresh_run_telemetry(tx, run, now)?;
            complete_if_idle(tx, run, now)?;
            Ok(true)
        }
    }
}

fn complete_if_idle(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let complete = tx.execute(
        "UPDATE runs SET state='succeeded',finished_ms=?2 WHERE id=?1
         AND NOT EXISTS(SELECT 1 FROM steps WHERE run_id=?1 AND state NOT IN ('succeeded','skipped'))",
        params![run, now],
    )?;
    if complete != 0 {
        event(tx, run, None, "run.succeeded", now)?;
    }
    Ok(())
}

pub fn reject_secrets(value: &Value) -> Result<()> {
    match value {
        Value::String(text) if contains_secret_material(text) => Err(Error::Invalid(
            "workflow bundles cannot include raw secret material".into(),
        )),
        Value::Array(items) => {
            for item in items {
                reject_secrets(item)?;
            }
            Ok(())
        }
        Value::Object(map) => {
            for (key, item) in map {
                let lowered = key.to_ascii_lowercase();
                if matches!(
                    lowered.as_str(),
                    "api_key" | "secret" | "token" | "password" | "authorization"
                ) {
                    return Err(Error::Invalid(
                        "workflow bundles may only reference secrets through api_key_env".into(),
                    ));
                }
                if contains_secret_material(key) {
                    return Err(Error::Invalid(
                        "workflow bundles cannot include raw secret material".into(),
                    ));
                }
                reject_secrets(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn unique_id(store: &SqliteStore, base: &str) -> Result<String> {
    if store.revision(base, None).is_err() {
        return Ok(base.to_owned());
    }
    for index in 2..1000 {
        let candidate = format!("{base}-{index}");
        if valid_id(&candidate) && store.revision(&candidate, None).is_err() {
            return Ok(candidate);
        }
    }
    Err(Error::Conflict("could not allocate a workflow id".into()))
}

fn rewrite_workflow_id(workflow: &mut Workflow, id: String) {
    workflow.id = id;
}

pub fn templates() -> Vec<WorkflowTemplate> {
    vec![
        hybrid_router(),
        research_routine(),
        resilient_pipeline(),
        crate::workflow_compare::arena_template(),
        crate::workflow_knowledge::rag_template(),
        crate::workflow_crew::research_crew_template(),
        crate::workflow_router::smart_fallback_template(),
        crate::workflow_human_input::human_reviewed_draft_template(),
        crate::workflow_code::data_pipeline_template(),
        crate::workflow_loop::classifier_template(),
        crate::workflow_guardrail::pii_safe_template(),
        crate::studio_triggers::webhook_triage_template(),
        crate::workflow_media::document_vision_template(),
        crate::workflow_notify::alert_triage_template(),
        crate::workflow_cache::cached_smart_pipeline_template(),
        crate::workflow_web_extract::web_research_digest_template(),
        crate::workflow_data_table::web_research_crm_template(),
    ]
}

pub fn template(id: &str) -> Result<WorkflowTemplate> {
    templates()
        .into_iter()
        .find(|item| item.id == id)
        .ok_or(Error::NotFound)
}

fn hybrid_router() -> WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 12,
        "id": "hybrid-standard-abliterated-router",
        "name": "Hybrid Standard + Abliterated Router",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":24,"y":150}},
            {"id":"route","kind":"switch","switch":{
                "rules":[{"branch":"abliterated","path":["task"],"op":"equals","value":"creative"}],
                "default_branch":"standard"
            },"position":{"x":200,"y":140}},
            {"id":"writer","kind":"agent","agent":{
                "profile_id":"local-writer","routing_classification":"standard","prompt":"Write a structured reply."
            },"retry":{"max_retries":1,"backoff_ms":20},"position":{"x":400,"y":36}},
            {"id":"creative","kind":"agent","agent":{
                "profile_id":"local-reviewer","routing_classification":"abliterated","prompt":"Write a freer creative reply."
            },"retry":{"max_retries":1,"backoff_ms":20},"position":{"x":400,"y":240}},
            {"id":"remember-standard","kind":"memory","memory":{
                "operation":"write","namespace":"studio","key":"hybrid-standard","value_path":["reply"],"scope":"workspace"
            },"on_error":"continue","position":{"x":590,"y":36}},
            {"id":"remember-abliterated","kind":"memory","memory":{
                "operation":"write","namespace":"studio","key":"hybrid-abliterated","value_path":["reply"],"scope":"workspace"
            },"on_error":"continue","position":{"x":590,"y":240}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"route","to_port":"main"},
            {"from":"route","from_port":"standard","to":"writer","to_port":"main"},
            {"from":"route","from_port":"abliterated","to":"creative","to_port":"main"},
            {"from":"writer","from_port":"main","to":"remember-standard","to_port":"main"},
            {"from":"creative","from_port":"main","to":"remember-abliterated","to_port":"main"}
        ]
    }))
    .expect("hybrid template");
    WorkflowTemplate {
        id: "hybrid-standard-abliterated-router".into(),
        name: "Hybrid Standard + Abliterated Router".into(),
        summary:
            "Routes a task through standard or abliterated agent branches, then stores the result."
                .into(),
        schema_version: 12,
        workflow,
        supporting: Vec::new(),
    }
}

fn research_routine() -> WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 12,
        "id": "autonomous-research-routine",
        "name": "Autonomous Research Routine",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":140}},
            {"id":"recall","kind":"memory","memory":{
                "operation":"read","namespace":"studio","key":"research-brief","scope":"workspace"
            },"on_error":"continue","position":{"x":250,"y":140}},
            {"id":"research","kind":"agent","agent":{
                "profile_id":"local-writer","prompt":"Research the brief and return findings."
            },"retry":{"max_retries":2,"backoff_ms":25},"position":{"x":470,"y":140}},
            {"id":"pause","kind":"checkpoint","checkpoint":{"label":"research-findings","action":"save"},"position":{"x":700,"y":140}},
            {"id":"store","kind":"memory","memory":{
                "operation":"write","namespace":"studio","key":"research-findings","value_path":["reply"],"scope":"workspace"
            },"position":{"x":920,"y":140}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"recall","to_port":"main"},
            {"from":"recall","from_port":"main","to":"research","to_port":"main"},
            {"from":"research","from_port":"main","to":"pause","to_port":"main"},
            {"from":"pause","from_port":"main","to":"store","to_port":"main"}
        ]
    }))
    .expect("research template");
    WorkflowTemplate {
        id: "autonomous-research-routine".into(),
        name: "Autonomous Research Routine".into(),
        summary:
            "Reads workspace memory, runs a research agent, checkpoints, then writes findings."
                .into(),
        schema_version: 12,
        workflow,
        supporting: Vec::new(),
    }
}

fn resilient_pipeline() -> WorkflowTemplate {
    let child: Workflow = serde_json::from_value(json!({
        "schema_version": 12,
        "id": "resilient-child-pipeline",
        "name": "Resilient child pipeline",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"manual","position":{"x":60,"y":120}},
            {"id":"mark","kind":"set","fields":{"nested":true},"retry":{"max_retries":1,"backoff_ms":10},"position":{"x":280,"y":120}}
        ],
        "edges":[{"from":"start","from_port":"main","to":"mark","to_port":"main"}]
    }))
    .expect("child template");
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 12,
        "id": "resilient-subworkflow-pipeline",
        "name": "Resilient Subworkflow Pipeline",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"nest","kind":"subworkflow","subworkflow":{
                "workflow_id":"resilient-child-pipeline","max_depth":4
            },"retry":{"max_retries":2,"backoff_ms":20},"on_error":"route_error","position":{"x":270,"y":140}},
            {"id":"worker","kind":"agent","agent":{
                "profile_id":"local-writer","prompt":"Continue the nested pipeline."
            },"retry":{"max_retries":1,"backoff_ms":20},"on_error":"continue","position":{"x":530,"y":60}},
            {"id":"recover","kind":"set","fields":{"recovered":true},"position":{"x":530,"y":250}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"nest","to_port":"main"},
            {"from":"nest","from_port":"main","to":"worker","to_port":"main"},
            {"from":"nest","from_port":"error","to":"recover","to_port":"main"}
        ]
    }))
    .expect("pipeline template");
    WorkflowTemplate {
        id: "resilient-subworkflow-pipeline".into(),
        name: "Resilient Subworkflow Pipeline".into(),
        summary: "Runs a nested workflow with retries and routes failures onto a recovery branch."
            .into(),
        schema_version: 12,
        workflow,
        supporting: vec![child],
    }
}

impl SqliteStore {
    pub fn run_telemetry(&self, run_id: i64) -> Result<RunTelemetry> {
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let mut statement = self.connection.prepare(
            "SELECT node_id,kind,status,attempts,retry_count,duration_ms,provider_id,model_class,
                    permission_decision,error_summary,output_summary,on_error,routed_port
             FROM workflow_node_telemetry WHERE run_id=?1",
        )?;
        let rows = statement.query_map([run_id], |row| {
            Ok(NodeTelemetry {
                node_id: row.get(0)?,
                kind: row.get(1)?,
                status: row.get(2)?,
                attempts: row.get(3)?,
                retry_count: row.get(4)?,
                duration_ms: row.get(5)?,
                provider_id: row.get(6)?,
                model_class: row.get(7)?,
                permission_decision: row.get(8)?,
                error_summary: row.get(9)?,
                output_summary: row.get(10)?,
                on_error: row.get(11)?,
                routed_port: row.get(12)?,
                pinned: false,
            })
        })?;
        let mut nodes = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for node in &mut nodes {
            if workflow
                .node(&node.node_id)
                .is_some_and(crate::workflow_pin::is_pinned)
            {
                node.pinned = true;
                node.duration_ms = 0;
            }
        }
        nodes.sort_by_key(|node| {
            workflow
                .nodes
                .iter()
                .position(|candidate| candidate.id == node.node_id)
                .unwrap_or(usize::MAX)
        });
        Ok(RunTelemetry {
            run_id,
            workflow_id: view.workflow_id,
            revision: view.revision,
            state: view.state,
            nodes,
        })
    }

    pub fn export_workflow(
        &self,
        id: &str,
        revision_number: Option<i64>,
    ) -> Result<WorkflowBundle> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        let revision = WorkflowStore::revision(self, id, revision_number)?;
        let bundle = WorkflowBundle {
            format: BUNDLE_KIND.into(),
            workflow: revision.workflow,
            revision: Some(revision.revision),
        };
        let encoded = serde_json::to_value(&bundle)
            .map_err(|_| Error::Invalid("workflow bundle could not be encoded".into()))?;
        let workspace = self.workflow_workspace_id(id)?;
        let variables = self.list_workspace_variables(&workspace)?;
        crate::workspace_vars::assert_known_variable_export_hygiene(&variables, &encoded)?;
        reject_secrets(&encoded)?;
        Ok(bundle)
    }

    pub fn import_workflow(&mut self, request: ImportRequest) -> Result<Revision> {
        if request.bundle.format != BUNDLE_KIND {
            return Err(Error::Invalid("unsupported workflow bundle format".into()));
        }
        reject_secrets(
            &serde_json::to_value(&request.bundle)
                .map_err(|_| Error::Invalid("invalid workflow bundle".into()))?,
        )?;
        let mut workflow = request.bundle.workflow;
        workflow.validate_manual()?;
        if let Some(id) = request.workflow_id {
            if !valid_id(&id) {
                return Err(Error::Invalid("invalid workflow id".into()));
            }
            rewrite_workflow_id(&mut workflow, id);
        } else if self.revision(&workflow.id, None).is_ok() {
            let next = unique_id(self, &workflow.id)?;
            rewrite_workflow_id(&mut workflow, next);
        }
        WorkflowStore::publish(
            self,
            Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            },
        )
    }

    /// Takes in one workflow document, as `reddington import` does.
    ///
    /// Without `replace` this is the Studio's import: a document whose id is
    /// taken becomes a new workflow under another id. With `replace` it
    /// becomes the next revision of the workflow that has its id, and a
    /// document equal to the stored one writes nothing.
    pub fn import_document(
        &mut self,
        workflow: Workflow,
        replace: bool,
        note: &str,
    ) -> Result<Imported> {
        check_import(&workflow)?;
        let stored = match WorkflowStore::revision(self, &workflow.id, None) {
            Ok(stored) => Some(stored),
            Err(Error::NotFound) => None,
            Err(error) => return Err(error),
        };
        match stored {
            Some(stored) if replace => {
                if stored.workflow == workflow {
                    return Ok(Imported::Unchanged(stored));
                }
                WorkflowStore::publish(
                    self,
                    Publication {
                        workflow,
                        expected_revision: Some(stored.revision),
                        version_note: Some(note.to_owned()),
                    },
                )
                .map(Imported::Updated)
            }
            _ => {
                let asked = workflow.id.clone();
                let revision = self.import_workflow(ImportRequest {
                    bundle: WorkflowBundle {
                        format: BUNDLE_KIND.into(),
                        workflow,
                        revision: None,
                    },
                    workflow_id: None,
                })?;
                let renamed_from = (revision.workflow.id != asked).then_some(asked);
                Ok(Imported::Created {
                    revision,
                    renamed_from,
                })
            }
        }
    }

    pub fn instantiate_template(&mut self, id: &str) -> Result<InstantiatedTemplate> {
        let template = template(id)?;
        let mut supporting = Vec::new();
        let mut remap = Vec::new();
        for mut child in template.supporting {
            child.validate_manual()?;
            let assigned = unique_id(self, &child.id)?;
            remap.push((child.id.clone(), assigned.clone()));
            rewrite_workflow_id(&mut child, assigned);
            supporting.push(WorkflowStore::publish(
                self,
                Publication {
                    workflow: child,
                    expected_revision: None,
                    version_note: None,
                },
            )?);
        }
        let mut workflow = template.workflow;
        self.bind_crew_template_providers(&mut workflow)?;
        self.bind_router_template_providers(&mut workflow)?;
        for node in &mut workflow.nodes {
            if let Some(binding) = &mut node.subworkflow
                && let Some((_, assigned)) =
                    remap.iter().find(|(from, _)| from == &binding.workflow_id)
            {
                binding.workflow_id = assigned.clone();
            }
        }
        let assigned = unique_id(self, &workflow.id)?;
        rewrite_workflow_id(&mut workflow, assigned);
        let published = WorkflowStore::publish(
            self,
            Publication {
                workflow,
                expected_revision: None,
                version_note: None,
            },
        )?;
        Ok(InstantiatedTemplate {
            template_id: template.id,
            workflow: published,
            supporting,
        })
    }
}

#[cfg(test)]
mod fetched_tests {
    use super::*;
    use serde_json::json;

    fn document() -> Value {
        json!({
            "schema_version": 26, "id": "fetched", "name": "Fetched", "permission_mode": "full_access",
            "nodes": [
                {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                {"id": "keep", "kind": "set", "fields": {"kept": true}}
            ],
            "edges": [{"from": "start", "from_port": "main", "to": "keep", "to_port": "main"}]
        })
    }

    fn refused(answer: Value) -> String {
        match bundle_from_fetched(answer) {
            Err(Error::Invalid(message)) => message,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn workflow_export_checks_known_workspace_values_in_each_revision() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let mut old = document();
        old["nodes"][1]["fields"]["kept"] = json!("buried-value");
        WorkflowStore::publish(
            &mut store,
            Publication {
                workflow: serde_json::from_value(old).unwrap(),
                expected_revision: None,
                version_note: None,
            },
        )
        .unwrap();
        store
            .connection
            .execute(
                "INSERT INTO workspace_variables VALUES ('legacy','default','LEGACY_SECRET','buried-value','',1,1)",
                [],
            )
            .unwrap();
        let error = store.export_workflow("fetched", None).unwrap_err();
        assert!(!error.to_string().contains("buried-value"));
        WorkflowStore::publish(
            &mut store,
            Publication {
                workflow: serde_json::from_value(document()).unwrap(),
                expected_revision: Some(1),
                version_note: None,
            },
        )
        .unwrap();
        assert_eq!(
            store.export_workflow("fetched", None).unwrap().revision,
            Some(2)
        );
        assert!(store.export_workflow("fetched", Some(1)).is_err());
    }

    #[test]
    fn the_three_forms_a_workflow_is_shared_in_become_one_bundle() {
        let plain = bundle_from_fetched(document()).unwrap();
        assert_eq!((plain.format.as_str(), plain.revision), (BUNDLE_KIND, None));
        assert_eq!(plain.workflow.id, "fetched");
        let wrapped = bundle_from_fetched(json!({ "workflow": document() })).unwrap();
        let bundle = bundle_from_fetched(
            json!({ "format": BUNDLE_KIND, "workflow": document(), "revision": 7 }),
        )
        .unwrap();
        assert_eq!(wrapped, plain);
        // The revision an export carried says nothing about this store.
        assert_eq!(bundle, plain);
        // Served as text (a raw file host), with or without a byte-order mark.
        let text = serde_json::to_string_pretty(&document()).unwrap();
        assert_eq!(
            bundle_from_fetched(Value::String(text.clone())).unwrap(),
            plain
        );
        assert_eq!(
            bundle_from_fetched(Value::String(format!("\u{feff}{text}"))).unwrap(),
            plain
        );
        // What comes back is what the import takes.
        let request: ImportRequest = serde_json::from_value(json!({ "bundle": plain })).unwrap();
        assert_eq!(request.bundle.workflow.id, "fetched");
    }

    #[test]
    fn what_is_not_a_workflow_is_refused_without_being_repeated() {
        let page = "<!doctype html><title>private-marker</title>";
        for answer in [
            Value::String(page.into()),
            Value::Null,
            json!([document()]),
            json!({ "private-marker": true }),
            json!({ "workflow": { "private-marker": true } }),
            json!("{\"half\": "),
        ] {
            let message = refused(answer);
            assert_eq!(
                message,
                "the address did not answer with a workflow document"
            );
            assert!(!message.contains("private-marker"));
        }
        assert_eq!(
            refused(json!({ "format": "another.bundle", "workflow": document() })),
            "unsupported workflow bundle format"
        );
        assert!(
            refused(json!({ "name": "From n8n", "nodes": [], "connections": {} }))
                .contains("n8n workflow export")
        );
    }

    #[test]
    fn a_fetched_document_passes_the_checks_of_every_import() {
        // Raw secret material is refused, as it is in a pasted bundle.
        let mut leaking = document();
        leaking["nodes"][1]["fields"]["kept"] = json!(format!(
            "{}{}",
            "sk-", "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKL"
        ));
        assert!(refused(leaking).contains("secret"));
        // And so is a document that is not a valid workflow.
        let mut broken = document();
        broken["edges"][0]["to"] = json!("nowhere");
        assert!(bundle_from_fetched(broken).is_err());
    }
}

#[cfg(test)]
mod provider_wait_tests {
    use super::*;
    use crate::ports::Failure;
    use serde_json::json;

    fn node(retry: Option<Value>) -> Node {
        let mut node = json!({"id": "ask", "kind": "set", "fields": {}});
        if let Some(retry) = retry {
            node["retry"] = retry;
        }
        serde_json::from_value(node).unwrap()
    }

    #[test]
    fn a_step_waits_what_the_provider_asked_or_its_own_delay_whichever_is_longer() {
        let plain = node(None);
        let wait = |node: &Node, attempt, cause| retry_plan(node, attempt, cause, None);
        // The node's own delays: 100 ms, then 200 ms.
        assert_eq!(wait(&plain, 1, Failure::Transient), RetryPlan::After(100));
        assert_eq!(wait(&plain, 2, Failure::Transient), RetryPlan::After(200));
        assert_eq!(
            wait(&plain, 1, Failure::InvalidOutput),
            RetryPlan::After(100)
        );
        assert_eq!(
            wait(&plain, 1, Failure::Throttled(9)),
            RetryPlan::After(9_000)
        );
        assert_eq!(
            wait(&plain, 2, Failure::Throttled(1)),
            RetryPlan::After(1_000)
        );
        // Nothing asked: the node's own delay, not none.
        assert_eq!(
            wait(&plain, 2, Failure::Throttled(0)),
            RetryPlan::After(200)
        );

        // A provider cannot shorten the delay a node was given.
        let slow = node(Some(json!({"max_retries": 2, "backoff_ms": 5_000})));
        assert_eq!(
            wait(&slow, 1, Failure::Throttled(2)),
            RetryPlan::After(5_000)
        );
        assert_eq!(
            wait(&slow, 1, Failure::Throttled(5)),
            RetryPlan::After(5_000)
        );
        assert_eq!(
            wait(&slow, 1, Failure::Throttled(6)),
            RetryPlan::After(6_000)
        );
    }

    #[test]
    fn a_wait_asked_is_kept_whole_or_the_step_is_not_tried_again() {
        let plain = node(None);
        assert_eq!(MAX_PROVIDER_WAIT_MS, 300_000);
        // Five minutes is waited for, to the millisecond.
        assert_eq!(
            retry_plan(&plain, 1, Failure::Throttled(299), None),
            RetryPlan::After(299_000)
        );
        assert_eq!(
            retry_plan(&plain, 1, Failure::Throttled(300), None),
            RetryPlan::After(300_000)
        );
        // One second more is never cut down to five minutes: no retry at all.
        for asked in [301, 900, 3_600, 86_400, u32::MAX] {
            assert_eq!(
                retry_plan(&plain, 1, Failure::Throttled(asked), None),
                RetryPlan::AskedTooLong,
                "{asked}"
            );
            // Whatever the run has left, and whatever the node's own delay.
            assert_eq!(
                retry_plan(&plain, 2, Failure::Throttled(asked), Some(1)),
                RetryPlan::AskedTooLong
            );
        }
        let slow = node(Some(json!({"max_retries": 2, "backoff_ms": 5_000})));
        assert_eq!(
            retry_plan(&slow, 1, Failure::Throttled(301), None),
            RetryPlan::AskedTooLong
        );
    }

    #[test]
    fn a_wait_that_does_not_end_before_the_runs_time_is_not_begun() {
        let plain = node(None);
        let asked = Failure::Throttled(30);
        // The run would be over at the very millisecond the step is due.
        assert_eq!(
            retry_plan(&plain, 1, asked, Some(30_001)),
            RetryPlan::After(30_000)
        );
        assert_eq!(
            retry_plan(&plain, 1, asked, Some(30_000)),
            RetryPlan::PastRunTime
        );
        assert_eq!(
            retry_plan(&plain, 1, asked, Some(2_000)),
            RetryPlan::PastRunTime
        );
        // A run already past its time has nothing left.
        assert_eq!(
            retry_plan(&plain, 1, asked, Some(0)),
            RetryPlan::PastRunTime
        );
        assert_eq!(
            retry_plan(&plain, 1, asked, Some(-5)),
            RetryPlan::PastRunTime
        );
        // The node's own longer delay is the wait that has to fit.
        let slow = node(Some(json!({"max_retries": 2, "backoff_ms": 5_000})));
        assert_eq!(
            retry_plan(&slow, 1, Failure::Throttled(2), Some(4_000)),
            RetryPlan::PastRunTime
        );
        assert_eq!(
            retry_plan(&slow, 1, Failure::Throttled(2), Some(5_001)),
            RetryPlan::After(5_000)
        );
        // A failure that names no wait is tried again as before: the run's
        // time ends it, not this.
        assert_eq!(
            retry_plan(&plain, 1, Failure::Transient, Some(1)),
            RetryPlan::After(100)
        );
        assert_eq!(
            retry_plan(&plain, 1, Failure::Throttled(0), Some(1)),
            RetryPlan::After(100)
        );
    }

    #[test]
    fn the_failure_says_what_was_asked_and_what_was_done_about_it() {
        let asked = "transient: the provider asked for 7 s before another call";
        let cause = Failure::Throttled(7);
        assert_eq!(failure_label(cause), asked);
        // Received and scheduled, side by side.
        assert_eq!(
            planned_label(cause, Some(RetryPlan::After(7_000))),
            format!("{asked}; scheduled 7 s after this one")
        );
        assert_eq!(
            planned_label(cause, Some(RetryPlan::After(12_500))),
            format!("{asked}; scheduled 13 s after this one")
        );
        assert_eq!(
            planned_label(Failure::Throttled(900), Some(RetryPlan::AskedTooLong)),
            "transient: the provider asked for 900 s before another call, \
             longer than the 300 s a step waits; not tried again"
        );
        assert_eq!(
            planned_label(cause, Some(RetryPlan::PastRunTime)),
            format!("{asked}, and the run's time ends before that; not tried again")
        );
        // No attempt left: only what was asked.
        assert_eq!(planned_label(cause, None), asked);
        // Nothing asked: nothing said about a wait.
        assert_eq!(failure_label(Failure::Throttled(0)), "transient");
        for plan in [None, Some(RetryPlan::After(100))] {
            assert_eq!(planned_label(Failure::Transient, plan), "transient");
            assert_eq!(planned_label(Failure::Throttled(0), plan), "transient");
            assert_eq!(
                planned_label(Failure::InvalidOutput, plan),
                "invalid_output"
            );
        }
    }

    #[test]
    fn a_throttled_call_is_a_transient_failure_that_says_what_was_asked() {
        assert_eq!(Failure::Throttled(4).code(), "transient");
        assert!(Failure::Throttled(4).retryable());
        assert_eq!(
            failure_label(Failure::Throttled(4)),
            "transient: the provider asked for 4 s before another call"
        );
        assert_eq!(failure_label(Failure::Transient), "transient");
        assert_eq!(failure_label(Failure::InvalidOutput), "invalid_output");
        assert_eq!(failure_label(Failure::Stopped), "stopped");
        // Retried as a transient failure is: by default, and not past the last attempt.
        let plain = node(None);
        assert!(should_retry(&plain, Failure::Throttled(4).retryable(), 1));
        assert!(!should_retry(
            &plain,
            Failure::Throttled(4).retryable(),
            crate::model::MAX_ATTEMPTS
        ));
    }
}
