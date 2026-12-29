//! Ceilings on what one run may spend.
//!
//! A workflow may set `limits` (model tokens, estimated model cost, step
//! executions) and the instance may set the same three as a ceiling no
//! workflow can raise. Two deterministic checks enforce them:
//!
//! * inside a step, every model call asks the step's [`Meter`] first, so a
//!   node that calls models in a loop cannot start a call past the ceiling;
//! * at the queue, a step is not handed out once its run is at a ceiling, and
//!   a step during which a call was refused settles as a failed run, whatever
//!   the node made of the refusal.
//!
//! Tokens are counted with the estimate the cost tracker already uses (four
//! characters a token) over the prompt sent and the text received; cost uses
//! the provider's configured rates and is zero for local providers. What a
//! run's sub-workflows spend counts against the run.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

use crate::model::{Error, Result};
use crate::model_providers::{Locality, ModelProvider};
use crate::sqlite::SqliteStore;

/// Highest values a ceiling accepts.
pub const MAX_TOKENS: u64 = 10_000_000_000;
pub const MAX_COST_USD: f64 = 1_000_000.0;
pub const MAX_STEPS: u32 = 100_000;
/// Seven days.
pub const MAX_SECONDS: u32 = 604_800;

const MICRO: f64 = 1_000_000.0;

/// The ceilings of one workflow, or of the instance. An unset field is no ceiling.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunLimits {
    /// Model tokens (prompt plus completion) the run may use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    /// Estimated model cost the run may reach, in US dollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_usd: Option<f64>,
    /// Step executions the run may make, retries included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u32>,
    /// Seconds the run may take, from when it was asked for until it ends.
    /// Time spent waiting (a wait node, a person's answer, a retry's pause,
    /// a busy queue) counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_seconds: Option<u32>,
}

impl RunLimits {
    pub fn is_empty(&self) -> bool {
        self.max_tokens.is_none()
            && self.max_cost_usd.is_none()
            && self.max_steps.is_none()
            && self.max_seconds.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .max_tokens
            .is_some_and(|value| value == 0 || value > MAX_TOKENS)
        {
            return Err(Error::Invalid(format!(
                "limits.max_tokens must be from 1 to {MAX_TOKENS}"
            )));
        }
        if self
            .max_cost_usd
            .is_some_and(|value| !value.is_finite() || value <= 0.0 || value > MAX_COST_USD)
        {
            return Err(Error::Invalid(format!(
                "limits.max_cost_usd must be above 0 and at most {MAX_COST_USD}"
            )));
        }
        if self
            .max_steps
            .is_some_and(|value| value == 0 || value > MAX_STEPS)
        {
            return Err(Error::Invalid(format!(
                "limits.max_steps must be from 1 to {MAX_STEPS}"
            )));
        }
        if self
            .max_seconds
            .is_some_and(|value| value == 0 || value > MAX_SECONDS)
        {
            return Err(Error::Invalid(format!(
                "limits.max_seconds must be from 1 to {MAX_SECONDS}"
            )));
        }
        Ok(())
    }

    /// These ceilings with `ceiling` applied on top: for each field the
    /// smaller of the two wins, so a workflow can lower the instance's
    /// ceiling and never raise it.
    pub fn under(&self, ceiling: &RunLimits) -> RunLimits {
        fn lower<T: PartialOrd + Copy>(own: Option<T>, ceiling: Option<T>) -> Option<T> {
            match (own, ceiling) {
                (Some(own), Some(ceiling)) => Some(if ceiling < own { ceiling } else { own }),
                (own, ceiling) => own.or(ceiling),
            }
        }
        RunLimits {
            max_tokens: lower(self.max_tokens, ceiling.max_tokens),
            max_cost_usd: lower(self.max_cost_usd, ceiling.max_cost_usd),
            max_steps: lower(self.max_steps, ceiling.max_steps),
            max_seconds: lower(self.max_seconds, ceiling.max_seconds),
        }
    }
}

/// Which ceiling stopped a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitKind {
    Tokens,
    Cost,
    Steps,
    Time,
    /// Not a ceiling of the run: its workspace's enforced monthly limit.
    MonthBudget,
    /// Nor this: its workspace's monthly number of runs.
    MonthRuns,
}

impl LimitKind {
    /// The failure code a stopped step and its run carry.
    pub fn code(self) -> &'static str {
        match self {
            Self::Tokens => "run_limit_tokens",
            Self::Cost => "run_limit_cost",
            Self::Steps => "run_limit_steps",
            Self::Time => "run_limit_time",
            Self::MonthBudget => "run_limit_month_budget",
            Self::MonthRuns => "run_limit_month_runs",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [
            Self::Tokens,
            Self::Cost,
            Self::Steps,
            Self::Time,
            Self::MonthBudget,
            Self::MonthRuns,
        ]
        .into_iter()
        .find(|kind| kind.code() == code)
    }

