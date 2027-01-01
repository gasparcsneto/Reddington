//! Numbers about this instance in the Prometheus text format.
//!
//! What is here is what the System Health page already shows as numbers a
//! monitoring system can read on its timer, plus counts of runs by state
//! and the totals of the model spend ledger.
//!
//! - No label carries a name a user chose (a workflow, a workspace, a
//!   provider), so the number of series does not grow with use.
//! - Nothing here is content: no input, output, prompt, address or name of
//!   an environment variable.
//! - Every query is a count or a sum over an index or a narrow table; none
//!   reads what runs carried.
use crate::model::Result;
use crate::sqlite::SqliteStore;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// The content type of the text format, version 0.0.4.
pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A value that goes up and down.
    Gauge,
    /// A value that only goes up, until the process or the database starts anew.
    Counter,
}

/// A page of metrics being written. A family is declared once, with its
/// help and type, before its samples.
#[derive(Debug, Default)]
pub struct Page {
    text: String,
    families: BTreeSet<&'static str>,
    family: &'static str,
}

fn valid_name(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first == '_')
        && letters
            .all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

fn escaped(text: &str, quotes: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '"' if quotes => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

impl Page {
    /// Starts a family. Names are constants of this crate; one that is not
    /// a metric name, or is declared twice, is a mistake in the code.
    pub fn family(&mut self, name: &'static str, kind: Kind, help: &str) -> &mut Self {
        assert!(valid_name(name), "not a metric name: {name}");
        assert!(self.families.insert(name), "declared twice: {name}");
        self.family = name;
        let kind = match kind {
            Kind::Gauge => "gauge",
            Kind::Counter => "counter",
        };
        let _ = writeln!(self.text, "# HELP {name} {}", escaped(help, false));
        let _ = writeln!(self.text, "# TYPE {name} {kind}");
        self
    }

    /// One sample of the family started last. Label names are constants;
    /// label values are escaped.
    pub fn sample(&mut self, labels: &[(&str, &str)], value: f64) -> &mut Self {
        assert!(!self.family.is_empty(), "a sample before any family");
        self.text.push_str(self.family);
        if !labels.is_empty() {
            self.text.push('{');
            for (index, (name, text)) in labels.iter().enumerate() {
                assert!(valid_name(name), "not a label name: {name}");
                if index > 0 {
                    self.text.push(',');
                }
                let _ = write!(self.text, "{name}=\"{}\"", escaped(text, true));
            }
            self.text.push('}');
        }
        // A number that is not one (never expected here) is written as zero
        // rather than as a line a reader would refuse.
        let value = if value.is_finite() { value } else { 0.0 };
        let _ = writeln!(self.text, " {value}");
        self
    }

    /// A family with one sample and no labels.
    pub fn single(&mut self, name: &'static str, kind: Kind, help: &str, value: f64) -> &mut Self {
        self.family(name, kind, help).sample(&[], value)
    }

    pub fn finish(self) -> String {
        self.text
    }
}

static STARTED: OnceLock<f64> = OnceLock::new();

/// Notes when this process started. Called once at start; a page asked for
/// before that notes the time of the first page instead.
pub fn mark_start() -> f64 {
    *STARTED.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs_f64().floor())
            .unwrap_or(0.0)
    })
}

fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

