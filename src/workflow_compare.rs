//! Schema-13 model and agent compare / arena node.
use crate::agent_profiles::{AgentBinding, ResolvedRoute};
use crate::model::{
    Error, Node, NodeKind, Payload, Result, Workflow, payload_at_path, valid_id,
    valid_payload_path, valid_text,
};
use crate::model_providers::{Classification, ModelProvider, ProviderKind};
use crate::permission::{PermissionMode, action_class_for, effective_mode, requires_approval};
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::workflow_model::{self, DispatchRequest};
use crate::workflow_resilience::{redact_reply, redact_summary};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

fn json_error(_: serde_json::Error) -> Error {
    Error::Invalid("invalid JSON".into())
}
use std::time::Instant;

pub const IR_VERSION: u32 = 13;
pub(crate) const SCHEMA_VERSION: i64 = 34;
pub const MAX_CANDIDATES: usize = 8;
pub const MIN_CANDIDATES: usize = 2;
const MAX_PROMPT: usize = 4_096;
const MAX_SUMMARY: usize = 240;
const MAX_REPLY: usize = 8_192;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workflow_compare_results (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    candidate_id TEXT NOT NULL,
    provider_id TEXT,
    agent_id TEXT,
    model_class TEXT CHECK(model_class IS NULL OR model_class IN ('standard','abliterated')),
    latency_ms INTEGER NOT NULL CHECK(latency_ms >= 0),
    status TEXT NOT NULL CHECK(status IN ('ok','error','planned','skipped')),
    output_summary TEXT,
    winner INTEGER NOT NULL DEFAULT 0 CHECK(winner IN (0,1)),
    PRIMARY KEY (run_id, node_id, candidate_id)
);
CREATE INDEX IF NOT EXISTS workflow_compare_results_run
    ON workflow_compare_results(run_id, node_id);
CREATE TABLE IF NOT EXISTS workflow_compare_picks (
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    winner_candidate_id TEXT NOT NULL,
    picked_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id)
);
PRAGMA user_version=34;
";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompareStrategy {
    #[default]
    All,
    Fastest,
    FirstOk,
    ManualPick,
}

impl CompareStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Fastest => "fastest",
            Self::FirstOk => "first_ok",
            Self::ManualPick => "manual_pick",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareCandidate {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_classification: Option<Classification>,
}

impl CompareCandidate {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid compare candidate id".into()));
        }
        if self.provider_id.is_none() && self.agent_id.is_none() {
            return Err(Error::Invalid(
                "compare candidates require a provider_id or agent_id".into(),
            ));
        }
        if self
            .provider_id
            .as_deref()
            .is_some_and(|value| !valid_id(value))
        {
            return Err(Error::Invalid("invalid compare provider id".into()));
        }
        if self
            .agent_id
            .as_deref()
            .is_some_and(|value| !valid_id(value))
        {
            return Err(Error::Invalid("invalid compare agent id".into()));
        }
        if self
            .model_id
            .as_deref()
            .is_some_and(|value| value.trim().is_empty() || value.len() > 160)
        {
            return Err(Error::Invalid("invalid compare model id".into()));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareBinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_path: Option<Vec<String>>,
    #[serde(default)]
    pub strategy: CompareStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_field: Option<String>,
    pub candidates: Vec<CompareCandidate>,
}