    fn tag(self) -> u8 {
        match self {
            Self::Tokens => 1,
            Self::Cost => 2,
            Self::Steps => 3,
            Self::Time => 4,
            Self::MonthBudget => 5,
            Self::MonthRuns => 6,
        }
    }

    fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Tokens),
            2 => Some(Self::Cost),
            3 => Some(Self::Steps),
            4 => Some(Self::Time),
            5 => Some(Self::MonthBudget),
            6 => Some(Self::MonthRuns),
            _ => None,
        }
    }
}

/// What a claimed step starts from: the ceilings in force and what its run
/// (sub-workflows included) had already spent when the step was handed out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Budget {
    pub limits: RunLimits,
    pub tokens: u64,
    pub cost_usd: f64,
    /// What the workspace's enforced monthly limit still allowed when the
    /// step was handed out; `None` when no limit stops anything.
    pub month_left_usd: Option<f64>,
}

/// What one attempt of a step spent on model calls.
#[derive(Clone, Debug, PartialEq)]
pub struct StepSpend {
    pub run_id: i64,
    pub node_id: String,
    pub epoch: i64,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cost_usd: f64,
    /// Set when a model call was refused because of a ceiling.
    pub refused: Option<LimitKind>,
}

/// Counts the model calls of one attempt and refuses those past a ceiling.
pub struct Meter {
    run_id: i64,
    node_id: String,
    epoch: i64,
    budget: Budget,
    calls: AtomicU64,
    prompt_tokens: AtomicU64,
    completion_tokens: AtomicU64,
    micro_usd: AtomicU64,
    refused: AtomicU8,
}

impl Meter {
    pub fn new(run_id: i64, node_id: &str, epoch: i64, budget: Budget) -> Arc<Self> {
        Arc::new(Self {
            run_id,
            node_id: node_id.to_owned(),
            epoch,
            budget,
            calls: AtomicU64::new(0),
            prompt_tokens: AtomicU64::new(0),
            completion_tokens: AtomicU64::new(0),
            micro_usd: AtomicU64::new(0),
            refused: AtomicU8::new(0),
        })
    }

    fn tokens(&self) -> u64 {
        self.budget
            .tokens
            .saturating_add(self.prompt_tokens.load(Ordering::Relaxed))
            .saturating_add(self.completion_tokens.load(Ordering::Relaxed))
    }

    /// What this attempt's own calls have cost so far.
    fn own_cost_usd(&self) -> f64 {
        self.micro_usd.load(Ordering::Relaxed) as f64 / MICRO
    }

    fn cost_usd(&self) -> f64 {
        self.budget.cost_usd + self.own_cost_usd()
    }

    /// Whether a call sending `prompt` may start. A refusal is remembered:
    /// the step then settles as a run stopped by that ceiling.
    pub fn admit(&self, prompt: &str) -> std::result::Result<(), LimitKind> {
        let refusal = if self.budget.limits.max_tokens.is_some_and(|max| {
            self.tokens()
                .saturating_add(crate::studio_budget::estimate_tokens(prompt))
                > max
        }) {
            Some(LimitKind::Tokens)
        } else if self
            .budget
            .limits
            .max_cost_usd
            .is_some_and(|max| self.cost_usd() >= max)
        {
            Some(LimitKind::Cost)
        } else if self
            .budget
            .month_left_usd
            .is_some_and(|left| self.own_cost_usd() >= left)
        {
            // What this attempt has spent used up what the month had left.
            Some(LimitKind::MonthBudget)
        } else {
            None
        };
        match refusal {
            Some(kind) => {
                // The first refusal names the ceiling.
                let _ = self.refused.compare_exchange(
                    0,
                    kind.tag(),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                );
                crate::ops_guard::count(crate::ops_guard::Counter::ModelCallsRefused, 1);
                Err(kind)
            }
            None => Ok(()),
        }
    }

    /// Counts a call that reached its provider.
    pub fn charge(&self, provider: &ModelProvider, prompt: &str, reply: &str) {
        let prompt_tokens = crate::studio_budget::estimate_tokens(prompt);
        let completion_tokens = crate::studio_budget::estimate_tokens(reply);
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.prompt_tokens
            .fetch_add(prompt_tokens, Ordering::Relaxed);
        self.completion_tokens
            .fetch_add(completion_tokens, Ordering::Relaxed);
        if provider.locality != Locality::Local {
            let cost = crate::studio_budget::estimate_cost(
                prompt_tokens,
                completion_tokens,
                provider.input_cost_per_1m,
                provider.output_cost_per_1m,
            );
            self.micro_usd
                .fetch_add((cost * MICRO).round().max(0.0) as u64, Ordering::Relaxed);
        }
    }

