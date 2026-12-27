//! Per-provider pricing, run token/cost accounting, and workspace budgets.
use crate::model::{Error, Result};
use crate::model_providers::Locality;
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 41;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_human_input::SCHEMA_VERSION);

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspace_budgets (
    workspace_id TEXT PRIMARY KEY,
    monthly_limit_usd REAL NOT NULL DEFAULT 0,
    warn_at_pct REAL NOT NULL DEFAULT 80,
    updated_ms INTEGER NOT NULL
);
PRAGMA user_version=41;
";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BudgetDraft {
    pub monthly_limit_usd: f64,
    #[serde(default = "default_warn")]
    pub warn_at_pct: f64,
}

fn default_warn() -> f64 {
    80.0
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceBudget {
    pub workspace_id: String,
    pub monthly_limit_usd: f64,
    pub warn_at_pct: f64,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, Serialize)]
pub struct CostBreakdown {
    pub key: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub estimated_cost_usd: f64,
    pub runs: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct AnalyticsCosts {
    pub workspace_id: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
    /// Spend of runs started in the current calendar month (UTC): what the
    /// monthly limit is measured against.
    pub month_cost_usd: f64,
    pub local_zero_cost_runs: u64,
    pub by_provider: Vec<CostBreakdown>,
    pub by_model_class: Vec<CostBreakdown>,
    pub by_locality: Vec<CostBreakdown>,
    pub budget: WorkspaceBudget,
    pub budget_status: String,
    pub budget_used_pct: f64,
}

impl BudgetDraft {
    pub fn validate(&self) -> Result<()> {
        if !self.monthly_limit_usd.is_finite() || self.monthly_limit_usd < 0.0 {
            return Err(Error::Invalid(
                "monthly_limit_usd must be a non-negative number".into(),
            ));
        }
        if !self.warn_at_pct.is_finite() || !(1.0..=100.0).contains(&self.warn_at_pct) {
            return Err(Error::Invalid(
                "warn_at_pct must be between 1 and 100".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    add_column(
        tx,
        "model_providers",
        "input_cost_per_1m",
        "REAL NOT NULL DEFAULT 0",
    )?;
    add_column(
        tx,
        "model_providers",
        "output_cost_per_1m",
        "REAL NOT NULL DEFAULT 0",
    )?;
    add_column(
        tx,
        "workflow_node_telemetry",
        "prompt_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(
        tx,
        "workflow_node_telemetry",
        "completion_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(
        tx,
        "workflow_node_telemetry",
        "estimated_cost_usd",
        "REAL NOT NULL DEFAULT 0",
    )?;
    add_column(tx, "runs", "prompt_tokens", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(
        tx,
        "runs",
        "completion_tokens",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(tx, "runs", "estimated_cost_usd", "REAL NOT NULL DEFAULT 0")?;
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

fn add_column(tx: &Transaction<'_>, table: &str, column: &str, decl: &str) -> Result<()> {
    if !table_exists(tx, table)? || has_column(tx, table, column)? {
        return Ok(());
    }
    tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl};"))?;
    Ok(())
}

fn table_exists(tx: &Transaction<'_>, table: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    let mut statement = tx.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn estimate_tokens(text: &str) -> u64 {
    let chars = text.chars().count() as u64;
    if chars == 0 { 0 } else { chars.div_ceil(4) }
}

pub fn tokens_from_output(output: Option<&str>) -> (u64, u64) {
    let Some(raw) = output else {
        return (0, 0);
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return (0, 0);
    };
    tokens_from_value(&value)
}

pub fn tokens_from_value(value: &Value) -> (u64, u64) {
    let usage = value.get("usage").unwrap_or(value);
    let prompt = usage
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let completion = usage
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if prompt > 0 || completion > 0 {
        return (prompt, completion);
    }
    let prompt_text = value
        .get("prompt")
        .and_then(Value::as_str)
        .or_else(|| value.get("text").and_then(Value::as_str))
        .unwrap_or("");
    let completion_text = value
        .get("reply")
        .and_then(Value::as_str)
        .or_else(|| value.get("output").and_then(Value::as_str))
        .unwrap_or("");
    (
        estimate_tokens(prompt_text),
        estimate_tokens(completion_text),
    )
}

pub fn estimate_cost(prompt: u64, completion: u64, input_rate: f64, output_rate: f64) -> f64 {
    ((prompt as f64) * input_rate + (completion as f64) * output_rate) / 1_000_000.0
}

pub(crate) fn account_step(
    tx: &Transaction<'_>,
    run: i64,
    node_id: &str,
    provider_id: Option<&str>,
    output: Option<&str>,
    prompt_hint: Option<&str>,
) -> Result<(u64, u64, f64)> {
    if !has_column(tx, "workflow_node_telemetry", "prompt_tokens")? {
        return Ok((0, 0, 0.0));
    }
    let (mut prompt, completion) = tokens_from_output(output);
    if prompt == 0
        && let Some(hint) = prompt_hint
    {
        prompt = estimate_tokens(hint);
    }
    let (input_rate, output_rate, locality) = provider_rates(tx, provider_id)?;
    let cost = if locality == Some(Locality::Local) {
        0.0
    } else {
        estimate_cost(prompt, completion, input_rate, output_rate)
    };
    tx.execute(
        "UPDATE workflow_node_telemetry
         SET prompt_tokens=?3, completion_tokens=?4, estimated_cost_usd=?5
         WHERE run_id=?1 AND node_id=?2",
        params![run, node_id, prompt as i64, completion as i64, cost],
    )?;
    Ok((prompt, completion, cost))
}

pub(crate) fn account_run(tx: &Transaction<'_>, run: i64) -> Result<()> {
    if !has_column(tx, "runs", "prompt_tokens")? {
        return Ok(());
    }
    let (prompt, completion, cost): (i64, i64, f64) = tx.query_row(
        "SELECT COALESCE(SUM(prompt_tokens),0), COALESCE(SUM(completion_tokens),0),
                COALESCE(SUM(estimated_cost_usd),0)
         FROM workflow_node_telemetry WHERE run_id=?1",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    tx.execute(
        "UPDATE runs SET prompt_tokens=?2, completion_tokens=?3, estimated_cost_usd=?4 WHERE id=?1",
        params![run, prompt, completion, cost],
    )?;
    Ok(())
}

fn provider_rates(
    tx: &Transaction<'_>,
    provider_id: Option<&str>,
) -> Result<(f64, f64, Option<Locality>)> {
    let Some(provider_id) = provider_id else {
        return Ok((0.0, 0.0, None));
    };
    if !has_column(tx, "model_providers", "input_cost_per_1m")? {
        return Ok((0.0, 0.0, None));
    }
    let row = tx
        .query_row(
            "SELECT input_cost_per_1m, output_cost_per_1m, locality FROM model_providers WHERE id=?1",
            [provider_id],
            |row| {
                Ok((
                    row.get::<_, f64>(0)?,
                    row.get::<_, f64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    match row {
        Some((input, output, locality)) => {
            let locality = match locality.as_str() {
                "local" => Some(Locality::Local),
                "cloud" => Some(Locality::Cloud),
                _ => None,
            };
            Ok((input, output, locality))
        }
        None => Ok((0.0, 0.0, None)),
    }
}

impl SqliteStore {
    pub fn workspace_budget(&self, workspace_id: &str) -> Result<WorkspaceBudget> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let row = self
            .connection
            .query_row(
                "SELECT monthly_limit_usd, warn_at_pct, updated_ms FROM workspace_budgets WHERE workspace_id=?1",
                [&workspace_id],
                |row| Ok((row.get::<_, f64>(0)?, row.get::<_, f64>(1)?, row.get::<_, i64>(2)?)),
            )
            .optional()?;
        Ok(match row {
            Some((monthly_limit_usd, warn_at_pct, updated_ms)) => WorkspaceBudget {
                workspace_id,
                monthly_limit_usd,
                warn_at_pct,
                updated_ms,
            },
            None => WorkspaceBudget {
                workspace_id,
                monthly_limit_usd: 0.0,
                warn_at_pct: 80.0,
                updated_ms: 0,
            },
        })
    }

    pub fn put_workspace_budget(
        &mut self,
        workspace_id: &str,
        draft: BudgetDraft,
        now: i64,
    ) -> Result<WorkspaceBudget> {
        draft.validate()?;
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        self.connection.execute(
            "INSERT INTO workspace_budgets(workspace_id, monthly_limit_usd, warn_at_pct, updated_ms)
             VALUES(?1,?2,?3,?4)
             ON CONFLICT(workspace_id) DO UPDATE SET
                monthly_limit_usd=excluded.monthly_limit_usd,
                warn_at_pct=excluded.warn_at_pct,
                updated_ms=excluded.updated_ms",
            params![
                workspace_id,
                draft.monthly_limit_usd,
                draft.warn_at_pct,
                now
            ],
        )?;
        let budget = self.workspace_budget(&workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &workspace_id,
                entity_type: "budget",
                entity_id: &workspace_id,
                entity_name: "workspace budget",
                action: "update",
                summary: "Updated workspace budget",
                metadata: serde_json::json!({
                    "monthly_limit_usd": budget.monthly_limit_usd,
                    "warn_at_pct": budget.warn_at_pct,
                }),
            },
            now,
        );
        Ok(budget)
    }

    pub fn analytics_costs(&self, workspace_id: &str) -> Result<AnalyticsCosts> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let budget = self.workspace_budget(&workspace_id)?;
        let mut prompt_tokens = 0_u64;
        let mut completion_tokens = 0_u64;
        let mut estimated_cost_usd = 0.0;
        let mut month_cost_usd = 0.0;
        let month_start = crate::datetime::month_start_ms(crate::studio_audit::now_ms());
        let mut by_provider: BTreeMap<String, CostAccum> = BTreeMap::new();
        let mut by_model_class: BTreeMap<String, CostAccum> = BTreeMap::new();
        let mut by_locality: BTreeMap<String, CostAccum> = BTreeMap::new();
        let mut local_runs = BTreeSet::new();
        let mut paid_runs = BTreeSet::new();

        if table_exists_conn(self, "workflow_node_telemetry")?
            && has_column_conn(self, "workflow_node_telemetry", "prompt_tokens")?
        {
            let mut statement = self.connection.prepare(
                "SELECT t.run_id, t.provider_id, t.model_class, t.prompt_tokens, t.completion_tokens,
                        t.estimated_cost_usd, p.locality, p.classification, r.created_ms
                 FROM workflow_node_telemetry t
                 JOIN runs r ON r.id = t.run_id
                 JOIN workflows w ON w.id = r.workflow_id
                 LEFT JOIN model_providers p ON p.id = t.provider_id
                 WHERE COALESCE(w.workspace_id, 'default') = ?1",
            )?;
            let rows = statement.query_map([&workspace_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3).unwrap_or(0),
                    row.get::<_, i64>(4).unwrap_or(0),
                    row.get::<_, f64>(5).unwrap_or(0.0),
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })?;
            for row in rows {
                let (
                    run_id,
                    provider_id,
                    model_class,
                    prompt,
                    completion,
                    cost,
                    locality,
                    classification,
                    created_ms,
                ) = row?;
                prompt_tokens += prompt as u64;
                completion_tokens += completion as u64;
                estimated_cost_usd += cost;
                if created_ms >= month_start {
                    month_cost_usd += cost;
                }
                if let Some(provider_id) = provider_id {
                    add_accum(
                        &mut by_provider,
                        &provider_id,
                        prompt as u64,
                        completion as u64,
                        cost,
                        run_id,
                    );
                    let class = model_class
                        .or(classification)
                        .unwrap_or_else(|| "standard".into());
                    add_accum(
                        &mut by_model_class,
                        &class,
                        prompt as u64,
                        completion as u64,
                        cost,
                        run_id,
                    );
                    let place = locality.unwrap_or_else(|| "local".into());
                    add_accum(
                        &mut by_locality,
                        &place,
                        prompt as u64,
                        completion as u64,
                        cost,
                        run_id,
                    );
                    if place == "local" && cost == 0.0 {
                        local_runs.insert(run_id);
                    }
                    if cost > 0.0 {
                        paid_runs.insert(run_id);
                    }
                }
            }
        }
        let local_zero_cost_runs = local_runs.difference(&paid_runs).count() as u64;
        // A monthly limit is measured against this month's spend, not against
        // everything the workspace ever spent.
        let budget_used_pct = if budget.monthly_limit_usd > 0.0 {
            (month_cost_usd / budget.monthly_limit_usd) * 100.0
        } else {
            0.0
        };
        let budget_status = if budget.monthly_limit_usd <= 0.0 {
            "ok"
        } else if month_cost_usd >= budget.monthly_limit_usd {
            "exceeded"
        } else if budget_used_pct >= budget.warn_at_pct {
            "warn"
        } else {
            "ok"
        };
        Ok(AnalyticsCosts {
            workspace_id,
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            estimated_cost_usd,
            month_cost_usd,
            local_zero_cost_runs,
            by_provider: into_breakdown(by_provider),
            by_model_class: into_breakdown(by_model_class),
            by_locality: into_breakdown(by_locality),
            budget,
            budget_status: budget_status.into(),
            budget_used_pct,
        })
    }
}

#[derive(Default)]
struct CostAccum {
    prompt_tokens: u64,
    completion_tokens: u64,
    estimated_cost_usd: f64,
    runs: BTreeSet<i64>,
}

fn add_accum(
    map: &mut BTreeMap<String, CostAccum>,
    key: &str,
    prompt: u64,
    completion: u64,
    cost: f64,
    run_id: i64,
) {
    let entry = map.entry(key.to_owned()).or_default();
    entry.prompt_tokens += prompt;
    entry.completion_tokens += completion;
    entry.estimated_cost_usd += cost;
    entry.runs.insert(run_id);
}

fn into_breakdown(map: BTreeMap<String, CostAccum>) -> Vec<CostBreakdown> {
    map.into_iter()
        .map(|(key, item)| CostBreakdown {
            key,
            prompt_tokens: item.prompt_tokens,
            completion_tokens: item.completion_tokens,
            estimated_cost_usd: item.estimated_cost_usd,
            runs: item.runs.len() as u64,
        })
        .collect()
}

fn table_exists_conn(store: &SqliteStore, table: &str) -> Result<bool> {
    Ok(store.connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )?)
}

fn has_column_conn(store: &SqliteStore, table: &str, column: &str) -> Result<bool> {
    let mut statement = store
        .connection
        .prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
    for name in rows {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}