impl CompareBinding {
    pub fn validate(&self) -> Result<()> {
        match (&self.prompt, &self.prompt_path) {
            (Some(prompt), None) if valid_text(prompt, MAX_PROMPT, true) => {}
            (None, Some(path)) if valid_payload_path(path) => {}
            (Some(prompt), Some(path))
                if valid_text(prompt, MAX_PROMPT, true) && valid_payload_path(path) => {}
            _ => {
                return Err(Error::Invalid(
                    "compare nodes require a prompt, a prompt path, or both".into(),
                ));
            }
        }
        if self
            .output_field
            .as_deref()
            .is_some_and(|value| !valid_id(value))
        {
            return Err(Error::Invalid("invalid compare output field".into()));
        }
        if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&self.candidates.len()) {
            return Err(Error::Invalid(
                "compare nodes require 2 to 8 candidates".into(),
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        for candidate in &self.candidates {
            candidate.validate()?;
            if !seen.insert(candidate.id.as_str()) {
                return Err(Error::Invalid("duplicate compare candidate id".into()));
            }
        }
        Ok(())
    }

    pub fn output_key(&self) -> &str {
        self.output_field.as_deref().unwrap_or("reply")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResolvedCandidate {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub model_class: String,
    pub locality: String,
    pub permission_mode: PermissionMode,
    pub requires_approval: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CandidateResult {
    pub candidate_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    pub model_class: String,
    pub latency_ms: i64,
    pub status: String,
    pub output_summary: String,
    #[serde(default)]
    pub winner: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompareRunView {
    pub run_id: i64,
    pub node_id: String,
    pub strategy: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winner_candidate_id: Option<String>,
    pub candidates: Vec<CandidateResult>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WinnerPick {
    pub candidate_id: String,
}

pub struct PreparedCandidate {
    pub resolved: ResolvedCandidate,
    pub kind: CandidateKind,
}

pub enum CandidateKind {
    Provider(Box<DispatchRequest>),
    Agent {
        route: Box<ResolvedRoute>,
        request: Box<DispatchRequest>,
        fallback: Option<Box<DispatchRequest>>,
    },
}

pub struct CandidateOutcome {
    pub result: CandidateResult,
    pub reply: Option<String>,
}

fn classification_str(value: Classification) -> &'static str {
    match value {
        Classification::Standard => "standard",
        Classification::Abliterated => "abliterated",
    }
}

fn locality_str(value: crate::model_providers::Locality) -> &'static str {
    match value {
        crate::model_providers::Locality::Local => "local",
        crate::model_providers::Locality::Cloud => "cloud",
    }
}

pub fn assemble_prompt(binding: &CompareBinding, input: &Payload) -> Result<String> {
    assemble_prompt_with(binding, input, &|text| Ok(text.to_owned()))
}

fn assemble_prompt_with(
    binding: &CompareBinding,
    input: &Payload,
    render: &impl Fn(&str) -> Result<String>,
) -> Result<String> {
    let mut parts = Vec::new();
    if let Some(prompt) = &binding.prompt {
        parts.push(prompt.clone());
    }
    // Values from prompt_path are literal data.
    if let Some(path) = &binding.prompt_path {
        let value = payload_at_path(input, path)
            .ok_or_else(|| Error::Invalid("prompt path is missing from the step input".into()))?;
        parts.push(match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        });
    }
    let prompt = parts.join("\n\n");
    if prompt.trim().is_empty() || prompt.len() > 8_192 {
        return Err(Error::Invalid(
            "assembled compare prompt is empty or too large".into(),
        ));
    }
    if binding.prompt.is_some()
        && let Some(first) = parts.first_mut()
    {
        *first = render(first)?;
    }
    let rendered = parts.join("\n\n");
    if rendered.len() > crate::workspace_vars::MAX_TEMPLATE {
        return Err(Error::Invalid(
            "rendered compare prompt is too large".into(),
        ));
    }
    Ok(rendered)
}

fn synthetic_agent(node: &Node, candidate: &CompareCandidate, prompt: &str) -> Result<Node> {
    let agent_id = candidate
        .agent_id
        .clone()
        .ok_or_else(|| Error::Invalid("compare agent candidate is missing agent_id".into()))?;
    let mut agent = node.clone();
    agent.kind = NodeKind::Agent;
    agent.compare = None;
    agent.model = None;
    agent.agent_id = Some(agent_id.clone());
    agent.agent = Some(AgentBinding {
        profile_id: Some(agent_id),
        harness: None,
        provider_id: candidate.provider_id.clone(),
        fallback_provider_id: None,
        routing_classification: candidate.routing_classification,
        routing_locality: None,
        skill_ids: None,
        system_instructions: None,
        prompt: Some(prompt.to_owned()),
        prompt_path: None,
        output_field: Some("reply".into()),
        max_depth: None,
        timeout_ms: None,
        allowed_skills: None,
        allowed_tools: None,
        max_tool_iterations: None,
        sandbox: None,
    });
    Ok(agent)
}

fn provider_secret_env(provider: &ModelProvider) -> Option<String> {
    provider.api_key_env.clone()
}

impl SqliteStore {
    pub(crate) fn validate_workflow_compare(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::Compare || node.compare.is_some())
            {
                return Err(Error::Invalid(
                    "compare nodes require workflow schema_version 13".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::Compare {
                continue;
            }
            let binding = node
                .compare
                .as_ref()
                .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
            binding.validate()?;
            for candidate in &binding.candidates {
                self.resolve_candidate(workflow, node, candidate)?;
            }
        }
        Ok(())
    }

    pub fn resolve_candidate(
        &self,
        workflow: &Workflow,
        node: &Node,
        candidate: &CompareCandidate,
    ) -> Result<ResolvedCandidate> {
        candidate.validate()?;
        let mode = effective_mode(workflow, node);
        let class = action_class_for(node);
        if let Some(agent_id) = &candidate.agent_id {
            let prompt = node
                .compare
                .as_ref()
                .and_then(|binding| binding.prompt.clone())
                .unwrap_or_else(|| "Compare candidate.".into());
            let agent_node = synthetic_agent(node, candidate, &prompt)?;
            let route = self.resolve_agent_route(workflow, &agent_node)?;
            let provider = self.model_provider(&route.provider_id)?;
            if !provider.enabled {
                return Err(Error::Invalid(format!(
                    "model provider {} is disabled",
                    provider.id
                )));
            }
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Invalid(
                    "ACP providers cannot run compare candidates yet".into(),
                ));
            }
            let model_class = candidate
                .routing_classification
                .unwrap_or(route.classification);
            return Ok(ResolvedCandidate {
                id: candidate.id.clone(),
                provider_id: Some(route.provider_id),
                agent_id: Some(agent_id.clone()),
                model_class: classification_str(model_class).into(),
                locality: locality_str(route.locality).into(),
                permission_mode: mode,
                requires_approval: requires_approval(mode, class)
                    || (mode == PermissionMode::Plan
                        && class != crate::permission::ActionClass::Safe),
                api_key_env: provider_secret_env(&provider),
            });
        }
        let provider_id = candidate
            .provider_id
            .as_deref()
            .ok_or_else(|| Error::Invalid("compare candidate is missing a provider".into()))?;
        let provider = self.model_provider(provider_id)?;
        if !provider.enabled {
            return Err(Error::Invalid(format!(
                "model provider {} is disabled",
                provider.id
            )));
        }
        if provider.kind == ProviderKind::Acp {
            return Err(Error::Invalid(
                "ACP providers cannot run compare candidates yet".into(),
            ));
        }
        if provider.secret_required && !provider.secret_configured {
            return Err(Error::Invalid(
                "referenced provider secret is not configured".into(),
            ));
        }
        let model_class = candidate
            .routing_classification
            .unwrap_or(provider.classification);
        Ok(ResolvedCandidate {
            id: candidate.id.clone(),
            provider_id: Some(provider.id.clone()),
            agent_id: None,
            model_class: classification_str(model_class).into(),
            locality: locality_str(provider.locality).into(),
            permission_mode: mode,
            requires_approval: requires_approval(mode, class)
                || (mode == PermissionMode::Plan && class != crate::permission::ActionClass::Safe),
            api_key_env: provider_secret_env(&provider),
        })
    }

    pub fn prepare_compare(
        &self,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
    ) -> Result<(CompareBinding, String, Vec<PreparedCandidate>)> {
        self.prepare_compare_with(workflow, node, input, &|text| {
            self.interpolate_workflow_text(&workflow.id, text, input)
        })
    }

    pub fn prepare_compare_for_run(
        &self,
        run_id: i64,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
    ) -> Result<(CompareBinding, String, Vec<PreparedCandidate>)> {
        self.prepare_compare_with(workflow, node, input, &|text| {
            self.interpolate_run_text(run_id, text, input)
        })
    }

    fn prepare_compare_with(
        &self,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
        render: &impl Fn(&str) -> Result<String>,
    ) -> Result<(CompareBinding, String, Vec<PreparedCandidate>)> {
        if node.kind != NodeKind::Compare {
            return Err(Error::Invalid("expected a compare node".into()));
        }
        let binding = node
            .compare
            .clone()
            .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
        binding.validate()?;
        let prompt = assemble_prompt_with(&binding, input, render)?;
        let mut prepared = Vec::new();
        for candidate in &binding.candidates {
            let resolved = self.resolve_candidate(workflow, node, candidate)?;
            if candidate.agent_id.is_some() {
                let agent_node = synthetic_agent(node, candidate, &prompt)?;
                let dispatch = self.prepare_agent_dispatch_with(
                    workflow,
                    &agent_node,
                    input,
                    render,
                    Some(&prompt),
                )?;
                let request = Box::new(crate::agent_profiles::dispatch_request(&dispatch, false));
                let fallback = dispatch
                    .fallback
                    .as_ref()
                    .map(|_| Box::new(crate::agent_profiles::dispatch_request(&dispatch, true)));
                prepared.push(PreparedCandidate {
                    resolved,
                    kind: CandidateKind::Agent {
                        route: Box::new(dispatch.route),
                        request,
                        fallback,
                    },
                });
            } else {
                let provider_id = candidate.provider_id.as_deref().ok_or_else(|| {
                    Error::Invalid("compare provider candidate is missing provider_id".into())
                })?;
                let request = workflow_model::prepare_assembled(
                    self,
                    provider_id,
                    candidate.model_id.clone(),
                    None,
                    &prompt,
                    input,
                )?;
                prepared.push(PreparedCandidate {
                    resolved,
                    kind: CandidateKind::Provider(Box::new(request)),
                });
            }
        }
        Ok((binding, prompt, prepared))
    }

    pub fn planned_compare_output(
        &self,
        workflow: &Workflow,
        node: &Node,
        mut input: Payload,
    ) -> Result<Payload> {
        let binding = node
            .compare
            .as_ref()
            .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
        let mut resolved = Vec::new();
        for candidate in &binding.candidates {
            resolved.push(self.resolve_candidate(workflow, node, candidate)?);
        }
        input.insert("planned".into(), Value::Bool(true));
        input.insert("node_id".into(), Value::String(node.id.clone()));
        input.insert("kind".into(), json!("compare"));
        input.insert("strategy".into(), json!(binding.strategy.as_str()));
        input.insert(
            "candidates".into(),
            serde_json::to_value(&resolved).map_err(json_error)?,
        );
        let encoded = serde_json::to_string(&input).unwrap_or_default();
        if crate::model_providers::contains_secret_material(&encoded) {
            return Err(Error::Invalid(
                "planned output cannot include secret material".into(),
            ));
        }
        crate::model::validate_payload(&input)?;
        Ok(input)
    }

    pub fn persist_compare_results(
        &self,
        run_id: i64,
        node_id: &str,
        results: &[CandidateResult],
    ) -> Result<()> {
        self.connection.execute(
            "DELETE FROM workflow_compare_results WHERE run_id=?1 AND node_id=?2",
            params![run_id, node_id],
        )?;
        for result in results {
            let summary = redact_summary(&result.output_summary);
            if crate::model_providers::contains_secret_material(&summary) {
                return Err(Error::Invalid(
                    "compare output cannot include secret material".into(),
                ));
            }
            self.connection.execute(
                "INSERT INTO workflow_compare_results(
                    run_id,node_id,candidate_id,provider_id,agent_id,model_class,
                    latency_ms,status,output_summary,winner
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    run_id,
                    node_id,
                    result.candidate_id,
                    result.provider_id,
                    result.agent_id,
                    result.model_class,
                    result.latency_ms,
                    result.status,
                    summary,
                    i64::from(result.winner),
                ],
            )?;
        }
        Ok(())
    }

    pub fn persist_planned_compare(
        &self,
        run_id: i64,
        workflow: &Workflow,
        node: &Node,
    ) -> Result<()> {
        let binding = node
            .compare
            .as_ref()
            .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
        let mut results = Vec::new();
        for candidate in &binding.candidates {
            let resolved = self.resolve_candidate(workflow, node, candidate)?;
            results.push(CandidateResult {
                candidate_id: resolved.id,
                provider_id: resolved.provider_id,
                agent_id: resolved.agent_id,
                model_class: resolved.model_class,
                latency_ms: 0,
                status: "planned".into(),
                output_summary: format!(
                    "planned {} / {}",
                    resolved.permission_mode.as_str(),
                    if resolved.requires_approval {
                        "approval"
                    } else {
                        "open"
                    }
                ),
                winner: false,
            });
        }
        self.persist_compare_results(run_id, &node.id, &results)
    }

    pub fn compare_results(&self, run_id: i64) -> Result<Vec<CompareRunView>> {
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let mut views = Vec::new();
        for node in workflow
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Compare)
        {
            views.push(self.compare_node_results(run_id, &node.id, node)?);
        }
        Ok(views)
    }

    fn compare_node_results(
        &self,
        run_id: i64,
        node_id: &str,
        node: &Node,
    ) -> Result<CompareRunView> {
        let strategy = node
            .compare
            .as_ref()
            .map(|binding| binding.strategy.as_str())
            .unwrap_or("all")
            .to_owned();
        let winner = self
            .connection
            .query_row(
                "SELECT winner_candidate_id FROM workflow_compare_picks
                 WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        let mut statement = self.connection.prepare(
            "SELECT candidate_id,provider_id,agent_id,model_class,latency_ms,status,output_summary,winner
             FROM workflow_compare_results WHERE run_id=?1 AND node_id=?2
             ORDER BY candidate_id",
        )?;
        let rows = statement.query_map(params![run_id, node_id], |row| {
            Ok(CandidateResult {
                candidate_id: row.get(0)?,
                provider_id: row.get(1)?,
                agent_id: row.get(2)?,
                model_class: row
                    .get::<_, Option<String>>(3)?
                    .unwrap_or_else(|| "standard".into()),
                latency_ms: row.get(4)?,
                status: row.get(5)?,
                output_summary: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                winner: row.get::<_, i64>(7)? == 1,
            })
        })?;
        Ok(CompareRunView {
            run_id,
            node_id: node_id.to_owned(),
            strategy,
            winner_candidate_id: winner,
            candidates: rows.collect::<rusqlite::Result<Vec<_>>>()?,
        })
    }

    pub fn pick_compare_winner(
        &mut self,
        run_id: i64,
        node_id: &str,
        candidate_id: &str,
        now: i64,
    ) -> Result<CompareRunView> {
        if !valid_id(node_id) || !valid_id(candidate_id) {
            return Err(Error::Invalid("invalid compare winner pick".into()));
        }
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let node = workflow.node(node_id).ok_or(Error::NotFound)?.clone();
        if node.kind != NodeKind::Compare {
            return Err(Error::Invalid("winner picks require a compare node".into()));
        }
        let exists: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workflow_compare_results
             WHERE run_id=?1 AND node_id=?2 AND candidate_id=?3",
            params![run_id, node_id, candidate_id],
            |row| row.get(0),
        )?;
        if exists == 0 {
            return Err(Error::NotFound);
        }
        let tx = self.write()?;
        tx.execute(
            "UPDATE workflow_compare_results SET winner=0 WHERE run_id=?1 AND node_id=?2",
            params![run_id, node_id],
        )?;
        tx.execute(
            "UPDATE workflow_compare_results SET winner=1
             WHERE run_id=?1 AND node_id=?2 AND candidate_id=?3",
            params![run_id, node_id, candidate_id],
        )?;
        tx.execute(
            "INSERT INTO workflow_compare_picks(run_id,node_id,winner_candidate_id,picked_ms)
             VALUES(?1,?2,?3,?4)
             ON CONFLICT(run_id,node_id) DO UPDATE SET
                winner_candidate_id=excluded.winner_candidate_id,
                picked_ms=excluded.picked_ms",
            params![run_id, node_id, candidate_id, now],
        )?;
        if let Some(output) = tx
            .query_row(
                "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
        {
            let mut payload: Payload = decode(&output)?;
            payload.insert(
                "winner_candidate_id".into(),
                Value::String(candidate_id.to_owned()),
            );
            if let Some(summary) = tx
                .query_row(
                    "SELECT output_summary FROM workflow_compare_results
                     WHERE run_id=?1 AND node_id=?2 AND candidate_id=?3",
                    params![run_id, node_id, candidate_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten()
            {
                let field = node
                    .compare
                    .as_ref()
                    .map(CompareBinding::output_key)
                    .unwrap_or("reply");
                payload.insert(field.to_owned(), Value::String(summary));
            }
            crate::model::validate_payload(&payload)?;
            tx.execute(
                "UPDATE steps SET output=?3 WHERE run_id=?1 AND node_id=?2",
                params![run_id, node_id, encode(&payload)?],
            )?;
        }
        tx.commit()?;
        self.compare_node_results(run_id, node_id, &node)
    }

    pub fn execute_compare_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        let view = crate::ports::ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        if dry_run {
            let output =
                self.planned_compare_output(&workflow, &claim.node, claim.input.clone())?;
            self.persist_planned_compare(claim.run_id, &workflow, &claim.node)?;
            return crate::ports::ExecutionQueue::finish(self, claim, &output, now);
        }
        match self.local_compare_outcomes(&workflow, &claim.node, &claim.input) {
            Ok((output, results)) => {
                self.persist_compare_results(claim.run_id, &claim.node.id, &results)?;
                crate::ports::ExecutionQueue::finish(self, claim, &output, now)
            }
            Err(_) => crate::ports::ExecutionQueue::fail(
                self,
                claim,
                crate::ports::Failure::InvalidOutput,
                now,
            ),
        }
    }

    fn local_compare_outcomes(
        &self,
        workflow: &Workflow,
        node: &Node,
        input: &Payload,
    ) -> Result<(Payload, Vec<CandidateResult>)> {
        let binding = node
            .compare
            .as_ref()
            .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
        let prompt = assemble_prompt(binding, input)?;
        let mut outcomes = Vec::new();
        for candidate in &binding.candidates {
            let started = Instant::now();
            let resolved = self.resolve_candidate(workflow, node, candidate)?;
            let reply = if candidate.agent_id.is_some() {
                let agent_node = synthetic_agent(node, candidate, &prompt)?;
                let route = self.resolve_agent_route(workflow, &agent_node)?;
                SqliteStore::local_agent_reply(&route, input)
            } else {
                format!(
                    "{} [{} {}]: {}",
                    resolved.provider_id.clone().unwrap_or_default(),
                    resolved.model_class,
                    resolved.locality,
                    prompt
                )
            };
            let latency_ms = started.elapsed().as_millis() as i64;
            outcomes.push(CandidateOutcome {
                result: CandidateResult {
                    candidate_id: resolved.id,
                    provider_id: resolved.provider_id,
                    agent_id: resolved.agent_id,
                    model_class: resolved.model_class,
                    latency_ms,
                    status: "ok".into(),
                    output_summary: redact_summary(&reply),
                    winner: false,
                },
                reply: Some(reply),
            });
        }
        apply_strategy(node, input, binding, outcomes)
    }
}

fn tx_provider(
    tx: &Transaction<'_>,
    provider_id: &str,
) -> Result<(
    Classification,
    crate::model_providers::Locality,
    Option<String>,
    bool,
)> {
    tx.query_row(
        "SELECT classification, locality, api_key_env, enabled FROM model_providers WHERE id=?1",
        [provider_id],
        |row| {
            let classification: String = row.get(0)?;
            let locality: String = row.get(1)?;
            Ok((
                classification,
                locality,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)? == 1,
            ))
        },
    )
    .optional()?
    .ok_or(Error::NotFound)
    .and_then(|(classification, locality, env, enabled)| {
        if !enabled {
            return Err(Error::Invalid(format!(
                "model provider {provider_id} is disabled"
            )));
        }
        let classification = match classification.as_str() {
            "abliterated" => Classification::Abliterated,
            _ => Classification::Standard,
        };
        let locality = match locality.as_str() {
            "cloud" => crate::model_providers::Locality::Cloud,
            _ => crate::model_providers::Locality::Local,
        };
        Ok((classification, locality, env, enabled))
    })
}

pub fn planned_compare_tx(
    tx: &Transaction<'_>,
    workflow: &Workflow,
    node: &Node,
    mut input: Payload,
    run_id: i64,
) -> Result<Payload> {
    let binding = node
        .compare
        .as_ref()
        .ok_or_else(|| Error::Invalid("compare nodes require a compare binding".into()))?;
    let mode = effective_mode(workflow, node);
    let class = action_class_for(node);
    let requires = requires_approval(mode, class)
        || (mode == PermissionMode::Plan && class != crate::permission::ActionClass::Safe);
    let mut resolved = Vec::new();
    let mut results = Vec::new();
    for candidate in &binding.candidates {
        let (provider_id, model_class, locality, api_key_env) =
            if let Some(agent_id) = &candidate.agent_id {
                let row = tx
                    .query_row(
                        "SELECT provider_id, routing_classification, routing_locality
                         FROM agent_profiles WHERE id=?1",
                        [agent_id],
                        |row| {
                            Ok((
                                row.get::<_, Option<String>>(0)?,
                                row.get::<_, Option<String>>(1)?,
                                row.get::<_, Option<String>>(2)?,
                            ))
                        },
                    )
                    .optional()?
                    .ok_or(Error::NotFound)?;
                let provider_id = candidate
                    .provider_id
                    .clone()
                    .or(row.0)
                    .unwrap_or_else(|| "llama-local".into());
                let (provider_class, provider_locality, env, _) = tx_provider(tx, &provider_id)?;
                let model_class =
                    candidate
                        .routing_classification
                        .unwrap_or(match row.1.as_deref() {
                            Some("abliterated") => Classification::Abliterated,
                            Some("standard") => Classification::Standard,
                            _ => provider_class,
                        });
                let locality = match row.2.as_deref() {
                    Some("cloud") => crate::model_providers::Locality::Cloud,
                    Some("local") => crate::model_providers::Locality::Local,
                    _ => provider_locality,
                };
                (Some(provider_id), model_class, locality, env)
            } else {
                let provider_id = candidate.provider_id.clone().ok_or_else(|| {
                    Error::Invalid("compare candidate is missing a provider".into())
                })?;
                let (provider_class, locality, env, _) = tx_provider(tx, &provider_id)?;
                (
                    Some(provider_id),
                    candidate.routing_classification.unwrap_or(provider_class),
                    locality,
                    env,
                )
            };
        let resolved_candidate = ResolvedCandidate {
            id: candidate.id.clone(),
            provider_id: provider_id.clone(),
            agent_id: candidate.agent_id.clone(),
            model_class: classification_str(model_class).into(),
            locality: locality_str(locality).into(),
            permission_mode: mode,
            requires_approval: requires,
            api_key_env,
        };
        results.push(CandidateResult {
            candidate_id: resolved_candidate.id.clone(),
            provider_id: resolved_candidate.provider_id.clone(),
            agent_id: resolved_candidate.agent_id.clone(),
            model_class: resolved_candidate.model_class.clone(),
            latency_ms: 0,
            status: "planned".into(),
            output_summary: format!(
                "planned {} / {}",
                mode.as_str(),
                if requires { "approval" } else { "open" }
            ),
            winner: false,
        });
        resolved.push(resolved_candidate);
    }
    persist_planned_tx(tx, run_id, node, &results)?;
    input.insert("planned".into(), Value::Bool(true));
    input.insert("node_id".into(), Value::String(node.id.clone()));
    input.insert("kind".into(), json!("compare"));
    input.insert("strategy".into(), json!(binding.strategy.as_str()));
    input.insert(
        "candidates".into(),
        serde_json::to_value(&resolved).map_err(json_error)?,
    );
    let encoded = serde_json::to_string(&input).unwrap_or_default();
    if crate::model_providers::contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "planned output cannot include secret material".into(),
        ));
    }
    crate::model::validate_payload(&input)?;
    Ok(input)
}

