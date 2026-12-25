//! Side-by-side comparison of two workflow runs.
use crate::model::{Error, Result};
use crate::ports::ExecutionQueue;
use crate::sqlite::SqliteStore;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

const MAX_DIFF_LINES: usize = 40;
const MAX_OUTPUT_CHARS: usize = 4_000;

#[derive(Clone, Debug, Serialize)]
pub struct RunCompareSummary {
    pub status_a: String,
    pub status_b: String,
    pub duration_ms_a: i64,
    pub duration_ms_b: i64,
    pub duration_delta_ms: i64,
    pub cost_usd_a: f64,
    pub cost_usd_b: f64,
    pub cost_delta_usd: f64,
    pub changed_nodes_count: usize,
    pub same_nodes_count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunCompareNode {
    pub node_id: String,
    pub node_kind: String,
    pub label: String,
    pub status_a: Option<String>,
    pub status_b: Option<String>,
    pub duration_delta_ms: i64,
    pub cost_delta_usd: f64,
    pub output_a: Value,
    pub output_b: Value,
    pub diff_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_snippet: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RunCompareReport {
    pub run_a: i64,
    pub run_b: i64,
    pub workflow_id_a: String,
    pub workflow_id_b: String,
    pub summary: RunCompareSummary,
    pub nodes: Vec<RunCompareNode>,
}

fn compact_json(value: &Value) -> String {
    let encoded = serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".into());
    encoded.chars().take(MAX_OUTPUT_CHARS).collect()
}

fn unified_snippet(left: &str, right: &str) -> String {
    let left_lines: Vec<&str> = left.lines().collect();
    let right_lines: Vec<&str> = right.lines().collect();
    let mut out = String::from("--- run_a\n+++ run_b\n");
    let max = left_lines.len().max(right_lines.len());
    let mut written = 0;
    for index in 0..max {
        if written >= MAX_DIFF_LINES {
            out.push_str("...\n");
            break;
        }
        match (left_lines.get(index), right_lines.get(index)) {
            (Some(a), Some(b)) if a == b => {
                out.push(' ');
                out.push_str(a);
                out.push('\n');
                written += 1;
            }
            (Some(a), Some(b)) => {
                out.push('-');
                out.push_str(a);
                out.push('\n');
                out.push('+');
                out.push_str(b);
                out.push('\n');
                written += 2;
            }
            (Some(a), None) => {
                out.push('-');
                out.push_str(a);
                out.push('\n');
                written += 1;
            }
            (None, Some(b)) => {
                out.push('+');
                out.push_str(b);
                out.push('\n');
                written += 1;
            }
            (None, None) => {}
        }
    }
    out
}

fn run_cost(store: &SqliteStore, run_id: i64) -> f64 {
    store
        .connection
        .query_row(
            "SELECT COALESCE(estimated_cost_usd, 0) FROM runs WHERE id=?1",
            [run_id],
            |row| row.get::<_, f64>(0),
        )
        .unwrap_or(0.0)
}

fn node_cost(store: &SqliteStore, run_id: i64, node_id: &str) -> f64 {
    store
        .connection
        .query_row(
            "SELECT COALESCE(estimated_cost_usd, 0) FROM workflow_node_telemetry WHERE run_id=?1 AND node_id=?2",
            rusqlite::params![run_id, node_id],
            |row| row.get::<_, f64>(0),
        )
        .unwrap_or(0.0)
}

impl SqliteStore {
    pub fn compare_runs(&self, run_a: i64, run_b: i64) -> Result<RunCompareReport> {
        if run_a <= 0 || run_b <= 0 {
            return Err(Error::Invalid(
                "run_a and run_b must be positive ids".into(),
            ));
        }
        let view_a = ExecutionQueue::run(self, run_a)?;
        let view_b = ExecutionQueue::run(self, run_b)?;
        let timeline_a = self.run_timeline(run_a)?;
        let timeline_b = self.run_timeline(run_b)?;
        let duration_a = view_a
            .finished_ms
            .unwrap_or(view_a.created_ms)
            .saturating_sub(view_a.created_ms);
        let duration_b = view_b
            .finished_ms
            .unwrap_or(view_b.created_ms)
            .saturating_sub(view_b.created_ms);
        let cost_a = run_cost(self, run_a);
        let cost_b = run_cost(self, run_b);

        let mut steps_a = BTreeMap::new();
        for step in &timeline_a.steps {
            steps_a.insert(step.node_id.clone(), step);
        }
        let mut steps_b = BTreeMap::new();
        for step in &timeline_b.steps {
            steps_b.insert(step.node_id.clone(), step);
        }
        let mut ids = BTreeSet::new();
        ids.extend(steps_a.keys().cloned());
        ids.extend(steps_b.keys().cloned());

        let mut nodes = Vec::new();
        let mut changed = 0;
        let mut same = 0;
        for node_id in ids {
            let left = steps_a.get(&node_id).copied();
            let right = steps_b.get(&node_id).copied();
            let output_a = left
                .map(|step| step.output_preview.clone())
                .unwrap_or(Value::Null);
            let output_b = right
                .map(|step| step.output_preview.clone())
                .unwrap_or(Value::Null);
            let status_a = left.map(|step| step.status.clone());
            let status_b = right.map(|step| step.status.clone());
            let diff_status = match (left, right) {
                (Some(_), None) => "only_a",
                (None, Some(_)) => "only_b",
                (Some(a), Some(b))
                    if a.status == b.status
                        && a.output_preview == b.output_preview
                        && a.node_kind == b.node_kind =>
                {
                    "unchanged"
                }
                _ => "changed",
            };
            if diff_status == "unchanged" {
                same += 1;
            } else {
                changed += 1;
            }
            let snippet = if output_a != output_b {
                Some(unified_snippet(
                    &compact_json(&output_a),
                    &compact_json(&output_b),
                ))
            } else {
                None
            };
            let duration_a_node = left.map(|step| step.duration_ms).unwrap_or(0);
            let duration_b_node = right.map(|step| step.duration_ms).unwrap_or(0);
            nodes.push(RunCompareNode {
                node_id: node_id.clone(),
                node_kind: left
                    .or(right)
                    .map(|step| step.node_kind.clone())
                    .unwrap_or_else(|| "unknown".into()),
                label: node_id.clone(),
                status_a,
                status_b,
                duration_delta_ms: duration_b_node.saturating_sub(duration_a_node),
                cost_delta_usd: node_cost(self, run_b, &node_id) - node_cost(self, run_a, &node_id),
                output_a,
                output_b,
                diff_status: diff_status.into(),
                diff_snippet: snippet,
            });
        }

        Ok(RunCompareReport {
            run_a,
            run_b,
            workflow_id_a: view_a.workflow_id,
            workflow_id_b: view_b.workflow_id,
            summary: RunCompareSummary {
                status_a: view_a.state,
                status_b: view_b.state,
                duration_ms_a: duration_a,
                duration_ms_b: duration_b,
                duration_delta_ms: duration_b.saturating_sub(duration_a),
                cost_usd_a: cost_a,
                cost_usd_b: cost_b,
                cost_delta_usd: cost_b - cost_a,
                changed_nodes_count: changed,
                same_nodes_count: same,
            },
            nodes,
        })
    }
}
