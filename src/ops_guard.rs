//! Operational protection shared by every subsystem: the resource limits a
//! deployment may tune, and counters of what the guards refused or dropped.
//!
//! This module decides nothing by itself. It gives the guards one place to
//! read their limits from and one place to report to, so `/api/system/health`
//! can show whether protection is doing work. Checks stay deterministic code
//! at the point of use: leases and epochs in the queue, roles in the route
//! policy, budgets in the cost tracker, bounded queues in the token streams.
use serde_json::{Value, json};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// Resource limits, each read once from the environment at start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Events a worker process may hold while waiting to hand model text to the server.
    pub stream_queue_events: usize,
    /// Bytes of model text those events may hold.
    pub stream_queue_bytes: usize,
    /// Rows one relay write may carry.
    pub stream_batch_rows: usize,
    /// How long relayed text of a finished run stays in the store.
    pub stream_retain_ms: i64,
    /// How long relayed text of a run that never finished may stay.
    pub stream_open_retain_ms: i64,
    /// Bytes of relayed text the store may hold in total.
    pub stream_relay_bytes: usize,
    /// Runs whose live text the server keeps in memory at once.
    pub stream_runs: usize,
    /// Bytes of live text the server keeps in memory in total.
    pub stream_bytes: usize,
    /// How long an unwatched, silent run's live text is kept in memory.
    pub stream_idle_ms: i64,
    /// How often the janitor runs, whether or not anything else is happening.
    pub janitor_interval_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            stream_queue_events: 2_048,
            stream_queue_bytes: 1024 * 1024,
            stream_batch_rows: 256,
            stream_retain_ms: 120_000,
            stream_open_retain_ms: 3_600_000,
            stream_relay_bytes: 16 * 1024 * 1024,
            stream_runs: 512,
            stream_bytes: 8 * 1024 * 1024,
            stream_idle_ms: 600_000,
            janitor_interval_ms: 30_000,
        }
    }
}

/// `(variable, lowest, highest)` for every tunable limit.
pub const VARIABLES: &[(&str, u64, u64)] = &[
    ("REDDINGTON_STREAM_QUEUE_EVENTS", 16, 65_536),
    ("REDDINGTON_STREAM_QUEUE_BYTES", 4_096, 64 * 1024 * 1024),
    ("REDDINGTON_STREAM_BATCH_ROWS", 1, 4_096),
    ("REDDINGTON_STREAM_RETAIN_SECS", 1, 86_400),
    ("REDDINGTON_STREAM_OPEN_RETAIN_SECS", 60, 7 * 86_400),
    ("REDDINGTON_STREAM_RELAY_BYTES", 65_536, 1024 * 1024 * 1024),
    ("REDDINGTON_STREAM_RUNS", 8, 65_536),
    ("REDDINGTON_STREAM_BYTES", 65_536, 1024 * 1024 * 1024),
    ("REDDINGTON_STREAM_IDLE_SECS", 5, 86_400),
    ("REDDINGTON_JANITOR_SECS", 1, 3_600),
];

impl Limits {
    /// Reads the limits through `read`, refusing a value that is not a whole
    /// number inside its range: a typo must not silently remove a limit.
    pub fn from_lookup(read: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let mut limits = Self::default();
        for (name, lowest, highest) in VARIABLES {
            let Some(raw) = read(name) else { continue };
            let value: u64 = raw
                .trim()
                .parse()
                .ok()
                .filter(|value| (*lowest..=*highest).contains(value))
                .ok_or_else(|| {
                    format!("{name} must be a whole number from {lowest} to {highest}")
                })?;
            match *name {
                "REDDINGTON_STREAM_QUEUE_EVENTS" => limits.stream_queue_events = value as usize,
                "REDDINGTON_STREAM_QUEUE_BYTES" => limits.stream_queue_bytes = value as usize,
                "REDDINGTON_STREAM_BATCH_ROWS" => limits.stream_batch_rows = value as usize,
                "REDDINGTON_STREAM_RETAIN_SECS" => limits.stream_retain_ms = value as i64 * 1_000,
                "REDDINGTON_STREAM_OPEN_RETAIN_SECS" => {
                    limits.stream_open_retain_ms = value as i64 * 1_000;
                }
                "REDDINGTON_STREAM_RELAY_BYTES" => limits.stream_relay_bytes = value as usize,
                "REDDINGTON_STREAM_RUNS" => limits.stream_runs = value as usize,
                "REDDINGTON_STREAM_BYTES" => limits.stream_bytes = value as usize,
                "REDDINGTON_STREAM_IDLE_SECS" => limits.stream_idle_ms = value as i64 * 1_000,
                "REDDINGTON_JANITOR_SECS" => limits.janitor_interval_ms = value * 1_000,
                _ => unreachable!("every variable is handled"),
            }
        }
        // Text of a run that never ended is never dropped sooner than text of one that did.
        limits.stream_open_retain_ms = limits.stream_open_retain_ms.max(limits.stream_retain_ms);
        Ok(limits)
    }
}

static LIMITS: OnceLock<Limits> = OnceLock::new();

/// Reads the limits from the environment. Call once at start; a bad value stops the start.
pub fn configure() -> Result<&'static Limits, String> {
    let limits = Limits::from_lookup(|name| std::env::var(name).ok())?;
    Ok(LIMITS.get_or_init(|| limits))
}