pub async fn dispatch_candidate(prepared: &PreparedCandidate, input: &Payload) -> CandidateOutcome {
    let started = Instant::now();
    let (status, reply) = match &prepared.kind {
        CandidateKind::Provider(request) => match workflow_model::dispatch(request).await {
            Ok(text) => ("ok", Some(text)),
            Err(_) => ("error", None),
        },
        CandidateKind::Agent {
            route,
            request,
            fallback,
        } => {
            if crate::agent_profiles::can_dispatch(&request.provider) {
                match workflow_model::dispatch(request).await {
                    Ok(text) => ("ok", Some(text)),
                    Err(_) => {
                        if let Some(fallback) = fallback
                            && crate::agent_profiles::can_dispatch(&fallback.provider)
                        {
                            match workflow_model::dispatch(fallback.as_ref()).await {
                                Ok(text) => ("ok", Some(text)),
                                Err(_) => ("error", None),
                            }
                        } else {
                            // A candidate whose model was asked and failed has no answer:
                            // it does not win as the fastest with an invented one.
                            ("error", None)
                        }
                    }
                }
            } else {
                ("ok", Some(SqliteStore::local_agent_reply(route, input)))
            }
        }
    };
    let latency_ms = started.elapsed().as_millis() as i64;
    let summary = reply
        .as_deref()
        .map(redact_summary)
        .unwrap_or_else(|| "candidate failed".into());
    CandidateOutcome {
        result: CandidateResult {
            candidate_id: prepared.resolved.id.clone(),
            provider_id: prepared.resolved.provider_id.clone(),
            agent_id: prepared.resolved.agent_id.clone(),
            model_class: prepared.resolved.model_class.clone(),
            latency_ms,
            status: status.into(),
            output_summary: summary,
            winner: false,
        },
        reply,
    }
}