    pub fn spend(&self) -> StepSpend {
        StepSpend {
            run_id: self.run_id,
            node_id: self.node_id.clone(),
            epoch: self.epoch,
            calls: self.calls.load(Ordering::Relaxed),
            prompt_tokens: self.prompt_tokens.load(Ordering::Relaxed),
            completion_tokens: self.completion_tokens.load(Ordering::Relaxed),
            cost_usd: self.micro_usd.load(Ordering::Relaxed) as f64 / MICRO,
            refused: LimitKind::from_tag(self.refused.load(Ordering::Relaxed)),
        }
    }
}

tokio::task_local! {
    static METER: Arc<Meter>;
}

/// Runs `step` with every model call it makes counted by `meter`.
pub async fn with_meter<F: Future>(meter: Arc<Meter>, step: F) -> F::Output {
    METER.scope(meter, step).await
}

/// Asks the meter of the step in progress, if any, whether a call may start.
pub fn admit(prompt: &str) -> std::result::Result<(), LimitKind> {
    METER
        .try_with(|meter| meter.admit(prompt))
        .unwrap_or(Ok(()))
}

/// Counts a finished call on the meter of the step in progress, if any.
pub fn charge(provider: &ModelProvider, prompt: &str, reply: &str) {
    let _ = METER.try_with(|meter| meter.charge(provider, prompt, reply));
}

/// What the step in progress has spent so far, if a step is in progress.
pub fn current() -> Option<StepSpend> {
    METER.try_with(|meter| meter.spend()).ok()
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_model_spend (
            run_id INTEGER NOT NULL,
            node_id TEXT NOT NULL,
            epoch INTEGER NOT NULL,
            calls INTEGER NOT NULL CHECK(calls >= 0),
            prompt_tokens INTEGER NOT NULL CHECK(prompt_tokens >= 0),
            completion_tokens INTEGER NOT NULL CHECK(completion_tokens >= 0),
            cost_usd REAL NOT NULL CHECK(cost_usd >= 0),
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY (run_id, node_id, epoch)
        ) STRICT;",
    )?;
    // The workspace a spend is counted against is written with the spend and
    // kept: a workflow that later moves to another workspace takes none of
    // what it already spent with it. A store from before the column gains it,
    // and what it already holds is given, once, the workspace its workflow is
    // in at this opening (where it was spent is no longer known).
    let has_workspace: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('run_model_spend') WHERE name='workspace_id')",
        [],
        |row| row.get(0),
    )?;
    if !has_workspace {
        tx.execute_batch("ALTER TABLE run_model_spend ADD COLUMN workspace_id TEXT;")?;
    }
    let placed: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workflows') WHERE name='workspace_id')
            AND EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='runs')",
        [],
        |row| row.get(0),
    )?;
    if placed {
        tx.execute(
            "UPDATE run_model_spend SET workspace_id = (
                SELECT COALESCE(w.workspace_id, 'default') FROM runs r
                JOIN workflows w ON w.id = r.workflow_id WHERE r.id = run_model_spend.run_id)
             WHERE workspace_id IS NULL",
            [],
        )?;
    }
    // What each workspace spent in each calendar month (UTC), by when the
    // spend was written and not by when its run began: a run that began last
    // month and calls a model this month spends this month's allowance. A
    // store from before the table is given, once, what it already holds, by
    // the time each spend was last written.
    let had_months: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workspace_month_spend')",
        [],
        |row| row.get(0),
    )?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS workspace_month_spend (
            workspace_id TEXT NOT NULL,
            month_start_ms INTEGER NOT NULL,
            cost_usd REAL NOT NULL CHECK(cost_usd >= 0),
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY (workspace_id, month_start_ms)
        ) STRICT;",
    )?;
    if !had_months {
        let held: Vec<(String, i64, f64)> = {
            let mut statement = tx.prepare(
                "SELECT COALESCE(workspace_id, 'default'), updated_ms, cost_usd
                 FROM run_model_spend WHERE cost_usd > 0",
            )?;
            let rows =
                statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (workspace, written_ms, cost) in held {
            add_to_month(tx, &workspace, written_ms, cost)?;
        }
    }
    Ok(())
}

