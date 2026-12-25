//! Persistent multi-model Arena comparisons across standard, abliterated, local, and cloud providers.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{
    Classification, Locality, ModelProvider, ProviderKind, contains_secret_material,
};
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_budget::{estimate_cost, estimate_tokens};
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_model::DispatchRequest;
use crate::workflow_resilience::redact_summary;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const SCHEMA_VERSION: i64 = 49;
const _: () = assert!(SCHEMA_VERSION > crate::credential_profiles::SCHEMA_VERSION);

const MAX_PROMPT: usize = 8_192;
const MAX_NOTES: usize = 400;
const MAX_OUTPUT: usize = 8_192;
const MAX_LIST: usize = 100;
const MIN_CANDIDATES: usize = 2;
const MAX_CANDIDATES: usize = 4;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS arena_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    prompt TEXT NOT NULL,
    system_prompt TEXT NOT NULL DEFAULT '',
    candidates_json TEXT NOT NULL,
    results_json TEXT NOT NULL,
    winner_index INTEGER,
    notes TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS arena_runs_workspace
    ON arena_runs(workspace_id, created_at DESC, id);
CREATE TABLE IF NOT EXISTS workflow_tests (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    input_payload_json TEXT NOT NULL,
    assertions_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at)
);
CREATE INDEX IF NOT EXISTS workflow_tests_workflow
    ON workflow_tests(workspace_id, workflow_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS workflow_test_runs (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    total INTEGER NOT NULL,
    passed INTEGER NOT NULL,
    failed INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    results_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_test_runs_workflow
    ON workflow_test_runs(workspace_id, workflow_id, created_at DESC, id);
PRAGMA user_version=49;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArenaCandidate {
    pub provider_id: String,
    pub model_id: String,
    pub model_tier: String,
    pub location: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArenaCandidateDraft {
    pub provider_id: String,
    #[serde(default)]
    pub model_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArenaResult {
    pub candidate_index: usize,
    pub provider_id: String,
    pub model_id: String,
    pub output: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub latency_ms: i64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArenaRun {
    pub id: String,
    pub workspace_id: String,
    pub prompt: String,
    pub system_prompt: String,
    pub candidates: Vec<ArenaCandidate>,
    pub results: Vec<ArenaResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub winner_index: Option<i64>,
    pub notes: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArenaRunRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub candidates: Vec<ArenaCandidateDraft>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArenaVoteRequest {
    pub winner_index: i64,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PreparedArenaCandidate {
    pub candidate: ArenaCandidate,
    pub provider: ModelProvider,
    pub prompt: String,
}

fn new_id(tx: &Transaction<'_>) -> Result<String> {
    let hex: String = tx.query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
    Ok(format!("arena-{hex}"))
}

fn classification_label(value: Classification) -> &'static str {
    match value {
        Classification::Standard => "standard",
        Classification::Abliterated => "abliterated",
    }
}

fn locality_label(value: Locality) -> &'static str {
    match value {
        Locality::Local => "local",
        Locality::Cloud => "cloud",
    }
}

fn reject_secrets(value: &str, label: &str) -> Result<()> {
    if contains_secret_material(value) {
        return Err(Error::Invalid(format!(
            "{label} must not include secret material"
        )));
    }
    Ok(())
}

fn assemble_prompt(system_prompt: &str, prompt: &str) -> String {
    if system_prompt.trim().is_empty() {
        prompt.to_owned()
    } else {
        format!("{system_prompt}\n\n{prompt}")
    }
}

pub fn dispatch_request(prepared: &PreparedArenaCandidate) -> DispatchRequest {
    DispatchRequest {
        system_prompt: None,
        provider: prepared.provider.clone(),
        model_id: prepared.candidate.model_id.clone(),
        prompt: prepared.prompt.clone(),
        skill_markdown: None,
        images: Vec::new(),
    }
}

pub fn score_result(
    index: usize,
    prepared: &PreparedArenaCandidate,
    output: Option<String>,
    error: Option<&str>,
    latency_ms: i64,
) -> ArenaResult {
    let prompt_tokens = estimate_tokens(&prepared.prompt);
    match output {
        Some(text) => {
            let redacted = redact_summary(&text);
            let completion = estimate_tokens(&redacted);
            let cost = if prepared.provider.locality == Locality::Local {
                0.0
            } else {
                estimate_cost(
                    prompt_tokens,
                    completion,
                    prepared.provider.input_cost_per_1m,
                    prepared.provider.output_cost_per_1m,
                )
            };
            ArenaResult {
                candidate_index: index,
                provider_id: prepared.candidate.provider_id.clone(),
                model_id: prepared.candidate.model_id.clone(),
                output: redacted.chars().take(MAX_OUTPUT).collect(),
                status: "ok".into(),
                error: None,
                latency_ms,
                tokens_in: prompt_tokens,
                tokens_out: completion,
                cost_usd: cost,
            }
        }
        None => ArenaResult {
            candidate_index: index,
            provider_id: prepared.candidate.provider_id.clone(),
            model_id: prepared.candidate.model_id.clone(),
            output: String::new(),
            status: "error".into(),
            error: Some(
                error
                    .unwrap_or("provider request failed")
                    .chars()
                    .take(240)
                    .collect(),
            ),
            latency_ms,
            tokens_in: prompt_tokens,
            tokens_out: 0,
            cost_usd: 0.0,
        },
    }
}

fn to_sql(error: Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<ArenaRun> {
    let candidates: Vec<ArenaCandidate> = decode(&row.get::<_, String>(4)?).map_err(to_sql)?;
    let results: Vec<ArenaResult> = decode(&row.get::<_, String>(5)?).map_err(to_sql)?;
    Ok(ArenaRun {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        prompt: row.get(2)?,
        system_prompt: row.get(3)?,
        candidates,
        results,
        winner_index: row.get(6)?,
        notes: row.get(7)?,
        created_at: row.get(8)?,
    })
}

const RUN_SELECT: &str = "SELECT id, workspace_id, prompt, system_prompt, candidates_json, results_json, winner_index, notes, created_at FROM arena_runs";

impl SqliteStore {
    pub fn prepare_arena_run(
        &self,
        request: ArenaRunRequest,
    ) -> Result<(String, String, String, Vec<PreparedArenaCandidate>)> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        if !valid_text(&request.prompt, MAX_PROMPT, true) {
            return Err(Error::Invalid("arena prompt is empty or too large".into()));
        }
        reject_secrets(&request.prompt, "arena prompt")?;
        let system_prompt = request.system_prompt.unwrap_or_default();
        if !system_prompt.is_empty() && !valid_text(&system_prompt, MAX_PROMPT, true) {
            return Err(Error::Invalid("arena system prompt is too large".into()));
        }
        if !system_prompt.is_empty() {
            reject_secrets(&system_prompt, "arena system prompt")?;
        }
        if !(MIN_CANDIDATES..=MAX_CANDIDATES).contains(&request.candidates.len()) {
            return Err(Error::Invalid("arena requires 2 to 4 candidates".into()));
        }
        let assembled = assemble_prompt(&system_prompt, &request.prompt);
        if assembled.len() > 16_384 {
            return Err(Error::Invalid("assembled arena prompt is too large".into()));
        }
        let mut prepared = Vec::new();
        for draft in request.candidates {
            if !valid_id(&draft.provider_id) {
                return Err(Error::Invalid("invalid arena provider id".into()));
            }
            let provider = self.model_provider(&draft.provider_id)?;
            if !provider.enabled {
                return Err(Error::Invalid(format!(
                    "model provider {} is disabled",
                    draft.provider_id
                )));
            }
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Invalid(
                    "ACP providers cannot run the model arena yet".into(),
                ));
            }
            let model_id = draft
                .model_id
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| provider.model_id.clone());
            if !valid_text(&model_id, 120, false) {
                return Err(Error::Invalid("invalid arena model id".into()));
            }
            reject_secrets(&model_id, "arena model id")?;
            let model_tier = classification_label(provider.classification).to_owned();
            let location = locality_label(provider.locality).to_owned();
            let label = format!("{} · {}", provider.name, model_id);
            prepared.push(PreparedArenaCandidate {
                candidate: ArenaCandidate {
                    provider_id: provider.id.clone(),
                    model_id,
                    model_tier,
                    location,
                    label,
                },
                provider,
                prompt: assembled.clone(),
            });
        }
        Ok((workspace_id, request.prompt, system_prompt, prepared))
    }

    pub fn save_arena_run(
        &mut self,
        workspace_id: &str,
        prompt: &str,
        system_prompt: &str,
        candidates: &[ArenaCandidate],
        results: &[ArenaResult],
        now: i64,
    ) -> Result<ArenaRun> {
        let tx = self.write()?;
        let id = new_id(&tx)?;
        tx.execute(
            "INSERT INTO arena_runs(
                id, workspace_id, prompt, system_prompt, candidates_json, results_json,
                winner_index, notes, created_at
             ) VALUES(?1,?2,?3,?4,?5,?6,NULL,'',?7)",
            params![
                id,
                workspace_id,
                prompt,
                system_prompt,
                encode(&candidates)?,
                encode(&results)?,
                now
            ],
        )?;
        tx.commit()?;
        self.arena_run(&id, workspace_id)
    }

    pub fn list_arena_runs(&self, workspace_id: &str, limit: usize) -> Result<Vec<ArenaRun>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let limit = limit.clamp(1, MAX_LIST) as i64;
        let mut statement = self.connection.prepare(&format!(
            "{RUN_SELECT} WHERE workspace_id=?1 ORDER BY created_at DESC, id DESC LIMIT ?2"
        ))?;
        let rows = statement.query_map(params![workspace_id, limit], read_run)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn arena_run(&self, id: &str, workspace_id: &str) -> Result<ArenaRun> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid arena run id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{RUN_SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                read_run,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn vote_arena_run(
        &mut self,
        id: &str,
        workspace_id: &str,
        vote: ArenaVoteRequest,
    ) -> Result<ArenaRun> {
        let current = self.arena_run(id, workspace_id)?;
        if vote.winner_index < 0 || vote.winner_index as usize >= current.candidates.len() {
            return Err(Error::Invalid(
                "winner_index is outside the candidate list".into(),
            ));
        }
        let notes = vote.notes.unwrap_or_default();
        if !notes.is_empty() && !valid_text(&notes, MAX_NOTES, true) {
            return Err(Error::Invalid("arena notes are too large".into()));
        }
        if !notes.is_empty() {
            reject_secrets(&notes, "arena notes")?;
        }
        let tx = self.write()?;
        tx.execute(
            "UPDATE arena_runs SET winner_index=?1, notes=?2 WHERE id=?3 AND workspace_id=?4",
            params![vote.winner_index, notes, id, current.workspace_id],
        )?;
        tx.commit()?;
        let voted = self.arena_run(id, &current.workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &voted.workspace_id,
                entity_type: "arena",
                entity_id: &voted.id,
                entity_name: "Arena comparison",
                action: "vote",
                summary: "Voted Arena winner",
                metadata: serde_json::json!({ "winner_index": voted.winner_index }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(voted)
    }

    pub fn delete_arena_run(&mut self, id: &str, workspace_id: &str) -> Result<()> {
        let current = self.arena_run(id, workspace_id)?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM arena_runs WHERE id=?1 AND workspace_id=?2",
            params![current.id, current.workspace_id],
        )?;
        tx.commit()?;
        Ok(())
    }
}

pub fn reject_secret_payload(value: &Value) -> Result<()> {
    let encoded = serde_json::to_string(value).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "arena payload must not include secret material".into(),
        ));
    }
    Ok(())
}