pub fn apply_strategy(
    node: &Node,
    input: &Payload,
    binding: &CompareBinding,
    mut outcomes: Vec<CandidateOutcome>,
) -> Result<(Payload, Vec<CandidateResult>)> {
    let winner_id = match binding.strategy {
        CompareStrategy::All | CompareStrategy::ManualPick => None,
        CompareStrategy::FirstOk => outcomes
            .iter()
            .find(|item| item.result.status == "ok")
            .map(|item| item.result.candidate_id.clone()),
        CompareStrategy::Fastest => outcomes
            .iter()
            .filter(|item| item.result.status == "ok")
            .min_by_key(|item| item.result.latency_ms)
            .map(|item| item.result.candidate_id.clone()),
    };
    if matches!(
        binding.strategy,
        CompareStrategy::FirstOk | CompareStrategy::Fastest
    ) && winner_id.is_none()
    {
        return Err(Error::Invalid("no compare candidate succeeded".into()));
    }
    if outcomes.iter().all(|item| item.result.status != "ok")
        && !outcomes.iter().any(|item| item.result.status == "planned")
    {
        return Err(Error::Invalid("all compare candidates failed".into()));
    }
    if let Some(winner) = &winner_id {
        for outcome in &mut outcomes {
            outcome.result.winner = outcome.result.candidate_id == *winner;
        }
    }
    let results: Vec<CandidateResult> = outcomes.iter().map(|item| item.result.clone()).collect();
    let mut output = input.clone();
    output.insert("kind".into(), json!("compare"));
    output.insert("strategy".into(), json!(binding.strategy.as_str()));
    output.insert(
        "comparisons".into(),
        serde_json::to_value(&results).map_err(json_error)?,
    );
    if let Some(winner) = winner_id {
        output.insert("winner_candidate_id".into(), Value::String(winner.clone()));
        if let Some(reply) = outcomes
            .iter()
            .find(|item| item.result.candidate_id == winner)
            .and_then(|item| item.reply.clone())
        {
            output.insert(
                binding.output_key().to_owned(),
                Value::String(redact_reply(&reply, MAX_REPLY)),
            );
        }
    } else if binding.strategy == CompareStrategy::All
        && let Some(reply) = outcomes
            .iter()
            .find(|item| item.result.status == "ok")
            .and_then(|item| item.reply.clone())
    {
        output.insert(
            binding.output_key().to_owned(),
            Value::String(redact_reply(&reply, MAX_REPLY)),
        );
    }
    if binding.strategy == CompareStrategy::ManualPick {
        output.insert("awaiting_pick".into(), Value::Bool(true));
    }
    let _ = node;
    let _ = MAX_SUMMARY;
    crate::model::validate_payload(&output)?;
    Ok((output, results))
}