/// Adds `cost` to what `workspace` spent in the month `at_ms` is in.
fn add_to_month(tx: &Transaction<'_>, workspace: &str, at_ms: i64, cost: f64) -> Result<()> {
    tx.execute(
        "INSERT INTO workspace_month_spend(workspace_id,month_start_ms,cost_usd,updated_ms)
         VALUES(?1,?2,?3,?4)
         ON CONFLICT(workspace_id,month_start_ms) DO UPDATE SET
            cost_usd=workspace_month_spend.cost_usd+excluded.cost_usd,
            updated_ms=excluded.updated_ms",
        params![
            workspace,
            crate::datetime::month_start_ms(at_ms),
            cost,
            at_ms
        ],
    )?;
    Ok(())
}

/// Model spend of a run and of every sub-workflow run under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Spent {
    pub model_calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub tokens: u64,
    pub cost_usd: f64,
    /// Step executions of the run itself, retries included.
    pub steps: u32,
}

pub(crate) fn spent(tx: &Transaction<'_>, run: i64) -> Result<Spent> {
    let (calls, prompt, completion, cost): (i64, i64, i64, f64) = tx.query_row(
        "WITH RECURSIVE family(id) AS (
            SELECT ?1
            UNION
            SELECT child.child_run_id FROM workflow_subworkflow_children AS child
            JOIN family ON child.parent_run_id=family.id
         )
         SELECT COALESCE(SUM(calls),0), COALESCE(SUM(prompt_tokens),0),
                COALESCE(SUM(completion_tokens),0), COALESCE(SUM(cost_usd),0.0)
         FROM run_model_spend WHERE run_id IN (SELECT id FROM family)",
        [run],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let steps: i64 = tx.query_row(
        "SELECT COALESCE(SUM(attempt),0) FROM steps WHERE run_id=?1",
        [run],
        |row| row.get(0),
    )?;
    let prompt = prompt.max(0) as u64;
    let completion = completion.max(0) as u64;
    Ok(Spent {
        model_calls: calls.max(0) as u64,
        prompt_tokens: prompt,
        completion_tokens: completion,
        tokens: prompt.saturating_add(completion),
        cost_usd: cost.max(0.0),
        steps: u32::try_from(steps.max(0)).unwrap_or(u32::MAX),
    })
}

/// The ceilings in force for a run of `workflow`: its own, under the instance's.
pub fn effective(workflow: &crate::model::Workflow) -> RunLimits {
    workflow
        .limits
        .unwrap_or_default()
        .under(&crate::ops_guard::limits().run_limits())
}

/// The ceiling that stops a step from being handed out, if one does.
/// Tokens and cost stop only steps that call models: a run at its ceiling
/// may still finish steps that spend nothing.
pub(crate) fn stops_claim(
    limits: &RunLimits,
    spent: &Spent,
    calls_models: bool,
) -> Option<LimitKind> {
    if limits.max_steps.is_some_and(|max| spent.steps >= max) {
        return Some(LimitKind::Steps);
    }
    if !calls_models {
        return None;
    }
    if limits.max_tokens.is_some_and(|max| spent.tokens >= max) {
        return Some(LimitKind::Tokens);
    }
    if limits.max_cost_usd.is_some_and(|max| spent.cost_usd >= max) {
        return Some(LimitKind::Cost);
    }
    None
}

/// Whether a run asked for at `created_ms` has used up its time at `now`.
pub(crate) fn overdue(limits: &RunLimits, created_ms: i64, now: i64) -> bool {
    limits
        .max_seconds
        .is_some_and(|max| now.saturating_sub(created_ms) >= i64::from(max) * 1_000)
}

/// The step a run stopped from outside is charged to: the one being worked
/// on if there is one, else one the run is held at (asleep, with a person,
/// ready for a worker), else the first that has not started.
fn open_step(tx: &Transaction<'_>, run: i64) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT node_id FROM steps WHERE run_id=?1
             AND state IN ('waiting','ready','awaiting_approval','approved','leased','sleeping','waiting_human')
             ORDER BY CASE state WHEN 'leased' THEN 0 WHEN 'waiting' THEN 2 ELSE 1 END, node_id LIMIT 1",
            [run],
            |row| row.get(0),
        )
        .optional()?)
}

/// Result of one independent watchdog sweep. Failed checks remain incomplete.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct TimeSweep {
    pub stopped: Vec<i64>,
    pub failures: u64,
}

/// How many revisions' time ceilings are remembered between passes.
const REMEMBERED: usize = 4_096;

