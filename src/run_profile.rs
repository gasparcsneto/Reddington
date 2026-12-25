//! Structured execution profiles for the canvas latency and cost heatmap.
use crate::model::Result;
use crate::ports::ExecutionQueue;
use crate::run_timeline::RunTimeline;
use crate::sqlite::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProfileNode {
    pub node_id: String,
    pub node_kind: String,
    pub label: String,
    pub status: String,
    pub duration_ms: i64,
    pub duration_pct: f64,
    pub cost_usd: f64,
    pub cost_pct: f64,
    pub heat: String,
    pub cache_status: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunProfile {
    pub run_id: i64,
    pub total_duration_ms: i64,
    pub total_cost_usd: f64,
    pub total_tokens: u64,
    pub node_count: u32,
    pub cache_hits: u32,
    pub cache_misses: u32,
    pub nodes: Vec<ProfileNode>,
    pub top_bottlenecks: Vec<ProfileNode>,
}

fn round_pct(part: f64, total: f64) -> f64 {
    if total <= 0.0 {
        0.0
    } else {
        ((part / total) * 10_000.0).round() / 100.0
    }
}

fn heat_for(status: &str, duration_pct: f64, cache_status: Option<&str>) -> String {
    if matches!(status, "error" | "failed" | "dead_letter") {
        return "bottleneck".into();
    }
    if cache_status == Some("hit") || duration_pct < 15.0 {
        return "fast".into();
    }
    if duration_pct >= 40.0 {
        "bottleneck".into()
    } else {
        "moderate".into()
    }
}

fn cache_status_of(kind: &str, output: Option<&Value>) -> Option<String> {
    if kind != "cache" {
        return None;
    }
    let status = output
        .and_then(|value| value.get("status"))
        .and_then(Value::as_str)?;
    match status {
        "hit" | "miss" => Some(status.into()),
        _ => None,
    }
}

fn node_label(kind: &str, node_id: &str) -> String {
    match kind {
        "cache" => format!("Cache · {node_id}"),
        "web_extract" => format!("Web extract · {node_id}"),
        "data_table" => format!("Data table · {node_id}"),
        "router" => format!("Router · {node_id}"),
        "notify" => format!("Notify · {node_id}"),
        "llm" => format!("LLM · {node_id}"),
        "agent" => format!("Agent · {node_id}"),
        other => format!("{other} · {node_id}"),
    }
}

impl SqliteStore {
    pub fn run_profile(&self, run_id: i64) -> Result<RunProfile> {
        let view = ExecutionQueue::run(self, run_id)?;
        let timeline: RunTimeline = self.run_timeline(run_id)?;
        let total_duration_ms = view
            .finished_ms
            .map(|finished| finished.saturating_sub(view.created_ms).max(0))
            .unwrap_or_else(|| {
                timeline
                    .steps
                    .iter()
                    .map(|step| step.duration_ms.max(0))
                    .sum()
            });
        let duration_basis = {
            let summed: i64 = timeline
                .steps
                .iter()
                .map(|step| step.duration_ms.max(0))
                .sum();
            if summed > 0 {
                summed
            } else {
                total_duration_ms.max(1)
            }
        };
        let (prompt_tokens, completion_tokens, run_cost) = self
            .connection
            .query_row(
                "SELECT COALESCE(prompt_tokens,0), COALESCE(completion_tokens,0), COALESCE(estimated_cost_usd,0)
                 FROM runs WHERE id=?1",
                [run_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0).unwrap_or(0).max(0) as u64,
                        row.get::<_, i64>(1).unwrap_or(0).max(0) as u64,
                        row.get::<_, f64>(2).unwrap_or(0.0),
                    ))
                },
            )
            .unwrap_or((0, 0, 0.0));
        let mut nodes = Vec::new();
        let mut cache_hits = 0;
        let mut cache_misses = 0;
        let mut summed_cost = 0.0;
        for step in &timeline.steps {
            let output = view
                .steps
                .iter()
                .find(|item| item.node_id == step.node_id)
                .and_then(|item| item.output.as_ref())
                .map(|payload| Value::Object(payload.clone()));
            let cache_status = cache_status_of(&step.node_kind, output.as_ref());
            if cache_status.as_deref() == Some("hit") {
                cache_hits += 1;
            } else if cache_status.as_deref() == Some("miss") {
                cache_misses += 1;
            }
            let cost_usd = if cache_status.as_deref() == Some("hit") {
                0.0
            } else {
                step.estimated_cost_usd.unwrap_or(0.0)
            };
            summed_cost += cost_usd;
            nodes.push(ProfileNode {
                node_id: step.node_id.clone(),
                node_kind: step.node_kind.clone(),
                label: node_label(&step.node_kind, &step.node_id),
                status: step.status.clone(),
                duration_ms: step.duration_ms.max(0),
                duration_pct: 0.0,
                cost_usd,
                cost_pct: 0.0,
                heat: "fast".into(),
                cache_status,
            });
        }
        let total_cost_usd = if run_cost > 0.0 {
            run_cost
        } else {
            summed_cost
        };
        for node in &mut nodes {
            node.duration_pct = round_pct(node.duration_ms as f64, duration_basis as f64);
            node.cost_pct = round_pct(node.cost_usd, total_cost_usd);
            node.heat = heat_for(
                &node.status,
                node.duration_pct,
                node.cache_status.as_deref(),
            );
        }
        let mut ranked = nodes.clone();
        ranked.sort_by(|left, right| {
            right
                .duration_ms
                .cmp(&left.duration_ms)
                .then_with(|| left.node_id.cmp(&right.node_id))
        });
        let top_bottlenecks = ranked.into_iter().take(3).collect();
        Ok(RunProfile {
            run_id,
            total_duration_ms,
            total_cost_usd,
            total_tokens: prompt_tokens.saturating_add(completion_tokens),
            node_count: nodes.len() as u32,
            cache_hits,
            cache_misses,
            nodes,
            top_bottlenecks,
        })
    }
}
