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

use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};

use crate::model::{Error, Result};
use crate::model_providers::{Locality, ModelProvider};
use crate::sqlite::SqliteStore;

/// Highest values a ceiling accepts.
pub const MAX_TOKENS: u64 = 10_000_000_000;
pub const MAX_COST_USD: f64 = 1_000_000.0;
pub const MAX_STEPS: u32 = 100_000;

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
}

impl RunLimits {
    pub fn is_empty(&self) -> bool {
        self.max_tokens.is_none() && self.max_cost_usd.is_none() && self.max_steps.is_none()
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
}

impl LimitKind {
    /// The failure code a stopped step and its run carry.
    pub fn code(self) -> &'static str {
        match self {
            Self::Tokens => "run_limit_tokens",
            Self::Cost => "run_limit_cost",
            Self::Steps => "run_limit_steps",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        [Self::Tokens, Self::Cost, Self::Steps]
            .into_iter()
            .find(|kind| kind.code() == code)
    }

    fn tag(self) -> u8 {
        match self {
            Self::Tokens => 1,
            Self::Cost => 2,
            Self::Steps => 3,
        }
    }

    fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Tokens),
            2 => Some(Self::Cost),
            3 => Some(Self::Steps),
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

    fn cost_usd(&self) -> f64 {
        self.budget.cost_usd + self.micro_usd.load(Ordering::Relaxed) as f64 / MICRO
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

/// Stores what an attempt spent. Storing the same attempt again replaces its row.
pub(crate) fn record(tx: &Transaction<'_>, spend: &StepSpend, now: i64) -> Result<()> {
    if spend.calls == 0 {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO run_model_spend(run_id,node_id,epoch,calls,prompt_tokens,completion_tokens,cost_usd,updated_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(run_id,node_id,epoch) DO UPDATE SET
            calls=excluded.calls, prompt_tokens=excluded.prompt_tokens,
            completion_tokens=excluded.completion_tokens, cost_usd=excluded.cost_usd,
            updated_ms=excluded.updated_ms",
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

    /// The workspace of the run whose step is in progress, if one is.
    pub fn step_workspace(&self) -> Option<String> {
        let run_id = self.step_spend.as_ref()?.run_id;
        let view = crate::ports::ExecutionQueue::run(self, run_id).ok()?;
        self.workflow_workspace_id(&view.workflow_id).ok()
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
    fn a_workflow_lowers_the_instance_ceiling_and_never_raises_it() {
        let workflow = RunLimits {
            max_tokens: Some(500),
            max_cost_usd: Some(9.0),
            max_steps: None,
        };
        let instance = RunLimits {
            max_tokens: Some(2_000),
            max_cost_usd: Some(1.5),
            max_steps: Some(40),
        };
        assert_eq!(
            workflow.under(&instance),
            RunLimits {
                max_tokens: Some(500),
                max_cost_usd: Some(1.5),
                max_steps: Some(40),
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
    fn a_run_at_its_ceiling_may_still_finish_steps_that_spend_nothing() {
        let limits = RunLimits {
            max_tokens: Some(100),
            max_cost_usd: None,
            max_steps: Some(5),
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