/// Stores what an attempt spent. Storing the same attempt again replaces its row.
pub(crate) fn record(tx: &Transaction<'_>, spend: &StepSpend, now: i64) -> Result<()> {
    if spend.calls == 0 {
        return Ok(());
    }
    let key = params![spend.run_id, spend.node_id, spend.epoch];
    let before: f64 = tx
        .query_row(
            "SELECT cost_usd FROM run_model_spend WHERE run_id=?1 AND node_id=?2 AND epoch=?3",
            key,
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0.0);
    tx.execute(
        // The workspace is the one the run's workflow is in when the step's
        // spend is first written, and is not rewritten after that.
        "INSERT INTO run_model_spend(run_id,node_id,epoch,calls,prompt_tokens,completion_tokens,cost_usd,updated_ms,workspace_id)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,
            (SELECT COALESCE(w.workspace_id, 'default') FROM runs r
             JOIN workflows w ON w.id = r.workflow_id WHERE r.id = ?1))
         ON CONFLICT(run_id,node_id,epoch) DO UPDATE SET
            calls=excluded.calls, prompt_tokens=excluded.prompt_tokens,
            completion_tokens=excluded.completion_tokens, cost_usd=excluded.cost_usd,
            updated_ms=excluded.updated_ms,
            workspace_id=COALESCE(run_model_spend.workspace_id, excluded.workspace_id)",
        params![
            spend.run_id,
            spend.node_id,
            spend.epoch,
            spend.calls as i64,
            spend.prompt_tokens as i64,
            spend.completion_tokens as i64,
            spend.cost_usd,
            now
        ],
    )?;
    // The month is charged what this write added, at the time of this write
    // and to the workspace kept with the spend: an attempt written again
    // later moves nothing it had already charged to an earlier month. A
    // write that would lower an attempt's spend gives nothing back.
    let added = spend.cost_usd - before;
    if added > 0.0 {
        let workspace: Option<String> = tx.query_row(
            "SELECT workspace_id FROM run_model_spend WHERE run_id=?1 AND node_id=?2 AND epoch=?3",
            key,
            |row| row.get(0),
        )?;
        add_to_month(tx, workspace.as_deref().unwrap_or("default"), now, added)?;
    }
    Ok(())
}

/// A run's ceilings and spend, for the Studio.
#[derive(Clone, Debug, Serialize)]
pub struct RunLimitsView {
    pub run_id: i64,
    /// The ceilings in force: the workflow's own under the instance's.
    pub limits: RunLimits,
    /// The ceilings the workflow revision itself sets.
    pub workflow_limits: RunLimits,
    /// The ceilings the instance sets for every run.
    pub instance_limits: RunLimits,
    pub spent: Spent,
    /// The ceiling that stopped the run, if one did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<LimitKind>,
}

impl SqliteStore {
    /// Hands the store what the step in progress has spent, so the call that
    /// settles the step can store it in the same transaction.
    pub fn set_step_spend(&mut self, spend: Option<StepSpend>) {
        self.step_spend = spend;
    }

    /// The workspace of the run whose step is in progress: `None` when no
    /// step is, and an error when one is and its workspace cannot be read.
    /// The two are not the same: outside a step there is no workspace to
    /// keep to, and inside one a workspace that could not be read is not
    /// leave to read every workspace.
    pub fn step_workspace(&self) -> Option<crate::model::Result<String>> {
        let run_id = self.step_spend.as_ref()?.run_id;
        Some(
            crate::ports::ExecutionQueue::run(self, run_id)
                .and_then(|view| self.workspace_for_workflow(&view.workflow_id)),
        )
    }

    /// The spend handed over for exactly this attempt, if any.
    pub(crate) fn step_spend_for(&self, claim: &crate::model::Claim) -> Option<StepSpend> {
        self.step_spend
            .as_ref()
            .filter(|spend| {
                spend.run_id == claim.run_id
                    && spend.node_id == claim.node.id
                    && spend.epoch == claim.epoch
            })
            .cloned()
    }

    /// Stores the spend of an attempt that ended without settling its step,
    /// such as one dropped because its run was cancelled.
    pub fn record_step_spend(&mut self, spend: &StepSpend, now: i64) -> Result<()> {
        let tx = self.write()?;
        record(&tx, spend, now)?;
        tx.commit()?;
        Ok(())
    }

    /// Compatibility path for direct callers: incomplete checks are not
    /// reported as a wholly successful sweep.
    pub fn stop_overdue_runs(&mut self, now: i64) -> Result<Vec<i64>> {
        let report = self.stop_overdue_runs_report(now)?;
        if report.failures != 0 {
            return Err(Error::Storage("some run-time ceiling checks failed".into()));
        }
        Ok(report.stopped)
    }

