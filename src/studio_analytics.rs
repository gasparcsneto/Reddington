//! Workspace-scoped Studio analytics over persisted runs, telemetry, and arena picks.
use crate::model::Result;
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::params;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

const RECENT_RUNS: i64 = 20;

#[derive(Clone, Debug, Serialize)]
pub struct AnalyticsSummary {
    pub workspace_id: String,
    pub total_runs: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub awaiting_approval: u64,
    pub running: u64,
    pub success_rate: f64,
    pub average_duration_ms: f64,
    pub p95_duration_ms: f64,
    pub approvals: ApprovalCounts,
    pub providers: Vec<ProviderBreakdown>,
    pub node_kinds: Vec<NodeKindBreakdown>,
    pub recent_runs: Vec<RecentRun>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ApprovalCounts {
    pub pending: u64,
    pub approved: u64,
    pub denied: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderBreakdown {
    pub provider_id: String,
    pub model_id: Option<String>,
    pub invocations: u64,
    pub successes: u64,
    pub success_rate: f64,
    pub average_latency_ms: f64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub standard: u64,
    pub abliterated: u64,
    pub arena_wins: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct NodeKindBreakdown {
    pub kind: String,
    pub invocations: u64,
    pub successes: u64,
    pub failures: u64,
    pub average_latency_ms: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecentRun {
    pub run_id: i64,
    pub workflow_id: String,
    pub workflow_name: String,
    pub state: String,
    pub duration_ms: Option<i64>,
    pub created_ms: i64,
    pub finished_ms: Option<i64>,
}

fn rate(successes: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (successes as f64) / (total as f64)
    }
}

fn average(total: i64, count: u64) -> f64 {
    if count == 0 {
        0.0
    } else {
        (total as f64) / (count as f64)
    }
}

fn percentile_95(mut values: Vec<i64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_unstable();
    let index = ((values.len() as f64) * 0.95).ceil() as usize;
    let index = index.saturating_sub(1).min(values.len() - 1);
    values[index] as f64
}

fn tokens_from_output(output: Option<&str>) -> (u64, u64) {
    let Some(raw) = output else {
        return (0, 0);
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return (0, 0);
    };
    let usage = value.get("usage").unwrap_or(&value);
    let prompt = usage
        .get("prompt_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let completion = usage
        .get("completion_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    (prompt, completion)
}

impl SqliteStore {
    pub fn analytics_summary(&self, workspace_id: &str) -> Result<AnalyticsSummary> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut run_statement = self.connection.prepare(
            "SELECT r.id, r.workflow_id, w.name, r.state, r.created_ms, r.finished_ms
             FROM runs r
             JOIN workflows w ON w.id = r.workflow_id
             WHERE COALESCE(w.workspace_id, 'default') = ?1
             ORDER BY r.id DESC",
        )?;
        let run_rows = run_statement.query_map([&workspace_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, Option<i64>>(5)?,
            ))
        })?;
        let runs = run_rows.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(run_statement);

        let mut awaiting = BTreeMap::new();
        let mut awaiting_statement = self.connection.prepare(
            "SELECT DISTINCT s.run_id
             FROM steps s
             JOIN runs r ON r.id = s.run_id
             JOIN workflows w ON w.id = r.workflow_id
             WHERE COALESCE(w.workspace_id, 'default') = ?1
               AND s.state = 'awaiting_approval'",
        )?;
        let awaiting_rows =
            awaiting_statement.query_map([&workspace_id], |row| row.get::<_, i64>(0))?;
        for run_id in awaiting_rows {
            awaiting.insert(run_id?, true);
        }
        drop(awaiting_statement);

        let mut succeeded = 0;
        let mut failed = 0;
        let mut cancelled = 0;
        let mut running = 0;
        let mut awaiting_approval = 0;
        let mut durations = Vec::new();
        let mut duration_sum = 0;
        let mut recent_runs = Vec::new();
        for (index, (run_id, workflow_id, workflow_name, state, created_ms, finished_ms)) in
            runs.iter().enumerate()
        {
            let waiting = awaiting.contains_key(run_id);
            if waiting {
                awaiting_approval += 1;
            }
            match state.as_str() {
                "succeeded" => succeeded += 1,
                "dead_letter" => failed += 1,
                "cancelled" => cancelled += 1,
                _ if !waiting => running += 1,
                _ => {}
            }
            let duration_ms = finished_ms.map(|finished| finished.saturating_sub(*created_ms));
            if let Some(duration) = duration_ms {
                durations.push(duration);
                duration_sum += duration;
            }
            if (index as i64) < RECENT_RUNS {
                recent_runs.push(RecentRun {
                    run_id: *run_id,
                    workflow_id: workflow_id.clone(),
                    workflow_name: workflow_name.clone(),
                    state: if waiting {
                        "awaiting_approval".into()
                    } else {
                        state.clone()
                    },
                    duration_ms,
                    created_ms: *created_ms,
                    finished_ms: *finished_ms,
                });
            }
        }
        let total_runs = runs.len() as u64;

        let mut approvals = ApprovalCounts::default();
        if table_exists(self, "workflow_permission_gates")? {
            let mut approval_statement = self.connection.prepare(
                "SELECT g.state, COUNT(*)
                 FROM workflow_permission_gates g
                 JOIN runs r ON r.id = g.run_id
                 JOIN workflows w ON w.id = r.workflow_id
                 WHERE COALESCE(w.workspace_id, 'default') = ?1
                 GROUP BY g.state",
            )?;
            let approval_rows = approval_statement.query_map([&workspace_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in approval_rows {
                let (state, count) = row?;
                match state.as_str() {
                    "awaiting_approval" => approvals.pending = count as u64,
                    "approved" => approvals.approved = count as u64,
                    "denied" => approvals.denied = count as u64,
                    _ => {}
                }
            }
        }

        let mut providers: BTreeMap<(String, Option<String>), ProviderAccum> = BTreeMap::new();
        let mut node_kinds: BTreeMap<String, NodeAccum> = BTreeMap::new();
        if table_exists(self, "workflow_node_telemetry")? {
            let mut telemetry_statement = self.connection.prepare(
                "SELECT t.kind, t.status, t.duration_ms, t.provider_id, t.model_class, s.output,
                        (SELECT p.model_id FROM model_providers p WHERE p.id = t.provider_id)
                 FROM workflow_node_telemetry t
                 JOIN runs r ON r.id = t.run_id
                 JOIN workflows w ON w.id = r.workflow_id
                 LEFT JOIN steps s ON s.run_id = t.run_id AND s.node_id = t.node_id
                 WHERE COALESCE(w.workspace_id, 'default') = ?1",
            )?;
            let telemetry_rows = telemetry_statement.query_map([&workspace_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                ))
            })?;
            for row in telemetry_rows {
                let (kind, status, duration_ms, provider_id, model_class, output, model_id) = row?;
                // A node on a branch that was not taken did not run.
                if status == "skipped" {
                    continue;
                }
                // A compare node's candidates are counted below, one call
                // each: its own row would count the winner a second time,
                // with the time all candidates took together.
                let provider_id = provider_id.filter(|_| kind != "compare");
                let node = node_kinds.entry(kind).or_default();
                node.invocations += 1;
                node.latency_sum += duration_ms;
                if matches!(status.as_str(), "ok" | "retried" | "planned") {
                    node.successes += 1;
                } else if status == "error" {
                    node.failures += 1;
                }
                if let Some(provider_id) = provider_id {
                    let entry = providers
                        .entry((provider_id, model_id.clone()))
                        .or_default();
                    entry.invocations += 1;
                    entry.latency_sum += duration_ms;
                    if matches!(status.as_str(), "ok" | "retried" | "planned") {
                        entry.successes += 1;
                    }
                    match model_class.as_deref() {
                        Some("abliterated") => entry.abliterated += 1,
                        Some("standard") => entry.standard += 1,
                        _ => {}
                    }
                    let (prompt, completion) = tokens_from_output(output.as_deref());
                    entry.prompt_tokens += prompt;
                    entry.completion_tokens += completion;
                    if entry.model_id.is_none() {
                        entry.model_id = model_id;
                    }
                }
            }
        }

        if table_exists(self, "workflow_compare_results")? {
            let mut compare_statement = self.connection.prepare(
                "SELECT c.provider_id, c.model_class, c.latency_ms, c.status, c.winner,
                        (SELECT p.model_id FROM model_providers p WHERE p.id = c.provider_id)
                 FROM workflow_compare_results c
                 JOIN runs r ON r.id = c.run_id
                 JOIN workflows w ON w.id = r.workflow_id
                 WHERE COALESCE(w.workspace_id, 'default') = ?1
                   AND c.provider_id IS NOT NULL",
            )?;
            let compare_rows = compare_statement.query_map([&workspace_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })?;
            for row in compare_rows {
                let (provider_id, model_class, latency_ms, status, winner, model_id) = row?;
                let entry = providers
                    .entry((provider_id, model_id.clone()))
                    .or_default();
                // Every candidate of every comparison was a call. Only the
                // first used to be counted, and only for a provider with no
                // other call.
                entry.invocations += 1;
                entry.latency_sum += latency_ms;
                if status == "ok" || status == "planned" {
                    entry.successes += 1;
                }
                match model_class.as_deref() {
                    Some("abliterated") => entry.abliterated += 1,
                    Some("standard") => entry.standard += 1,
                    _ => {}
                }
                if winner == 1 {
                    entry.arena_wins += 1;
                }
                if entry.model_id.is_none() {
                    entry.model_id = model_id;
                }
            }
        }

        Ok(AnalyticsSummary {
            workspace_id,
            total_runs,
            succeeded,
            failed,
            cancelled,
            awaiting_approval,
            running,
            success_rate: rate(succeeded, succeeded + failed),
            average_duration_ms: average(duration_sum, durations.len() as u64),
            p95_duration_ms: percentile_95(durations),
            approvals,
            providers: providers
                .into_iter()
                .map(|((provider_id, model_id), accum)| ProviderBreakdown {
                    provider_id,
                    model_id: accum.model_id.or(model_id),
                    invocations: accum.invocations,
                    successes: accum.successes,
                    success_rate: rate(accum.successes, accum.invocations),
                    average_latency_ms: average(accum.latency_sum, accum.invocations),
                    prompt_tokens: accum.prompt_tokens,
                    completion_tokens: accum.completion_tokens,
                    standard: accum.standard,
                    abliterated: accum.abliterated,
                    arena_wins: accum.arena_wins,
                })
                .collect(),
            node_kinds: node_kinds
                .into_iter()
                .map(|(kind, accum)| NodeKindBreakdown {
                    kind,
                    invocations: accum.invocations,
                    successes: accum.successes,
                    failures: accum.failures,
                    average_latency_ms: average(accum.latency_sum, accum.invocations),
                })
                .collect(),
            recent_runs,
        })
    }
}

#[derive(Default)]
struct ProviderAccum {
    model_id: Option<String>,
    invocations: u64,
    successes: u64,
    latency_sum: i64,
    prompt_tokens: u64,
    completion_tokens: u64,
    standard: u64,
    abliterated: u64,
    arena_wins: u64,
}

#[derive(Default)]
struct NodeAccum {
    invocations: u64,
    successes: u64,
    failures: u64,
    latency_sum: i64,
}

fn table_exists(store: &SqliteStore, name: &str) -> Result<bool> {
    let found: i64 = store.connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
        params![name],
        |row| row.get(0),
    )?;
    Ok(found > 0)
}