pub fn arena_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 13,
        "id": "model-arena-standard-vs-abliterated",
        "name": "Model Arena: Standard vs Abliterated",
        "permission_mode": "auto",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"arena","kind":"compare","compare":{
                "prompt":"Compare a structured standard reply with a freer abliterated reply.",
                "prompt_path":["prompt"],
                "strategy":"manual_pick",
                "output_field":"reply",
                "candidates":[
                    {"id":"standard","agent_id":"local-writer","routing_classification":"standard"},
                    {"id":"abliterated","agent_id":"local-reviewer","routing_classification":"abliterated"}
                ]
            },"position":{"x":280,"y":140}},
            {"id":"store","kind":"memory","memory":{
                "operation":"write","namespace":"studio","key":"arena-winner","value_path":["reply"],"scope":"workspace"
            },"on_error":"continue","position":{"x":540,"y":150}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"arena","to_port":"main"},
            {"from":"arena","from_port":"main","to":"store","to_port":"main"}
        ]
    }))
    .expect("arena template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "model-arena-standard-vs-abliterated".into(),
        name: "Model Arena: Standard vs Abliterated".into(),
        summary: "Fans the same prompt across standard and abliterated candidates, then records a winner pick.".into(),
        schema_version: 13,
        workflow,
        supporting: Vec::new(),
    }
}