/// What the database and this process know, as one page.
pub fn collect(store: &SqliteStore, now: i64) -> Result<Page> {
    let mut page = Page::default();
    let schema = crate::model::MAX_SCHEMA.to_string();
    page.family(
        "reddington_info",
        Kind::Gauge,
        "Build of this instance; the value is always 1.",
    )
    .sample(
        &[
            ("version", env!("CARGO_PKG_VERSION")),
            ("workflow_schema", &schema),
        ],
        1.0,
    );
    page.single(
        "reddington_process_start_time_seconds",
        Kind::Gauge,
        "When this process started, in seconds since 1970.",
        mark_start(),
    );
    let usage = crate::process_usage::snapshot();
    if let Some(bytes) = usage.resident_memory_bytes {
        page.single(
            "reddington_process_resident_memory_bytes",
            Kind::Gauge,
            "Memory this process holds in RAM.",
            bytes as f64,
        );
    }
    if let Some(micros) = usage.cpu_total_micros {
        page.single(
            "reddington_process_cpu_seconds_total",
            Kind::Counter,
            "CPU time consumed by this process, in seconds.",
            micros as f64 / 1_000_000.0,
        );
    }

    // Runs, by state. A state with no run has no line.
    page.family(
        "reddington_runs",
        Kind::Gauge,
        "Runs in the database, by state. Runs are kept, so ended states only grow.",
    );
    let states: Vec<(String, i64)> = store
        .connection
        .prepare("SELECT state, COUNT(*) FROM runs GROUP BY state ORDER BY state")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (state, runs) in &states {
        page.sample(&[("state", state)], *runs as f64);
    }

    let queue = store.queue_health(now)?;
    page.family(
        "reddington_queue_steps",
        Kind::Gauge,
        "Steps in the queue: ready to run, running under a lease, or waiting for a time.",
    );
    for (state, key) in [
        ("ready", "ready_steps"),
        ("running", "leased_steps"),
        ("waiting", "sleeping_steps"),
    ] {
        page.sample(&[("state", state)], number(&queue[key]));
    }
    page.single(
        "reddington_queue_open_runs",
        Kind::Gauge,
        "Runs that have not ended.",
        number(&queue["open_runs"]),
    );
    page.family(
        "reddington_queue_workers",
        Kind::Gauge,
        "Queue workers: configured for this process, alive by heartbeat, and busy with a step.",
    );
    for (state, key) in [
        ("configured", "workers_configured"),
        ("alive", "workers_alive"),
        ("busy", "workers_busy"),
    ] {
        page.sample(&[("state", state)], number(&queue[key]));
    }
    page.single(
        "reddington_queue_peak_concurrency",
        Kind::Gauge,
        "Most steps that ran at the same time, since the database was created.",
        number(&queue["peak_concurrency"]),
    );
    page.single(
        "reddington_queue_claims_total",
        Kind::Counter,
        "Steps taken by a worker, since the database was created.",
        number(&queue["claims"]),
    );
    page.single(
        "reddington_queue_lease_recoveries_total",
        Kind::Counter,
        "Steps taken back from a worker that stopped answering, since the database was created.",
        number(&queue["lease_recoveries"]),
    );

    // The dead-letter queue: every status has a line, so "open" can be watched from zero.
    page.family(
        "reddington_dead_letter_entries",
        Kind::Gauge,
        "Entries in the dead-letter queue, by status.",
    );
    let entries: Vec<(String, i64)> = store
        .connection
        .prepare("SELECT status, COUNT(*) FROM dlq_entries GROUP BY status")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for status in ["open", "replayed", "dismissed"] {
        let count = entries
            .iter()
            .find(|(name, _)| name == status)
            .map_or(0, |(_, count)| *count);
        page.sample(&[("status", status)], count as f64);
    }

    // Model use recorded for workflow runs (the ledger the run ceilings read).
    let (calls, prompt, completion, cost): (i64, i64, i64, f64) = store.connection.query_row(
        "SELECT COALESCE(SUM(calls),0), COALESCE(SUM(prompt_tokens),0),
                COALESCE(SUM(completion_tokens),0), COALESCE(SUM(cost_usd),0.0) FROM run_model_spend",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    page.single(
        "reddington_run_model_calls_total",
        Kind::Counter,
        "Model calls made by workflow runs.",
        calls as f64,
    );
    page.family(
        "reddington_run_model_tokens_total",
        Kind::Counter,
        "Model tokens used by workflow runs, as the providers reported them or as estimated.",
    );
    page.sample(&[("direction", "prompt")], prompt as f64);
    page.sample(&[("direction", "completion")], completion as f64);
    page.single(
        "reddington_run_model_cost_usd_total",
        Kind::Counter,
        "Estimated model cost of workflow runs, in US dollars, at the prices set on the providers.",
        cost,
    );

    // What the guards of this process did since it started.
    let guard = crate::ops_guard::snapshot();
    page.family(
        "reddington_guard_events_total",
        Kind::Counter,
        "What the operational guards of this process refused, dropped or cleaned since it started.",
    );
    if let Some(counters) = guard["counters"].as_object() {
        for (event, count) in counters {
            page.sample(&[("event", event)], number(count));
        }
    }
    let relay = store.run_token_relay_health()?;
    page.single(
        "reddington_stream_relay_rows",
        Kind::Gauge,
        "Rows of live model text waiting in the database for readers in another process.",
        number(&relay["rows"]),
    );
    page.single(
        "reddington_stream_relay_bytes",
        Kind::Gauge,
        "Bytes of live model text waiting in the database for readers in another process.",
        number(&relay["bytes"]),
    );
    page.single(
        "reddington_database_bytes",
        Kind::Gauge,
        "Bytes the database holds on disk: its file and its write-ahead log.",
        crate::studio_system::database_size(store) as f64,
    );
    Ok(page)
}