    /// Stops independently evaluable overdue runs. A damaged revision or
    /// failure while settling one run cannot starve every subsequent run.
    /// No workflow text, error detail or credentials are returned in the
    /// diagnostic count; failed checks will be tried again on the next pass.
    pub fn stop_overdue_runs_report(&mut self, now: i64) -> Result<TimeSweep> {
        let open: Vec<(i64, String, i64, i64)> = {
            let mut statement = self.connection.prepare_cached(
                "SELECT id,workflow_id,revision,created_ms FROM runs
                 WHERE state IN ('queued','running','waiting_human') ORDER BY id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut report = TimeSweep::default();
        let mut due = Vec::new();
        for (run, workflow_id, revision, created_ms) in open {
            let key = (workflow_id, revision);
            let limits = match self.run_time_limits.get(&key) {
                Some(limits) => *limits,
                None => {
                    let workflow =
                        match crate::sqlite::revision(&self.connection, &key.0, Some(key.1)) {
                            Ok(revision) => revision.workflow,
                            Err(_) => {
                                report.failures += 1;
                                continue;
                            }
                        };
                    let limits = effective(&workflow);
                    if self.run_time_limits.len() >= REMEMBERED {
                        self.run_time_limits.clear();
                    }
                    self.run_time_limits.insert(key, limits);
                    limits
                }
            };
            if overdue(&limits, created_ms, now) {
                due.push(run);
            }
        }
        for run in due {
            match self.stop_one_overdue_run(run, now) {
                Ok(true) => {
                    // The terminal transaction has committed. A failure in an
                    // ancillary refresh does not undo that result.
                    report.stopped.push(run);
                    if self.refresh_delegation_traces(run, now).is_err() {
                        report.failures += 1;
                    }
                    let _ = self.refresh_routine_history(now);
                    let _ = self.capture_run_failure(run, now);
                }
                Ok(false) => {}
                Err(_) => report.failures += 1,
            }
        }
        Ok(report)
    }

    fn stop_one_overdue_run(&mut self, run: i64, now: i64) -> Result<bool> {
        let tx = self.write()?;
        // Read again inside the write: the run may have ended meanwhile.
        let state: String = tx.query_row("SELECT state FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })?;
        let node = match state.as_str() {
            "queued" | "running" | "waiting_human" => open_step(&tx, run)?,
            _ => None,
        };
        let Some(node) = node else {
            tx.commit()?;
            return Ok(false);
        };
        crate::sqlite::stop_at_limit(&tx, run, &node, LimitKind::Time, now)?;
        crate::approvals_inbox::void_gates(&tx, run, now)?;
        tx.commit()?;
        Ok(true)
    }

    pub fn run_limits_view(&mut self, run_id: i64) -> Result<RunLimitsView> {
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let workflow =
            crate::ports::WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?
                .workflow;
        let tx = self.write()?;
        let spent = spent(&tx, run_id)?;
        let stopped_by: Option<String> = tx
            .query_row(
                "SELECT failure FROM steps WHERE run_id=?1 AND state='dead_letter'
                 AND failure LIKE 'run_limit_%' LIMIT 1",
                [run_id],
                |row| row.get(0),
            )
            .ok();
        tx.commit()?;
        Ok(RunLimitsView {
            run_id,
            limits: effective(&workflow),
            workflow_limits: workflow.limits.unwrap_or_default(),
            instance_limits: crate::ops_guard::limits().run_limits(),
            spent,
            stopped_by: stopped_by.as_deref().and_then(LimitKind::from_code),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(locality: Locality) -> ModelProvider {
        ModelProvider {
            id: "p".into(),
            name: "P".into(),
            kind: crate::model_providers::ProviderKind::OpenaiCompatible,
            classification: crate::model_providers::Classification::Standard,
            locality,
            model_id: "m".into(),
            base_url: None,
            context_window: None,
            api_key_env: None,
            secret_required: false,
            secret_configured: true,
            enabled: true,
            builtin: false,
            harness: None,
            revision: 1,
            created_ms: 1,
            updated_ms: 1,
            input_cost_per_1m: 2.0,
            output_cost_per_1m: 4.0,
        }
    }

    #[test]
    fn the_time_ceiling_takes_the_lower_value_and_is_due_to_the_millisecond() {
        let own = RunLimits {
            max_seconds: Some(600),
            ..RunLimits::default()
        };
        let instance = RunLimits {
            max_seconds: Some(60),
            ..RunLimits::default()
        };
        assert_eq!(own.under(&instance).max_seconds, Some(60));
        assert_eq!(instance.under(&own).max_seconds, Some(60));
        assert_eq!(own.under(&RunLimits::default()).max_seconds, Some(600));
        assert_eq!(RunLimits::default().under(&instance).max_seconds, Some(60));
        // A ceiling of its own makes the limits non-empty, so the queue checks them.
        assert!(!own.is_empty());
        for bad in [0, MAX_SECONDS + 1] {
            let limits = RunLimits {
                max_seconds: Some(bad),
                ..RunLimits::default()
            };
            assert!(limits.validate().is_err(), "{bad}");
        }
        for good in [1, MAX_SECONDS] {
            let limits = RunLimits {
                max_seconds: Some(good),
                ..RunLimits::default()
            };
            assert!(limits.validate().is_ok(), "{good}");
        }
        assert!(!overdue(&instance, 1_000, 60_999));
        assert!(overdue(&instance, 1_000, 61_000));
        assert!(!overdue(&RunLimits::default(), 0, i64::MAX));
        // A clock that went backwards, or the longest ceiling, does not overflow.
        assert!(!overdue(&instance, 5_000, 1_000));
        let longest = RunLimits {
            max_seconds: Some(u32::MAX),
            ..RunLimits::default()
        };
        assert!(overdue(&longest, i64::MIN, 0));
        assert!(!overdue(&longest, 0, 4_294_967_294_999));
        assert!(overdue(&longest, 0, 4_294_967_295_000));
        assert_eq!(
            LimitKind::from_code("run_limit_time"),
            Some(LimitKind::Time)
        );
        assert_eq!(
            LimitKind::from_tag(LimitKind::Time.tag()),
            Some(LimitKind::Time)
        );
        assert_eq!(
            serde_json::to_value(LimitKind::Time).unwrap(),
            serde_json::json!("time")
        );
    }

    #[test]
    fn a_workflow_lowers_the_instance_ceiling_and_never_raises_it() {
        let workflow = RunLimits {
            max_tokens: Some(500),
            max_cost_usd: Some(9.0),
            max_steps: None,
            max_seconds: None,
        };
        let instance = RunLimits {
            max_tokens: Some(2_000),
            max_cost_usd: Some(1.5),
            max_steps: Some(40),
            max_seconds: None,
        };
        assert_eq!(
            workflow.under(&instance),
            RunLimits {
                max_tokens: Some(500),
                max_cost_usd: Some(1.5),
                max_steps: Some(40),
                max_seconds: None,
            }
        );
        assert!(RunLimits::default().under(&RunLimits::default()).is_empty());
    }

    #[test]
    fn ceilings_outside_their_range_are_refused() {
        for limits in [
            RunLimits {
                max_tokens: Some(0),
                ..RunLimits::default()
            },
            RunLimits {
                max_cost_usd: Some(0.0),
                ..RunLimits::default()
            },
            RunLimits {
                max_cost_usd: Some(f64::NAN),
                ..RunLimits::default()
            },
            RunLimits {
                max_steps: Some(MAX_STEPS + 1),
                ..RunLimits::default()
            },
        ] {
            assert!(limits.validate().is_err(), "{limits:?}");
        }
        assert!(
            RunLimits {
                max_tokens: Some(1),
                max_cost_usd: Some(0.01),
                max_steps: Some(1),
                max_seconds: None,
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn a_meter_refuses_the_call_that_would_pass_the_token_ceiling() {
        let budget = Budget {
            limits: RunLimits {
                max_tokens: Some(30),
                ..RunLimits::default()
            },
            tokens: 10,
            cost_usd: 0.0,
            month_left_usd: None,
        };
        let meter = Meter::new(1, "agent", 1, budget);
        let cloud = provider(Locality::Cloud);
        // 40 characters are 10 tokens: 10 spent + 10 asked stays under 30.
        let prompt = "x".repeat(40);
        assert_eq!(meter.admit(&prompt), Ok(()));
        meter.charge(&cloud, &prompt, &"y".repeat(40));
        // 30 spent now: the next prompt of 10 tokens would reach 40.
        assert_eq!(meter.admit(&prompt), Err(LimitKind::Tokens));
        let spend = meter.spend();
        assert_eq!(
            (spend.calls, spend.prompt_tokens, spend.completion_tokens),
            (1, 10, 10)
        );
        assert_eq!(spend.refused, Some(LimitKind::Tokens));
    }

    #[test]
    fn cost_counts_cloud_calls_only() {
        let budget = Budget {
            limits: RunLimits {
                max_cost_usd: Some(0.00005),
                ..RunLimits::default()
            },
            tokens: 0,
            cost_usd: 0.0,
            month_left_usd: None,
        };
        let prompt = "x".repeat(40);
        let reply = "y".repeat(40);
        let local = Meter::new(1, "llm", 1, budget);
        for _ in 0..5 {
            assert_eq!(local.admit(&prompt), Ok(()));
            local.charge(&provider(Locality::Local), &prompt, &reply);
        }
        assert_eq!(local.spend().cost_usd, 0.0);

        let cloud = Meter::new(1, "llm", 1, budget);
        assert_eq!(cloud.admit(&prompt), Ok(()));
        // 10 prompt tokens at $2 and 10 completion tokens at $4 a million: $0.00006.
        cloud.charge(&provider(Locality::Cloud), &prompt, &reply);
        assert!((cloud.spend().cost_usd - 0.00006).abs() < 1e-9);
        assert_eq!(cloud.admit(&prompt), Err(LimitKind::Cost));
    }

    #[test]
    fn what_the_month_had_left_stops_the_call_after_it_is_spent() {
        let prompt = "x".repeat(40);
        let reply = "y".repeat(40);
        // 10 prompt tokens at $2 and 10 completion tokens at $4 a million: $0.00006 a call.
        let budget = Budget {
            month_left_usd: Some(0.0001),
            ..Budget::default()
        };
        let cloud = Meter::new(1, "llm", 1, budget);
        assert_eq!(cloud.admit(&prompt), Ok(()));
        cloud.charge(&provider(Locality::Cloud), &prompt, &reply);
        // $0.00006 spent of the $0.0001 that was left: one more call may start.
        assert_eq!(cloud.admit(&prompt), Ok(()));
        cloud.charge(&provider(Locality::Cloud), &prompt, &reply);
        assert_eq!(cloud.admit(&prompt), Err(LimitKind::MonthBudget));
        let spend = cloud.spend();
        assert_eq!(
            (spend.calls, spend.refused),
            (2, Some(LimitKind::MonthBudget))
        );
        assert_eq!(LimitKind::MonthBudget.code(), "run_limit_month_budget");
        assert_eq!(
            LimitKind::from_code("run_limit_month_budget"),
            Some(LimitKind::MonthBudget)
        );

        // Calls that cost nothing are not stopped by what the month has left.
        let local = Meter::new(1, "llm", 1, budget);
        for _ in 0..5 {
            assert_eq!(local.admit(&prompt), Ok(()));
            local.charge(&provider(Locality::Local), &prompt, &reply);
        }
        // Without an enforced limit nothing is held against the month.
        let free = Meter::new(1, "llm", 1, Budget::default());
        for _ in 0..5 {
            assert_eq!(free.admit(&prompt), Ok(()));
            free.charge(&provider(Locality::Cloud), &prompt, &reply);
        }
        // A run ceiling that is reached first names itself.
        let both = Meter::new(
            1,
            "llm",
            1,
            Budget {
                limits: RunLimits {
                    max_cost_usd: Some(0.00005),
                    ..RunLimits::default()
                },
                month_left_usd: Some(0.00005),
                ..Budget::default()
            },
        );
        both.charge(&provider(Locality::Cloud), &prompt, &reply);
        assert_eq!(both.admit(&prompt), Err(LimitKind::Cost));
    }

    #[test]
    fn a_run_at_its_ceiling_may_still_finish_steps_that_spend_nothing() {
        let limits = RunLimits {
            max_tokens: Some(100),
            max_cost_usd: None,
            max_steps: Some(5),
            max_seconds: None,
        };
        let spent = Spent {
            tokens: 100,
            steps: 3,
            ..Spent::default()
        };
        assert_eq!(stops_claim(&limits, &spent, false), None);
        assert_eq!(stops_claim(&limits, &spent, true), Some(LimitKind::Tokens));
        let spent = Spent { steps: 5, ..spent };
        assert_eq!(stops_claim(&limits, &spent, false), Some(LimitKind::Steps));
    }

    #[test]
    fn no_meter_in_scope_admits_and_counts_nothing() {
        assert_eq!(admit("anything"), Ok(()));
        charge(&provider(Locality::Cloud), "a", "b");
        assert!(current().is_none());
    }

    #[test]
    fn failure_codes_round_trip() {
        for kind in [LimitKind::Tokens, LimitKind::Cost, LimitKind::Steps] {
            assert_eq!(LimitKind::from_code(kind.code()), Some(kind));
            assert_eq!(LimitKind::from_tag(kind.tag()), Some(kind));
        }
        assert_eq!(LimitKind::from_code("transient"), None);
    }
}
