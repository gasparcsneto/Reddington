//! Workspace-scoped multi-model evaluation suites, scoring, and persisted run matrices.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::{ModelProvider, ProviderKind, contains_secret_material};
use crate::prompt_library::render_template;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_model::DispatchRequest;
use crate::workflow_resilience::redact_summary;
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub const MAX_SUITES: i64 = 64;
pub const MAX_CASES: usize = 32;
pub const MAX_TARGET_PROVIDERS: usize = 8;
const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 512;
const MAX_ASSERT_TEXT: usize = 512;
const MAX_OUTPUT: usize = 8_192;
const MAX_REGEX: usize = 256;
#[path = "eval_grouped_regex.rs"]
mod grouped_regex;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegexDialect {
    Legacy,
    Grouped,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalAssertions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<StringList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_contains: Option<StringList>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex: Option<String>,
    /// Opt-in grouped syntax; absent preserves all historical pattern semantics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regex_dialect: Option<RegexDialect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json_valid: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_latency_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StringList {
    One(String),
    Many(Vec<String>),
}

impl StringList {
    fn values(&self) -> Vec<&str> {
        match self {
            Self::One(value) => vec![value.as_str()],
            Self::Many(values) => values.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalCase {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub variables: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    #[serde(default)]
    pub assertions: EvalAssertions,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalSuiteDraft {
    pub id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prompt_template_id: Option<String>,
    #[serde(default)]
    pub cases: Vec<EvalCase>,
    #[serde(default)]
    pub target_provider_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalSuite {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_template_id: Option<String>,
    pub cases: Vec<EvalCase>,
    pub target_provider_ids: Vec<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalRunRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub provider_ids: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssertionScore {
    pub kind: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalCaseResult {
    pub case_id: String,
    pub case_name: String,
    pub provider_id: String,
    pub classification: String,
    pub locality: String,
    pub status: String,
    pub passed: bool,
    pub latency_ms: i64,
    pub output: String,
    pub assertions: Vec<AssertionScore>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderEvalSummary {
    pub provider_id: String,
    pub classification: String,
    pub locality: String,
    pub cases: u64,
    pub passed: u64,
    pub pass_rate: f64,
    pub average_latency_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalRunSummary {
    pub suite_id: String,
    pub workspace_id: String,
    pub providers: Vec<ProviderEvalSummary>,
    pub cases: u64,
    pub passed: u64,
    pub failed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvalRun {
    pub id: String,
    pub suite_id: String,
    pub workspace_id: String,
    pub status: String,
    pub summary: EvalRunSummary,
    pub results: Vec<EvalCaseResult>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct PreparedEvalCase {
    pub case_id: String,
    pub case_name: String,
    pub prompt: String,
    pub assertions: EvalAssertions,
}

#[derive(Clone, Debug)]
pub struct PreparedEvalTarget {
    pub provider: ModelProvider,
    pub request_model_id: String,
}

#[derive(Clone, Debug)]
pub struct PreparedEvalRun {
    pub run_id: String,
    pub suite: EvalSuite,
    pub cases: Vec<PreparedEvalCase>,
    pub targets: Vec<PreparedEvalTarget>,
}

const SUITE_SELECT: &str = "SELECT id,workspace_id,name,description,prompt_template_id,cases_json,target_provider_ids_json,created_at,updated_at FROM eval_suites";
const RUN_SELECT: &str = "SELECT id,suite_id,workspace_id,status,summary_json,results_json,created_at,completed_at FROM eval_runs";

fn read_suite(row: &Row<'_>) -> rusqlite::Result<EvalSuite> {
    Ok(EvalSuite {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        prompt_template_id: row.get(4)?,
        cases: decode(&row.get::<_, String>(5)?).map_err(to_sql)?,
        target_provider_ids: decode(&row.get::<_, String>(6)?).map_err(to_sql)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<EvalRun> {
    Ok(EvalRun {
        id: row.get(0)?,
        suite_id: row.get(1)?,
        workspace_id: row.get(2)?,
        status: row.get(3)?,
        summary: decode(&row.get::<_, String>(4)?).map_err(to_sql)?,
        results: decode(&row.get::<_, String>(5)?).map_err(to_sql)?,
        created_at: row.get(6)?,
        completed_at: row.get(7)?,
    })
}

fn to_sql(error: Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn validate_assert_text(value: &str) -> Result<()> {
    if !valid_text(value, MAX_ASSERT_TEXT, true) {
        return Err(Error::Invalid("invalid evaluation assertion text".into()));
    }
    Ok(())
}

impl EvalAssertions {
    fn validate(&self) -> Result<()> {
        if let Some(values) = &self.contains {
            for value in values.values() {
                validate_assert_text(value)?;
            }
        }
        if let Some(values) = &self.not_contains {
            for value in values.values() {
                validate_assert_text(value)?;
            }
        }
        if let Some(pattern) = &self.regex {
            validate_assert_text(pattern)?;
            if pattern.len() > MAX_REGEX {
                return Err(Error::Invalid("regex assertion exceeds 256 bytes".into()));
            }
            regex_program(pattern, self.regex_dialect)?;
        } else if self.regex_dialect.is_some() {
            return Err(Error::Invalid(
                "regex_dialect requires a regex assertion".into(),
            ));
        }
        if self
            .max_latency_ms
            .is_some_and(|value| !(1..=120_000).contains(&value))
        {
            return Err(Error::Invalid(
                "max_latency_ms must be an integer from 1 to 120000".into(),
            ));
        }
        Ok(())
    }
}

impl EvalCase {
    fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid evaluation case id".into()));
        }
        if !valid_text(&self.name, MAX_NAME, false) || contains_secret_material(&self.name) {
            return Err(Error::Invalid("invalid evaluation case name".into()));
        }
        if let Some(input) = &self.input
            && (!valid_text(input, 8_192, true) || contains_secret_material(input))
        {
            return Err(Error::Invalid("invalid evaluation case input".into()));
        }
        if contains_secret_material(&Value::Object(self.variables.clone()).to_string()) {
            return Err(Error::Invalid(
                "evaluation variables cannot include raw secret material".into(),
            ));
        }
        self.assertions.validate()
    }
}

impl EvalSuiteDraft {
    pub fn validate(&self) -> Result<String> {
        if !valid_id(&self.id) {
            return Err(Error::Invalid("invalid evaluation suite id".into()));
        }
        let workspace_id = resolve_workspace_id(self.workspace_id.as_deref())?;
        if !valid_text(&self.name, MAX_NAME, false) || contains_secret_material(&self.name) {
            return Err(Error::Invalid("invalid evaluation suite name".into()));
        }
        if self.description.len() > MAX_DESCRIPTION
            || (!self.description.is_empty()
                && !valid_text(&self.description, MAX_DESCRIPTION, true))
            || contains_secret_material(&self.description)
        {
            return Err(Error::Invalid(
                "invalid evaluation suite description".into(),
            ));
        }
        if let Some(template_id) = &self.prompt_template_id
            && !valid_id(template_id)
        {
            return Err(Error::Invalid("invalid prompt template id".into()));
        }
        if self.cases.is_empty() || self.cases.len() > MAX_CASES {
            return Err(Error::Invalid(
                "evaluation suites require 1 to 32 cases".into(),
            ));
        }
        let mut seen = BTreeSet::new();
        for case in &self.cases {
            case.validate()?;
            if !seen.insert(case.id.as_str()) {
                return Err(Error::Invalid("duplicate evaluation case id".into()));
            }
        }
        if self.target_provider_ids.is_empty()
            || self.target_provider_ids.len() > MAX_TARGET_PROVIDERS
        {
            return Err(Error::Invalid(
                "evaluation suites require 1 to 8 target providers".into(),
            ));
        }
        let mut providers = BTreeSet::new();
        for id in &self.target_provider_ids {
            if !valid_id(id) || !providers.insert(id.as_str()) {
                return Err(Error::Invalid("invalid evaluation provider id".into()));
            }
        }
        Ok(workspace_id)
    }
}

fn assemble_eval_prompt(system_prompt: &str, user_prompt: &str) -> Result<String> {
    let mut parts = Vec::new();
    if !system_prompt.trim().is_empty() {
        parts.push(system_prompt.trim().to_owned());
    }
    if !user_prompt.trim().is_empty() {
        parts.push(user_prompt.trim().to_owned());
    }
    let prompt = parts.join("\n\n");
    if prompt.trim().is_empty() || prompt.len() > 8_192 {
        return Err(Error::Invalid(
            "assembled evaluation prompt is empty or too large".into(),
        ));
    }
    if contains_secret_material(&prompt) {
        return Err(Error::Invalid(
            "evaluation prompt cannot include raw secret material".into(),
        ));
    }
    Ok(prompt)
}

fn extract_json_candidate(output: &str) -> &str {
    let trimmed = output.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let rest = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest)
            .trim_start();
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim();
        }
    }
    trimmed
}

pub fn score_assertions(
    assertions: &EvalAssertions,
    output: &str,
    latency_ms: i64,
) -> Vec<AssertionScore> {
    let mut scores = Vec::new();
    if let Some(values) = &assertions.contains {
        for value in values.values() {
            let passed = output.contains(value);
            scores.push(AssertionScore {
                kind: "contains".into(),
                passed,
                detail: (!passed).then(|| format!("missing {value}")),
            });
        }
    }
    if let Some(values) = &assertions.not_contains {
        for value in values.values() {
            let passed = !output.contains(value);
            scores.push(AssertionScore {
                kind: "not_contains".into(),
                passed,
                detail: (!passed).then(|| format!("found {value}")),
            });
        }
    }
    if let Some(pattern) = &assertions.regex {
        let result = regex_program(pattern, assertions.regex_dialect)
            .and_then(|program| program.is_match(output));
        let (passed, detail) = match result {
            Ok(true) => (true, None),
            Ok(false) => (false, Some(format!("did not match {pattern}"))),
            Err(Error::Invalid(reason)) => (
                false,
                Some(format!("regex evaluation incomplete: {reason}")),
            ),
            Err(_) => (false, Some("regex evaluation incomplete".into())),
        };
        scores.push(AssertionScore {
            kind: "regex".into(),
            passed,
            detail,
        });
    }
    if assertions.json_valid == Some(true) {
        let passed = serde_json::from_str::<Value>(extract_json_candidate(output)).is_ok();
        scores.push(AssertionScore {
            kind: "json_valid".into(),
            passed,
            detail: (!passed).then(|| "output is not valid JSON".into()),
        });
    }
    if let Some(limit) = assertions.max_latency_ms {
        let passed = latency_ms <= limit;
        scores.push(AssertionScore {
            kind: "max_latency_ms".into(),
            passed,
            detail: (!passed).then(|| format!("{latency_ms} ms exceeded {limit} ms")),
        });
    }
    scores
}

pub fn redact_eval_output(value: &str) -> String {
    if contains_secret_material(value) {
        return "[redacted]".into();
    }
    value.chars().take(MAX_OUTPUT).collect()
}

pub fn summarize_run(suite: &EvalSuite, results: &[EvalCaseResult]) -> EvalRunSummary {
    let mut providers = Vec::new();
    let mut seen = BTreeSet::new();
    for result in results {
        if !seen.insert(result.provider_id.clone()) {
            continue;
        }
        let rows: Vec<_> = results
            .iter()
            .filter(|item| item.provider_id == result.provider_id)
            .collect();
        let cases = rows.len() as u64;
        let passed = rows.iter().filter(|item| item.passed).count() as u64;
        let latency_total: i64 = rows.iter().map(|item| item.latency_ms).sum();
        providers.push(ProviderEvalSummary {
            provider_id: result.provider_id.clone(),
            classification: result.classification.clone(),
            locality: result.locality.clone(),
            cases,
            passed,
            pass_rate: if cases == 0 {
                0.0
            } else {
                passed as f64 / cases as f64
            },
            average_latency_ms: if cases == 0 {
                0.0
            } else {
                latency_total as f64 / cases as f64
            },
        });
    }
    let cases = results.len() as u64;
    let passed = results.iter().filter(|item| item.passed).count() as u64;
    EvalRunSummary {
        suite_id: suite.id.clone(),
        workspace_id: suite.workspace_id.clone(),
        providers,
        cases,
        passed,
        failed: cases.saturating_sub(passed),
    }
}

pub fn dispatch_request(target: &PreparedEvalTarget, prompt: &str) -> DispatchRequest {
    DispatchRequest {
        system_prompt: None,
        provider: target.provider.clone(),
        model_id: target.request_model_id.clone(),
        prompt: prompt.to_owned(),
        skill_markdown: None,
        images: Vec::new(),
    }
}

impl SqliteStore {
    pub fn list_eval_suites(&self, workspace_id: &str) -> Result<Vec<EvalSuite>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let mut statement = self.connection.prepare(&format!(
            "{SUITE_SELECT} WHERE workspace_id=?1 ORDER BY updated_at DESC, id"
        ))?;
        let rows = statement.query_map([&workspace_id], read_suite)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn eval_suite(&self, id: &str, workspace_id: &str) -> Result<EvalSuite> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid evaluation suite id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{SUITE_SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                read_suite,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn create_eval_suite(&mut self, draft: EvalSuiteDraft, now: i64) -> Result<EvalSuite> {
        let workspace_id = draft.validate()?;
        if let Some(template_id) = &draft.prompt_template_id {
            self.prompt_template(template_id, &workspace_id)?;
        }
        for provider_id in &draft.target_provider_ids {
            let provider = self.model_provider(provider_id)?;
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Invalid(
                    "ACP providers cannot run evaluation suites yet".into(),
                ));
            }
        }
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM eval_suites WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_SUITES {
            return Err(Error::Capacity);
        }
        let tx = self.write()?;
        let inserted = tx.execute(
            "INSERT INTO eval_suites(
                id,workspace_id,name,description,prompt_template_id,cases_json,target_provider_ids_json,
                created_at,updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![
                draft.id,
                workspace_id,
                draft.name,
                draft.description,
                draft.prompt_template_id,
                encode(&draft.cases)?,
                encode(&draft.target_provider_ids)?,
                now
            ],
        );
        match inserted {
            Ok(_) => {
                tx.commit()?;
                self.eval_suite(&draft.id, &workspace_id)
            }
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Err(Error::Conflict("evaluation suite id already exists".into()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn delete_eval_suite(&mut self, id: &str, workspace_id: &str) -> Result<()> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid evaluation suite id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM eval_runs WHERE suite_id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        let changed = tx.execute(
            "DELETE FROM eval_suites WHERE id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn prepare_eval_run(
        &mut self,
        suite_id: &str,
        request: EvalRunRequest,
        now: i64,
    ) -> Result<PreparedEvalRun> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        let suite = self.eval_suite(suite_id, &workspace_id)?;
        let provider_ids = if request.provider_ids.is_empty() {
            suite.target_provider_ids.clone()
        } else {
            request.provider_ids
        };
        if provider_ids.is_empty() || provider_ids.len() > MAX_TARGET_PROVIDERS {
            return Err(Error::Invalid(
                "evaluation runs require 1 to 8 target providers".into(),
            ));
        }
        let template = match &suite.prompt_template_id {
            Some(id) => Some(self.prompt_template(id, &workspace_id)?),
            None => None,
        };
        let mut cases = Vec::new();
        for case in &suite.cases {
            let prompt = if let Some(template) = &template {
                let rendered = render_template(template, &case.variables)?;
                if !rendered.missing_variables.is_empty() {
                    return Err(Error::Invalid(format!(
                        "case {} is missing variables: {}",
                        case.id,
                        rendered.missing_variables.join(", ")
                    )));
                }
                assemble_eval_prompt(&rendered.system_prompt, &rendered.user_prompt)?
            } else if let Some(input) = &case.input {
                assemble_eval_prompt("", input)?
            } else {
                return Err(Error::Invalid(format!(
                    "case {} needs a prompt template or input",
                    case.id
                )));
            };
            cases.push(PreparedEvalCase {
                case_id: case.id.clone(),
                case_name: case.name.clone(),
                prompt,
                assertions: case.assertions.clone(),
            });
        }
        let mut targets = Vec::new();
        for provider_id in provider_ids {
            if !valid_id(&provider_id) {
                return Err(Error::Invalid("invalid evaluation provider id".into()));
            }
            let provider = self.model_provider(&provider_id)?;
            if !provider.enabled {
                return Err(Error::Invalid(format!(
                    "model provider {provider_id} is disabled"
                )));
            }
            if provider.kind == ProviderKind::Acp {
                return Err(Error::Invalid(
                    "ACP providers cannot run evaluation suites yet".into(),
                ));
            }
            if provider.secret_required && !provider.secret_configured {
                return Err(Error::Invalid(
                    "referenced provider secret is not configured".into(),
                ));
            }
            targets.push(PreparedEvalTarget {
                request_model_id: provider.model_id.clone(),
                provider,
            });
        }
        let run_id = format!("eval-{now}-{}", suite.id)
            .chars()
            .take(64)
            .collect::<String>();
        if !valid_id(&run_id) {
            return Err(Error::Invalid(
                "could not allocate evaluation run id".into(),
            ));
        }
        let empty_summary = EvalRunSummary {
            suite_id: suite.id.clone(),
            workspace_id: suite.workspace_id.clone(),
            providers: vec![],
            cases: 0,
            passed: 0,
            failed: 0,
        };
        let tx = self.write()?;
        tx.execute(
            "INSERT INTO eval_runs(id,suite_id,workspace_id,status,summary_json,results_json,created_at,completed_at)
             VALUES(?1,?2,?3,'running',?4,?5,?6,NULL)",
            params![
                run_id,
                suite.id,
                suite.workspace_id,
                encode(&empty_summary)?,
                encode(&Vec::<EvalCaseResult>::new())?,
                now
            ],
        )?;
        tx.commit()?;
        Ok(PreparedEvalRun {
            run_id,
            suite,
            cases,
            targets,
        })
    }

    /// Runs are carried out by the server that admitted them. One still
    /// "running" when a server starts belonged to a server that is gone:
    /// it is closed as failed, with what it had.
    pub fn fail_interrupted_eval_runs(&mut self, now: i64) -> Result<usize> {
        let tx = self.write()?;
        let closed = tx.execute(
            "UPDATE eval_runs SET status='failed',completed_at=?1 WHERE status IN ('queued','running')",
            [now],
        )?;
        tx.commit()?;
        Ok(closed)
    }

    pub fn finish_eval_run(
        &mut self,
        run_id: &str,
        status: &str,
        summary: &EvalRunSummary,
        results: &[EvalCaseResult],
        now: i64,
    ) -> Result<EvalRun> {
        if !valid_id(run_id) {
            return Err(Error::Invalid("invalid evaluation run id".into()));
        }
        if !matches!(status, "completed" | "failed") {
            return Err(Error::Invalid("invalid evaluation run status".into()));
        }
        let tx = self.write()?;
        let changed = tx.execute(
            "UPDATE eval_runs SET status=?2,summary_json=?3,results_json=?4,completed_at=?5 WHERE id=?1",
            params![run_id, status, encode(summary)?, encode(&results)?, now],
        )?;
        if changed == 0 {
            return Err(Error::NotFound);
        }
        tx.commit()?;
        self.eval_run(run_id, None)
    }

    pub fn list_eval_runs(
        &self,
        suite_id: Option<&str>,
        workspace_id: &str,
    ) -> Result<Vec<EvalRun>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        if let Some(suite_id) = suite_id {
            if !valid_id(suite_id) {
                return Err(Error::Invalid("invalid evaluation suite id".into()));
            }
            let mut statement = self.connection.prepare(&format!(
                "{RUN_SELECT} WHERE workspace_id=?1 AND suite_id=?2 ORDER BY created_at DESC, id"
            ))?;
            let rows = statement.query_map(params![workspace_id, suite_id], read_run)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        } else {
            let mut statement = self.connection.prepare(&format!(
                "{RUN_SELECT} WHERE workspace_id=?1 ORDER BY created_at DESC, id"
            ))?;
            let rows = statement.query_map([&workspace_id], read_run)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Into::into)
        }
    }

    pub fn eval_run(&self, run_id: &str, workspace_id: Option<&str>) -> Result<EvalRun> {
        if !valid_id(run_id) {
            return Err(Error::Invalid("invalid evaluation run id".into()));
        }
        let run = self
            .connection
            .query_row(&format!("{RUN_SELECT} WHERE id=?1"), [run_id], read_run)
            .optional()?
            .ok_or(Error::NotFound)?;
        if let Some(workspace_id) = workspace_id {
            let workspace_id = resolve_workspace_id(Some(workspace_id))?;
            if run.workspace_id != workspace_id {
                return Err(Error::NotFound);
            }
        }
        Ok(run)
    }
}

pub fn case_result(
    case: &PreparedEvalCase,
    target: &PreparedEvalTarget,
    output: Option<String>,
    error: Option<&str>,
    latency_ms: i64,
) -> EvalCaseResult {
    let classification = match target.provider.classification {
        crate::model_providers::Classification::Standard => "standard",
        crate::model_providers::Classification::Abliterated => "abliterated",
    };
    let locality = match target.provider.locality {
        crate::model_providers::Locality::Local => "local",
        crate::model_providers::Locality::Cloud => "cloud",
    };
    // What the model answered is scored as it came; only the copy that is
    // stored and shown is redacted and clipped. Scoring the stored copy would
    // pass `not_contains` and fail everything else exactly when the answer
    // held something sensitive.
    let scored = output
        .as_deref()
        .map(|raw| score_assertions(&case.assertions, raw, latency_ms));
    let (status, text) = match (output, error) {
        (Some(text), _) => ("ok", redact_eval_output(&text)),
        (None, Some(detail)) => ("error", redact_summary(detail)),
        (None, None) => ("error", "provider request failed".into()),
    };
    let assertions = if let Some(scored) = scored {
        scored
    } else {
        vec![AssertionScore {
            kind: "dispatch".into(),
            passed: false,
            detail: Some(text.clone()),
        }]
    };
    let passed = status == "ok" && assertions.iter().all(|item| item.passed);
    EvalCaseResult {
        case_id: case.case_id.clone(),
        case_name: case.case_name.clone(),
        provider_id: target.provider.id.clone(),
        classification: classification.into(),
        locality: locality.into(),
        status: status.into(),
        passed,
        latency_ms,
        output: text,
        assertions,
    }
}

#[derive(Clone, Debug)]
enum Atom {
    Literal(char),
    Any,
    Class {
        negated: bool,
        chars: Vec<(char, char)>,
    },
    Start,
    End,
}

#[derive(Clone, Debug)]
struct Token {
    atom: Atom,
    min: usize,
    max: usize,
}

fn compile_regex(pattern: &str) -> Result<Vec<Token>> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let atom = match chars[index] {
            '^' if index == 0 => {
                index += 1;
                tokens.push(Token {
                    atom: Atom::Start,
                    min: 1,
                    max: 1,
                });
                continue;
            }
            '$' if index + 1 == chars.len() => {
                tokens.push(Token {
                    atom: Atom::End,
                    min: 1,
                    max: 1,
                });
                break;
            }
            '.' => Atom::Any,
            '[' => {
                index += 1;
                let negated = chars.get(index) == Some(&'^');
                if negated {
                    index += 1;
                }
                let mut ranges = Vec::new();
                while index < chars.len() && chars[index] != ']' {
                    let start = if chars[index] == '\\' {
                        index += 1;
                        *chars
                            .get(index)
                            .ok_or_else(|| Error::Invalid("invalid regex character class".into()))?
                    } else {
                        chars[index]
                    };
                    index += 1;
                    if chars.get(index) == Some(&'-') && chars.get(index + 1) != Some(&']') {
                        index += 1;
                        let end = *chars.get(index).ok_or_else(|| {
                            Error::Invalid("invalid regex character class".into())
                        })?;
                        ranges.push((start, end));
                        index += 1;
                    } else {
                        ranges.push((start, start));
                    }
                }
                if chars.get(index) != Some(&']') {
                    return Err(Error::Invalid("unterminated regex character class".into()));
                }
                Atom::Class {
                    negated,
                    chars: ranges,
                }
            }
            '\\' => {
                index += 1;
                match chars.get(index) {
                    Some('d') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9')],
                    },
                    Some('w') => Atom::Class {
                        negated: false,
                        chars: vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')],
                    },
                    Some('s') => Atom::Class {
                        negated: false,
                        chars: vec![(' ', ' '), ('\t', '\t'), ('\n', '\n')],
                    },
                    Some(other) => Atom::Literal(*other),
                    None => return Err(Error::Invalid("invalid regex escape".into())),
                }
            }
            other => Atom::Literal(other),
        };
        index += 1;
        let (min, max) = match chars.get(index) {
            Some('*') => {
                index += 1;
                (0, usize::MAX)
            }
            Some('+') => {
                index += 1;
                (1, usize::MAX)
            }
            Some('?') => {
                index += 1;
                (0, 1)
            }
            _ => (1, 1),
        };
        tokens.push(Token { atom, min, max });
    }
    Ok(tokens)
}

fn atom_matches(atom: &Atom, ch: char) -> bool {
    match atom {
        Atom::Literal(expected) => *expected == ch,
        Atom::Any => ch != '\n',
        Atom::Class { negated, chars } => {
            let hit = chars.iter().any(|(start, end)| ch >= *start && ch <= *end);
            hit != *negated
        }
        Atom::Start | Atom::End => false,
    }
}

fn regex_program(pattern: &str, dialect: Option<RegexDialect>) -> Result<grouped_regex::Program> {
    if pattern.len() > MAX_REGEX {
        return Err(Error::Invalid("regex assertion exceeds 256 bytes".into()));
    }
    match dialect.unwrap_or(RegexDialect::Legacy) {
        RegexDialect::Legacy => Ok(grouped_regex::Program::legacy(compile_regex(pattern)?)),
        RegexDialect::Grouped => grouped_regex::Program::grouped(pattern),
    }
}

#[cfg(test)]
fn regex_is_match(pattern: &str, text: &str) -> Result<bool> {
    regex_program(pattern, None)?.is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_contains_json_and_latency() {
        let assertions = EvalAssertions {
            contains: Some(StringList::Many(vec!["reviewed".into()])),
            not_contains: Some(StringList::One("sk-".into())),
            regex: Some("\"verdict\"".into()),
            regex_dialect: None,
            json_valid: Some(true),
            max_latency_ms: Some(5_000),
        };
        let scores = score_assertions(
            &assertions,
            "{\"verdict\":\"safe\",\"notes\":\"reviewed\"}",
            12,
        );
        assert!(scores.iter().all(|item| item.passed), "{scores:?}");
        let failed = score_assertions(&assertions, "nope", 9_000);
        assert!(failed.iter().any(|item| !item.passed));
    }

    #[test]
    fn matches_bounded_regex_patterns() {
        assert!(regex_is_match("reviewed?", "code reviewed").unwrap());
        assert!(regex_is_match("^\\{.*\\}$", "{\"ok\":true}").unwrap());
        assert!(!regex_is_match("^safe$", "unsafe").unwrap());
        assert!(regex_is_match("\\d+", "latency 12 ms").unwrap());
    }

    #[test]
    fn legacy_nfa_matches_the_old_small_pattern_semantics() {
        fn reference(tokens: &[Token], chars: &[char], at: usize) -> bool {
            let Some((token, rest)) = tokens.split_first() else {
                return true;
            };
            match token.atom {
                Atom::Start => at == 0 && reference(rest, chars, at),
                Atom::End => at == chars.len() && reference(rest, chars, at),
                _ => {
                    let count = chars[at..]
                        .iter()
                        .take(token.max)
                        .take_while(|ch| atom_matches(&token.atom, **ch))
                        .count();
                    (token.min..=count).any(|take| reference(rest, chars, at + take))
                }
            }
        }

        for pattern in [
            "a",
            "a*",
            "a?b",
            "^a.*b$",
            "[ab]+",
            "[^a]?",
            "(a|b)",
            "\\d+",
            "^$",
            "a$",
            "a*ab",
            "^\\[a\\]$",
            "a**",
            "\\s",
            "a^b",
        ] {
            let tokens = compile_regex(pattern).unwrap();
            for text in [
                "", "a", "b", "aa", "ab", "ababa", "babab", "a\nb", "(a|b)", "[a]", "1", "42",
                "x a b", "a*b", "a^b", "\t",
            ] {
                let chars: Vec<char> = text.chars().collect();
                let expected = (0..=chars.len()).any(|at| reference(&tokens, &chars, at));
                assert_eq!(
                    regex_is_match(pattern, text).unwrap(),
                    expected,
                    "{pattern} / {text}"
                );
            }
        }
    }

    #[test]
    fn dialect_is_opt_in_and_incomplete_is_not_reported_as_a_nonmatch() {
        let mut assertions = EvalAssertions {
            regex: Some("(red|blue)".into()),
            ..Default::default()
        };
        assert!(assertions.validate().is_ok());
        assert!(score_assertions(&assertions, "(red|blue)", 1)[0].passed);
        assert!(!score_assertions(&assertions, "red", 1)[0].passed);
        assertions.regex_dialect = Some(RegexDialect::Grouped);
        assert!(assertions.validate().is_ok());
        assert!(score_assertions(&assertions, "red", 1)[0].passed);
        assertions.regex = Some("^(a|aa)*b$".into());
        let scores = score_assertions(&assertions, &"a".repeat(8_000), 1);
        assert!(!scores[0].passed);
        assert!(
            scores[0]
                .detail
                .as_deref()
                .unwrap()
                .starts_with("did not match")
        );
        let scores = score_assertions(&assertions, &"a".repeat(32_769), 1);
        assert!(!scores[0].passed);
        assert!(
            scores[0]
                .detail
                .as_deref()
                .unwrap()
                .contains("evaluation incomplete")
        );
        assertions.regex = Some("(?=x)".into());
        assert!(assertions.validate().is_err());
        assertions.regex = None;
        assert!(assertions.validate().is_err());
    }

    #[test]
    fn redacts_secret_eval_output() {
        assert_eq!(redact_eval_output("token sk-secret"), "[redacted]");
        assert_eq!(redact_eval_output("plain"), "plain");
    }
}