/// Live text this process holds in memory for canvas and chat readers.
pub fn add_streams(page: &mut Page, stats: &Value) {
    page.family(
        "reddington_streams",
        Kind::Gauge,
        "Live model text held in memory by this process: runs with text, bytes, readers, and streams that can be stopped.",
    );
    for (what, key) in [
        ("runs", "runs"),
        ("bytes", "bytes"),
        ("readers", "readers"),
        ("cancellable", "cancellable_streams"),
    ] {
        page.sample(&[("what", what)], number(&stats[key]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_declares_each_family_once_and_escapes_what_it_is_given() {
        let mut page = Page::default();
        page.family(
            "reddington_things",
            Kind::Gauge,
            "Things.\nOn two lines \\ with a slash.",
        )
        .sample(
            &[
                ("state", "a \"quoted\" one"),
                ("where", "back\\slash\nline"),
            ],
            3.0,
        )
        .sample(&[], 0.5);
        page.single(
            "reddington_events_total",
            Kind::Counter,
            "Events.",
            12_345_678_901.0,
        );
        page.single(
            "reddington_odd",
            Kind::Gauge,
            "Not a number is written as zero.",
            f64::NAN,
        );
        assert_eq!(
            page.finish(),
            "# HELP reddington_things Things.\\nOn two lines \\\\ with a slash.\n\
             # TYPE reddington_things gauge\n\
             reddington_things{state=\"a \\\"quoted\\\" one\",where=\"back\\\\slash\\nline\"} 3\n\
             reddington_things 0.5\n\
             # HELP reddington_events_total Events.\n\
             # TYPE reddington_events_total counter\n\
             reddington_events_total 12345678901\n\
             # HELP reddington_odd Not a number is written as zero.\n\
             # TYPE reddington_odd gauge\n\
             reddington_odd 0\n"
        );
    }

    #[test]
    #[should_panic(expected = "declared twice")]
    fn a_family_cannot_be_declared_twice() {
        let mut page = Page::default();
        page.single("reddington_once", Kind::Gauge, "Once.", 1.0);
        page.single("reddington_once", Kind::Gauge, "Twice.", 2.0);
    }

    #[test]
    fn names_are_checked() {
        for name in ["reddington_runs", "a", "_x9"] {
            assert!(valid_name(name), "{name}");
        }
        for name in [
            "",
            "9lives",
            "Runs",
            "with-dash",
            "with space",
            "label{",
            "é",
        ] {
            assert!(!valid_name(name), "{name}");
        }
    }

    #[test]
    fn the_start_time_is_noted_once() {
        let first = mark_start();
        assert!(first > 1_600_000_000.0);
        assert_eq!(mark_start(), first);
    }
}
