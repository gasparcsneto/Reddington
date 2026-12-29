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
    /// Stop model calls of the workspace's workflows once the month's
    /// metered spend reaches the limit. A new budget is off unless asked
    /// for; left out of a later save, the switch stays as it was, so a
    /// caller that knows only the limit and the warning cannot turn it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforce: Option<bool>,
    /// Runs the workspace may start in a calendar month; zero is no limit.
    /// Left out of a save, it stays as it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_run_limit: Option<u32>,
}

fn default_warn() -> f64 {
    80.0
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceBudget {
    pub workspace_id: String,
    pub monthly_limit_usd: f64,
    pub warn_at_pct: f64,
    /// Whether the limit stops model calls, or only reports.
    pub enforce: bool,
    /// Runs a calendar month may start, or zero for no limit.
    pub monthly_run_limit: u32,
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
    /// What the model calls of this month's runs were metered at, call by
    /// call: the figure an enforced limit is held against.
    pub month_metered_cost_usd: f64,
    /// True while an enforced limit is reached: steps that call models are
    /// not handed out in this workspace.
    pub budget_blocked: bool,
    /// Runs started in the current calendar month (UTC), sub-workflow runs
    /// not counted, and runs the monthly number refused.
    pub month_runs: u64,
    pub month_runs_refused: u64,
    /// True while the monthly number of runs is reached: a new run fails
    /// before its first step.
    pub runs_blocked: bool,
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
        if self
            .monthly_run_limit
            .is_some_and(|limit| limit > crate::run_month::MAX_MONTHLY_RUNS)
        {
            return Err(Error::Invalid(format!(
                "monthly_run_limit must be from 0 to {}",
                crate::run_month::MAX_MONTHLY_RUNS
            )));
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
    // Asked of the table as it is, at every open: a store made before the
    // limit could stop anything gains the switch, turned off.
    add_column(
        tx,
        "workspace_budgets",
        "enforce",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}

/// What the workspace's model calls were metered at in the calendar month
/// (UTC) that begins at `month_start` (`workspace_month_spend`: every call
/// that reached a provider, retries and sub-steps included). A spend is
/// counted in the month it was written in, whenever its run began, and for
/// the workspace written with it, wherever its workflow is now.
pub(crate) fn month_metered_cost(
    connection: &rusqlite::Connection,
    workspace_id: &str,
    month_start: i64,
) -> Result<f64> {
    // By the month each spend was written in, whenever its run began.
    Ok(connection.query_row(
        "SELECT COALESCE(SUM(cost_usd), 0.0) FROM workspace_month_spend
         WHERE workspace_id = ?1 AND month_start_ms = ?2",
        params![workspace_id, month_start],
        |row| row.get(0),
    )?)
}

/// What the month still allows the workspace of `workflow_id` to spend on
/// model calls: `None` when its limit does not stop anything (no limit, or
/// not enforced), otherwise the limit less the month's metered spend, which
/// is zero or less once the limit is reached.
pub(crate) fn month_left(tx: &Transaction<'_>, workflow_id: &str, now: i64) -> Result<Option<f64>> {
    let enforced: Option<(String, f64)> = tx
        .query_row(
            "SELECT b.workspace_id, b.monthly_limit_usd FROM workflows w
             JOIN workspace_budgets b ON b.workspace_id = COALESCE(w.workspace_id, 'default')
             WHERE w.id = ?1 AND b.enforce = 1 AND b.monthly_limit_usd > 0",
            [workflow_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((workspace_id, limit)) = enforced else {
        return Ok(None);
    };
    let spent = month_metered_cost(tx, &workspace_id, crate::datetime::month_start_ms(now))?;
    Ok(Some(limit - spent))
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
                "SELECT monthly_limit_usd, warn_at_pct, updated_ms, enforce, monthly_run_limit FROM workspace_budgets WHERE workspace_id=?1",
                [&workspace_id],
                |row| {
                    Ok((
                        row.get::<_, f64>(0)?,
                        row.get::<_, f64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, bool>(3)?,
                        row.get::<_, u32>(4)?,
                    ))
                },
            )
            .optional()?;
        Ok(match row {
            Some((monthly_limit_usd, warn_at_pct, updated_ms, enforce, monthly_run_limit)) => {
                WorkspaceBudget {
                    workspace_id,
                    monthly_limit_usd,
                    warn_at_pct,
                    enforce,
                    monthly_run_limit,
                    updated_ms,
                }
            }
            None => WorkspaceBudget {
                workspace_id,
                monthly_limit_usd: 0.0,
                warn_at_pct: 80.0,
                enforce: false,
                monthly_run_limit: 0,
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
            "INSERT INTO workspace_budgets(workspace_id, monthly_limit_usd, warn_at_pct, updated_ms, enforce, monthly_run_limit)
             VALUES(?1,?2,?3,?4,COALESCE(?5,0),COALESCE(?6,0))
             ON CONFLICT(workspace_id) DO UPDATE SET
                monthly_limit_usd=excluded.monthly_limit_usd,
                warn_at_pct=excluded.warn_at_pct,
                updated_ms=excluded.updated_ms,
                enforce=COALESCE(?5, workspace_budgets.enforce),
                monthly_run_limit=COALESCE(?6, workspace_budgets.monthly_run_limit)",
            params![
                workspace_id,
                draft.monthly_limit_usd,
                draft.warn_at_pct,
                now,
                draft.enforce,
                draft.monthly_run_limit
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
                    "enforce": budget.enforce,
                    "monthly_run_limit": budget.monthly_run_limit,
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
        let now = crate::studio_audit::now_ms();
        let month_start = crate::datetime::month_start_ms(now);
        let runs = crate::run_month::in_month(&self.connection, &workspace_id, now)?;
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
        let month_metered_cost_usd = if table_exists_conn(self, "workspace_month_spend")? {
            month_metered_cost(&self.connection, &workspace_id, month_start)?
        } else {
            0.0
        };
        // A monthly limit is measured against this month's spend, not against
        // everything the workspace ever spent. A limit that stops calls is
        // held against the metered figure, so the status and the bar follow
        // that one: "ok" beside "calls stopped" would say two things at once.
        let held_against = if budget.enforce {
            month_metered_cost_usd
        } else {
            month_cost_usd
        };
        let budget_used_pct = if budget.monthly_limit_usd > 0.0 {
            (held_against / budget.monthly_limit_usd) * 100.0
        } else {
            0.0
        };
        let budget_status = if budget.monthly_limit_usd <= 0.0 {
            "ok"
        } else if held_against >= budget.monthly_limit_usd {
            "exceeded"
        } else if budget_used_pct >= budget.warn_at_pct {
            "warn"
        } else {
            "ok"
        };
        let budget_blocked = budget.enforce && budget_status == "exceeded";
        Ok(AnalyticsCosts {
            workspace_id,
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            estimated_cost_usd,
            month_cost_usd,
            month_metered_cost_usd,
            budget_blocked,
            month_runs: runs.started,
            month_runs_refused: runs.refused,
            runs_blocked: budget.monthly_run_limit > 0
                && runs.started >= u64::from(budget.monthly_run_limit),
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

#[cfg(test)]
mod month_tests {
    use super::*;
    use crate::file_receipts::testing::{publish, store};
    use crate::model::StartRun;
    use crate::ports::ExecutionQueue;
    use crate::run_limits::{StepSpend, record};

    /// 2027-01-15T08:00:00Z.
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    /// A run of `keeper` started at `at`, ended, whose model calls cost `cost`.
    fn spent(store: &mut SqliteStore, at: i64, cost: f64) -> i64 {
        let run = store
            .submit(
                StartRun {
                    stop_after: None,
                    workflow_id: "keeper".into(),
                    input: Default::default(),
                    idempotency_key: None,
                    revision: None,
                },
                at,
            )
            .unwrap()
            .run_id;
        store
            .connection
            .execute(
                "UPDATE runs SET state='succeeded', finished_ms=?2 WHERE id=?1",
                params![run, at + 1_000],
            )
            .unwrap();
        let tx = store.write().unwrap();
        record(
            &tx,
            &StepSpend {
                run_id: run,
                node_id: "fetch".into(),
                epoch: 1,
                calls: 1,
                prompt_tokens: 10,
                completion_tokens: 10,
                cost_usd: cost,
                refused: None,
            },
            at,
        )
        .unwrap();
        tx.commit().unwrap();
        run
    }

    fn left(store: &mut SqliteStore, now: i64) -> Option<f64> {
        let tx = store.write().unwrap();
        month_left(&tx, "keeper", now).unwrap()
    }

    fn budget(store: &mut SqliteStore, limit: f64, enforce: bool) {
        store
            .put_workspace_budget(
                "default",
                BudgetDraft {
                    monthly_limit_usd: limit,
                    warn_at_pct: 80.0,
                    enforce: Some(enforce),
                    monthly_run_limit: None,
                },
                NOW,
            )
            .unwrap();
    }

    fn near(left: Option<f64>, expected: f64) -> bool {
        left.is_some_and(|left| (left - expected).abs() < 1e-9)
    }

    #[test]
    fn only_an_enforced_limit_above_zero_holds_anything() {
        let (_home, mut store) = store("month-off");
        publish(&mut store);
        spent(&mut store, NOW - DAY, 3.0);
        // No budget, a budget that only reports, and an enforced limit of nothing.
        assert_eq!(left(&mut store, NOW), None);
        budget(&mut store, 1.0, false);
        assert_eq!(left(&mut store, NOW), None);
        assert!(!store.workspace_budget("default").unwrap().enforce);
        budget(&mut store, 0.0, true);
        assert_eq!(left(&mut store, NOW), None);
        let costs = store.analytics_costs("default").unwrap();
        assert!(!costs.budget_blocked);
    }

    #[test]
    fn the_limit_is_held_against_this_months_runs_of_this_workspace() {
        let (_home, mut store) = store("month-on");
        publish(&mut store);
        budget(&mut store, 1.0, true);
        assert!(store.workspace_budget("default").unwrap().enforce);
        assert!(near(left(&mut store, NOW), 1.0));

        spent(&mut store, NOW - DAY, 0.4);
        assert!(near(left(&mut store, NOW), 0.6));
        // A spend written in the last millisecond of the month before does not count; the first of this one does.
        let month_start = crate::datetime::month_start_ms(NOW);
        spent(&mut store, month_start - 1, 5.0);
        assert!(near(left(&mut store, NOW), 0.6));
        spent(&mut store, month_start, 0.1);
        assert!(near(left(&mut store, NOW), 0.5));

        // Reached, and then passed: nothing is left, and the Studio is told.
        spent(&mut store, NOW - 1, 0.5);
        assert!(left(&mut store, NOW).is_some_and(|left| left <= 1e-9));
        spent(&mut store, NOW, 0.25);
        assert!(near(left(&mut store, NOW), -0.25));
        // (`analytics_costs` reads the clock itself, so it is asked only what does not depend on the month.)
        assert!(near(
            Some(month_metered_cost(&store.connection, "default", month_start).unwrap()),
            1.25
        ));

        // The next month starts with the whole limit.
        assert!(near(left(&mut store, NOW + 31 * DAY), 1.0));
        // A higher limit lets calls through again; switching it off holds nothing.
        budget(&mut store, 2.0, true);
        assert!(near(left(&mut store, NOW), 0.75));
        budget(&mut store, 2.0, false);
        assert_eq!(left(&mut store, NOW), None);
    }

    /// A second workspace, `ops`, beside the default one.
    fn ops(store: &mut SqliteStore) {
        store
            .create_studio_workspace(
                crate::studio_workspaces::WorkspaceDraft {
                    id: "ops".into(),
                    name: "Ops".into(),
                    description: String::new(),
                    default_permission_mode: Default::default(),
                    default_provider_id: None,
                    default_agent_id: None,
                },
                NOW,
            )
            .unwrap();
    }

    fn of(store: &SqliteStore, workspace: &str) -> f64 {
        month_metered_cost(
            &store.connection,
            workspace,
            crate::datetime::month_start_ms(NOW),
        )
        .unwrap()
    }

    fn close(found: f64, expected: f64) -> bool {
        (found - expected).abs() < 1e-9
    }

    #[test]
    fn a_spend_stays_with_the_workspace_it_was_made_in() {
        let (_home, mut store) = store("month-other");
        publish(&mut store);
        ops(&mut store);
        budget(&mut store, 1.0, true);
        let first = spent(&mut store, NOW - DAY, 0.9);
        assert!(near(left(&mut store, NOW), 0.1));

        // The workflow moves to a workspace without a budget: nothing holds it there,
        // and what it spent stays where it was spent.
        store.assign_workflow_workspace("keeper", "ops").unwrap();
        assert_eq!(left(&mut store, NOW), None);
        assert!(close(of(&store, "default"), 0.9));
        assert_eq!(of(&store, "ops"), 0.0);

        // What it spends from now on is the new workspace's.
        spent(&mut store, NOW - 2, 0.3);
        assert!(close(of(&store, "default"), 0.9));
        assert!(close(of(&store, "ops"), 0.3));

        // A step's spend written again (a retry of the same attempt) is not moved by it.
        let tx = store.write().unwrap();
        record(
            &tx,
            &StepSpend {
                run_id: first,
                node_id: "fetch".into(),
                epoch: 1,
                calls: 2,
                prompt_tokens: 20,
                completion_tokens: 20,
                cost_usd: 0.95,
                refused: None,
            },
            NOW,
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(close(of(&store, "default"), 0.95));
        assert!(close(of(&store, "ops"), 0.3));

        // Moved back, the workflow finds the limit as spent as it left it, and none of the other's spend.
        store
            .assign_workflow_workspace("keeper", "default")
            .unwrap();
        assert!(near(left(&mut store, NOW), 0.05));
        // Moving out and in again is no way under a limit that was reached.
        spent(&mut store, NOW - 1, 0.2);
        assert!(left(&mut store, NOW).is_some_and(|left| left < 0.0));
        store.assign_workflow_workspace("keeper", "ops").unwrap();
        store
            .assign_workflow_workspace("keeper", "default")
            .unwrap();
        assert!(left(&mut store, NOW).is_some_and(|left| left < 0.0));
        assert!(close(of(&store, "default"), 1.15));
        assert!(close(of(&store, "ops"), 0.3));
    }

    #[test]
    fn a_spend_kept_before_its_workspace_was_written_is_placed_at_the_next_opening() {
        let (home, mut store) = store("month-legacy");
        publish(&mut store);
        ops(&mut store);
        spent(&mut store, NOW - DAY, 0.9);
        // A store from before the column and before the months were kept.
        store
            .connection
            .execute_batch(
                "ALTER TABLE run_model_spend DROP COLUMN workspace_id;
                 DROP TABLE workspace_month_spend;",
            )
            .unwrap();
        drop(store);
        let mut store = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
        // Where it was spent is not known: it is given the workspace its workflow is in at this opening.
        let placed: Option<String> = store
            .connection
            .query_row("SELECT workspace_id FROM run_model_spend", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(placed.as_deref(), Some("default"));
        // And the month it was written in is charged with it, once.
        assert!(close(of(&store, "default"), 0.9));
        // From then on it stays there.
        store.assign_workflow_workspace("keeper", "ops").unwrap();
        assert!(close(of(&store, "default"), 0.9));
        assert_eq!(of(&store, "ops"), 0.0);
        // What is spent after the move is the new workspace's.
        spent(&mut store, NOW - 1, 0.4);
        assert!(close(of(&store, "ops"), 0.4));
        // Opening again moves nothing and charges nothing twice.
        for _ in 0..2 {
            drop(store);
            store = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
            assert!(close(of(&store, "ops"), 0.4));
            assert!(close(of(&store, "default"), 0.9));
        }
    }

    /// Writes what an attempt of a step of `run` has spent so far.
    fn charge(store: &mut SqliteStore, run: i64, node: &str, cost: f64, at: i64) {
        let tx = store.write().unwrap();
        record(
            &tx,
            &StepSpend {
                run_id: run,
                node_id: node.into(),
                epoch: 1,
                calls: 1,
                prompt_tokens: 10,
                completion_tokens: 10,
                cost_usd: cost,
                refused: None,
            },
            at,
        )
        .unwrap();
        tx.commit().unwrap();
    }

    fn in_month(store: &SqliteStore, at: i64) -> f64 {
        month_metered_cost(
            &store.connection,
            "default",
            crate::datetime::month_start_ms(at),
        )
        .unwrap()
    }

    #[test]
    fn a_spend_is_counted_in_the_month_it_was_written_in_whenever_its_run_began() {
        let (_home, mut store) = store("month-crossing");
        publish(&mut store);
        // 2027-02-01T00:00:00Z, and an hour either side of it.
        let february = crate::datetime::month_start_ms(NOW + 20 * DAY);
        assert_eq!(february, 1_801_440_000_000);
        const HOUR: i64 = 3_600_000;
        let (eve, morning) = (february - HOUR, february + HOUR);

        // A run begun on 15 January spends $3 that day.
        let run = spent(&mut store, NOW, 3.0);
        assert!(close(in_month(&store, NOW), 3.0));
        // It is still going on 31 January, and on 1 February another of its steps spends $4.
        charge(&mut store, run, "late", 4.0, morning);
        assert!(close(in_month(&store, eve), 3.0), "January keeps its own");
        assert!(close(in_month(&store, morning), 4.0), "February is charged");

        // An attempt written on the eve with $2 and written again in February with $5 so far:
        // February is charged the $3 added, and the $2 stay in January.
        charge(&mut store, run, "slow", 2.0, eve);
        assert!(close(in_month(&store, eve), 5.0));
        charge(&mut store, run, "slow", 5.0, morning);
        assert!(close(in_month(&store, eve), 5.0));
        assert!(close(in_month(&store, morning), 7.0));
        // The same figure written again adds nothing; a lower one gives nothing back.
        charge(&mut store, run, "slow", 5.0, morning + 1);
        charge(&mut store, run, "slow", 1.0, morning + 2);
        assert!(close(in_month(&store, morning), 7.0));
        assert!(close(in_month(&store, eve), 5.0));

        // The enforced limit is held against each month's own spend.
        budget(&mut store, 10.0, true);
        assert!(near(left(&mut store, eve), 5.0));
        assert!(near(left(&mut store, morning), 3.0));
        // A month nothing was written in has all of it left.
        assert!(near(left(&mut store, morning + 40 * DAY), 10.0));
    }

    #[test]
    fn a_save_that_leaves_the_switch_out_keeps_it_as_it_was() {
        let (_home, mut store) = store("month-keep");
        let put = |store: &mut SqliteStore, limit: f64, enforce: Option<bool>| {
            store
                .put_workspace_budget(
                    "default",
                    BudgetDraft {
                        monthly_limit_usd: limit,
                        warn_at_pct: 80.0,
                        enforce,
                        monthly_run_limit: None,
                    },
                    NOW,
                )
                .unwrap()
        };
        // A new budget stops nothing unless asked to.
        assert!(!put(&mut store, 1.0, None).enforce);
        assert!(put(&mut store, 1.0, Some(true)).enforce);
        // A caller that knows only the limit and the warning changes those and nothing else.
        let kept = put(&mut store, 2.5, None);
        assert_eq!((kept.monthly_limit_usd, kept.enforce), (2.5, true));
        // Only an explicit false turns it off; left out after that, it stays off.
        assert!(!put(&mut store, 2.5, Some(false)).enforce);
        assert!(!put(&mut store, 3.0, None).enforce);

        // As a request body: left out and null are both "not said".
        let only_limit: BudgetDraft =
            serde_json::from_str(r#"{"monthly_limit_usd": 4.0, "warn_at_pct": 50}"#).unwrap();
        assert_eq!(only_limit.enforce, None);
        let null: BudgetDraft =
            serde_json::from_str(r#"{"monthly_limit_usd": 4.0, "enforce": null}"#).unwrap();
        assert_eq!(null.enforce, None);
        let off: BudgetDraft =
            serde_json::from_str(r#"{"monthly_limit_usd": 4.0, "enforce": false}"#).unwrap();
        assert_eq!(off.enforce, Some(false));
    }

    #[test]
    fn a_store_from_before_the_switch_gains_it_turned_off() {
        let (home, mut store) = store("month-old");
        budget(&mut store, 7.5, true);
        store
            .connection
            .execute_batch("ALTER TABLE workspace_budgets DROP COLUMN enforce;")
            .unwrap();
        drop(store);
        let reopened = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
        let kept = reopened.workspace_budget("default").unwrap();
        assert_eq!((kept.monthly_limit_usd, kept.enforce), (7.5, false));
        // Opening again changes nothing.
        drop(reopened);
        let again = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
        assert!(!again.workspace_budget("default").unwrap().enforce);
    }
}