/// The limits in force: those `configure` read, or the defaults.
pub fn limits() -> &'static Limits {
    LIMITS.get_or_init(Limits::default)
}

/// What the guards count. Each is a running total since the process started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// Relayed text refused because its attempt no longer holds the step.
    StaleRelayRefused,
    /// Live text dropped from memory because it came from an older attempt.
    StaleStreamDropped,
    /// Bytes of live preview dropped because a queue or the relay store was full.
    PreviewBytesDropped,
    /// Relay writes that failed after their retries.
    RelayWriteFailures,
    /// Relayed rows the janitor deleted.
    RelayRowsPurged,
    /// Runs whose live text was evicted from memory by a limit or by idleness.
    StreamRunsEvicted,
    /// Times a slow stream reader missed events and was told so.
    StreamReadersLagged,
    /// Streams ended because their session was revoked.
    StreamsRevoked,
    /// Expired cache entries the janitor deleted.
    CacheRowsPurged,
    /// Janitor passes completed.
    JanitorPasses,
}

const COUNTERS: usize = 10;
static COUNTS: [AtomicU64; COUNTERS] = [const { AtomicU64::new(0) }; COUNTERS];
const NAMES: [&str; COUNTERS] = [
    "stale_relay_refused",
    "stale_stream_dropped",
    "preview_bytes_dropped",
    "relay_write_failures",
    "relay_rows_purged",
    "stream_runs_evicted",
    "stream_readers_lagged",
    "streams_revoked",
    "cache_rows_purged",
    "janitor_passes",
];

pub fn count(counter: Counter, amount: u64) {
    COUNTS[counter as usize].fetch_add(amount, Ordering::Relaxed);
}

pub fn counted(counter: Counter) -> u64 {
    COUNTS[counter as usize].load(Ordering::Relaxed)
}

/// Limits and counters for `/api/system/health`. Numbers only: no content, ids or names.
pub fn snapshot() -> Value {
    let limits = limits();
    let counters: serde_json::Map<String, Value> = NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| {
            (
                (*name).to_owned(),
                json!(COUNTS[index].load(Ordering::Relaxed)),
            )
        })
        .collect();
    json!({
        "limits": {
            "stream_queue_events": limits.stream_queue_events,
            "stream_queue_bytes": limits.stream_queue_bytes,
            "stream_batch_rows": limits.stream_batch_rows,
            "stream_retain_secs": limits.stream_retain_ms / 1_000,
            "stream_open_retain_secs": limits.stream_open_retain_ms / 1_000,
            "stream_relay_bytes": limits.stream_relay_bytes,
            "stream_runs": limits.stream_runs,
            "stream_bytes": limits.stream_bytes,
            "stream_idle_secs": limits.stream_idle_ms / 1_000,
            "janitor_secs": limits.janitor_interval_ms / 1_000,
        },
        "counters": counters,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_default_and_accept_values_inside_their_range() {
        assert_eq!(Limits::from_lookup(|_| None).unwrap(), Limits::default());
        let limits = Limits::from_lookup(|name| match name {
            "REDDINGTON_STREAM_QUEUE_EVENTS" => Some("64".into()),
            "REDDINGTON_STREAM_RETAIN_SECS" => Some(" 5 ".into()),
            "REDDINGTON_JANITOR_SECS" => Some("1".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(limits.stream_queue_events, 64);
        assert_eq!(limits.stream_retain_ms, 5_000);
        assert_eq!(limits.janitor_interval_ms, 1_000);
    }

    #[test]
    fn a_value_outside_its_range_is_refused_not_ignored() {
        for (name, value) in [
            ("REDDINGTON_STREAM_QUEUE_EVENTS", "0"),
            ("REDDINGTON_STREAM_QUEUE_BYTES", "unlimited"),
            ("REDDINGTON_STREAM_RETAIN_SECS", "-1"),
            ("REDDINGTON_STREAM_RUNS", "99999999"),
            ("REDDINGTON_JANITOR_SECS", ""),
        ] {
            let error =
                Limits::from_lookup(|asked| (asked == name).then(|| value.to_owned())).unwrap_err();
            assert!(error.starts_with(name), "{error}");
        }
    }

    #[test]
    fn unfinished_runs_keep_their_text_at_least_as_long_as_finished_ones() {
        let limits = Limits::from_lookup(|name| match name {
            "REDDINGTON_STREAM_RETAIN_SECS" => Some("7200".into()),
            "REDDINGTON_STREAM_OPEN_RETAIN_SECS" => Some("60".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(limits.stream_open_retain_ms, 7_200_000);
    }

    #[test]
    fn every_variable_and_counter_has_a_name_in_the_snapshot() {
        assert_eq!(VARIABLES.len(), 10);
        assert_eq!(NAMES.len(), COUNTERS);
        count(Counter::JanitorPasses, 2);
        let snapshot = snapshot();
        assert_eq!(
            snapshot["limits"].as_object().unwrap().len(),
            VARIABLES.len()
        );
        assert_eq!(snapshot["counters"].as_object().unwrap().len(), COUNTERS);
        assert!(snapshot["counters"]["janitor_passes"].as_u64().unwrap() >= 2);
        assert_eq!(
            counted(Counter::JanitorPasses),
            snapshot["counters"]["janitor_passes"]
        );
    }
}