pub(crate) fn persist_planned_tx(
    tx: &Transaction<'_>,
    run_id: i64,
    node: &Node,
    results: &[CandidateResult],
) -> Result<()> {
    tx.execute(
        "DELETE FROM workflow_compare_results WHERE run_id=?1 AND node_id=?2",
        params![run_id, node.id],
    )?;
    for result in results {
        tx.execute(
            "INSERT INTO workflow_compare_results(
                run_id,node_id,candidate_id,provider_id,agent_id,model_class,
                latency_ms,status,output_summary,winner
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                run_id,
                node.id,
                result.candidate_id,
                result.provider_id,
                result.agent_id,
                result.model_class,
                result.latency_ms,
                result.status,
                redact_summary(&result.output_summary),
                i64::from(result.winner),
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workflow;
    use serde_json::json;

    fn compare_workflow(strategy: &str) -> Workflow {
        serde_json::from_value(json!({
            "schema_version": 13,
            "id": "arena",
            "name": "Arena",
            "permission_mode": "auto",
            "nodes": [
                {"id":"start","kind":"manual"},
                {"id":"arena","kind":"compare","compare":{
                    "prompt":"Answer briefly.",
                    "strategy": strategy,
                    "candidates":[
                        {"id":"standard","agent_id":"local-writer","routing_classification":"standard"},
                        {"id":"cloud","provider_id":"llama-local","routing_classification":"standard"}
                    ]
                }}
            ],
            "edges":[{"from":"start","from_port":"main","to":"arena","to_port":"main"}]
        }))
        .unwrap()
    }

    #[test]
    fn agent_and_comparison_prompts_are_run_local_and_render_data_once() {
        use crate::ports::ExecutionQueue;
        let mut store = SqliteStore::open(":memory:").unwrap();
        store
            .create_model_provider(
                serde_json::from_value(json!({
                    "id":"scope-model", "name":"Scope model","kind":"openai_compatible",
                    "classification":"standard","locality":"local","model_id":"scripted",
                    "base_url":"http://127.0.0.1:9/v1","enabled":true
                }))
                .unwrap(),
                "test-owner",
                1,
            )
            .unwrap();
        store
            .create_agent_profile(
                serde_json::from_value(json!({
                    "id":"scope-profile","name":"Scope profile","harness":"local_agent",
                    "provider_id":"scope-model","permission_mode":"full_access",
                    "system_instructions":"Profile {{trigger.prompt}}"
                }))
                .unwrap(),
                "test-owner",
                2,
            )
            .unwrap();
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version":32,"id":"agent-compare-scope","name":"Agent compare scope",
            "permission_mode":"full_access",
            "nodes":[
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"agent","kind":"agent","agent":{
                    "provider_id":"scope-model","harness":"openai_compatible",
                    "prompt":"Agent {{trigger.prompt}} / {{later.marker}}"
                }},
                {"id":"compare","kind":"compare","compare":{
                    "prompt":"Compare {{trigger.prompt}} / {{later.marker}}","prompt_path":["prompt"],
                    "strategy":"fastest","candidates":[
                        {"id":"plain","provider_id":"scope-model"},
                        {"id":"profile","agent_id":"scope-profile","provider_id":"scope-model"}
                    ]
                }},
                {"id":"later","kind":"set","fields":{"marker":"previous-run-only"}}
            ],
            "edges":[
                {"from":"start","from_port":"main","to":"agent","to_port":"main"},
                {"from":"agent","from_port":"main","to":"compare","to_port":"main"},
                {"from":"compare","from_port":"main","to":"later","to_port":"main"}
            ]
        })).unwrap();
        store
            .publish(crate::model::Publication {
                workflow: workflow.clone(),
                expected_revision: None,
                version_note: None,
            })
            .unwrap();
        let start = |prompt: &str| crate::model::StartRun {
            workflow_id: "agent-compare-scope".into(),
            input: Payload::from_iter([
                ("prompt".into(), json!(prompt)),
                ("private_marker".into(), json!("should-not-expand")),
            ]),
            idempotency_key: None,
            revision: None,
            stop_after: None,
        };
        let first = store.submit(start("old"), 3).unwrap();
        for now in 4..20 {
            let Some(claim) = store.claim("scope-worker", now).unwrap() else {
                break;
            };
            let mut output = claim.input.clone();
            if claim.node.id == "later" {
                output.insert("marker".into(), json!("previous-run-only"));
            }
            store.finish(&claim, &output, now).unwrap();
        }
        assert_eq!(store.run(first.run_id).unwrap().state, "succeeded");
        let second = store
            .submit(start("new {{input.private_marker}}"), 30)
            .unwrap();
        let input = start("new {{input.private_marker}}").input;
        let agent = store
            .prepare_agent_dispatch_for_run(
                second.run_id,
                &workflow,
                workflow.node("agent").unwrap(),
                &input,
            )
            .unwrap();
        let (_, prompt, candidates) = store
            .prepare_compare_for_run(
                second.run_id,
                &workflow,
                workflow.node("compare").unwrap(),
                &input,
            )
            .unwrap();
        let safe = |prompt: &str| {
            assert!(prompt.contains("new {{input.private_marker}}"), "{prompt}");
            assert!(prompt.contains("{{later.marker}}"), "{prompt}");
            assert!(!prompt.contains("should-not-expand"), "{prompt}");
            assert!(!prompt.contains("previous-run-only"), "{prompt}");
        };
        safe(&agent.prompt);
        safe(&prompt);
        for candidate in candidates {
            match candidate.kind {
                CandidateKind::Provider(request) => safe(&request.prompt),
                CandidateKind::Agent { request, .. } => safe(&request.prompt),
            }
        }
    }

    #[test]
    fn compare_nodes_require_schema_thirteen() {
        let workflow = compare_workflow("all");
        workflow.validate_manual().unwrap();
        let mut legacy = workflow.clone();
        legacy.schema_version = 12;
        assert!(legacy.validate_manual().is_err());
        let v1: Workflow = serde_json::from_value(json!({
            "schema_version":1,"id":"demo","name":"Demo",
            "nodes":[{"id":"start","kind":"manual"},{"id":"set","kind":"set","fields":{"x":1}}],
            "edges":[{"from":"start","to":"set"}]
        }))
        .unwrap();
        v1.validate_manual().unwrap();
    }

    #[test]
    fn rejects_secret_material_in_compare_summaries() {
        assert_eq!(redact_summary("token sk-secret-value"), "[redacted]");
        let binding = CompareBinding {
            prompt: Some("Hello".into()),
            prompt_path: None,
            strategy: CompareStrategy::All,
            output_field: None,
            candidates: vec![
                CompareCandidate {
                    id: "a".into(),
                    provider_id: Some("llama-local".into()),
                    agent_id: None,
                    model_id: None,
                    routing_classification: None,
                },
                CompareCandidate {
                    id: "b".into(),
                    provider_id: None,
                    agent_id: Some("local-writer".into()),
                    model_id: None,
                    routing_classification: Some(Classification::Abliterated),
                },
            ],
        };
        binding.validate().unwrap();
        let encoded = serde_json::to_string(&binding).unwrap();
        assert!(!encoded.contains("api_key"));
        assert!(!encoded.contains("sk-"));
    }
}
