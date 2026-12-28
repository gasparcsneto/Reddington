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
    /// How long, in all, an answer sent as events waits for a caller who is
    /// connected and not reading. After that the stream is over for them.
    pub stream_reader_wait_ms: u64,
    /// How often the janitor runs, whether or not anything else is happening.
    pub janitor_interval_ms: u64,
    /// Days unpinned chat threads are kept after their last activity. `None`: for ever.
    pub retain_chat_days: Option<u64>,
    /// Days traces of what ran are kept. `None`: for ever.
    pub retain_trace_days: Option<u64>,
    /// Days audit events are kept. `None`: for ever.
    pub retain_audit_days: Option<u64>,
    /// Days the input and outputs of a run are kept after it ended. `None`: for ever.
    pub retain_run_days: Option<u64>,
    /// How many ended runs keep their input and outputs: the ones that ended last. `None`: all.
    pub retain_run_count: Option<u64>,
    /// Model tokens any one run may use. `None`: no instance ceiling.
    pub run_max_tokens: Option<u64>,
    /// Estimated model cost any one run may reach, in US cents. `None`: no instance ceiling.
    pub run_max_cost_cents: Option<u64>,
    /// Step executions any one run may make. `None`: no instance ceiling.
    pub run_max_steps: Option<u64>,
    /// Seconds any one run may take. `None`: no instance ceiling.
    pub run_max_seconds: Option<u64>,
    /// Calls to webhooks that take files whose bodies the server holds in
    /// memory at once. One more is told to come back.
    pub webhook_files_at_once: usize,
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
            stream_reader_wait_ms: 30_000,
            janitor_interval_ms: 30_000,
            retain_chat_days: None,
            retain_trace_days: None,
            retain_audit_days: None,
            retain_run_days: None,
            retain_run_count: None,
            run_max_tokens: None,
            run_max_cost_cents: None,
            run_max_steps: None,
            run_max_seconds: None,
            webhook_files_at_once: 4,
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
    ("REDDINGTON_STREAM_READER_WAIT_SECS", 1, 3_600),
    ("REDDINGTON_JANITOR_SECS", 1, 3_600),
    // History keep times. Unset keeps that history for ever, which is the default.
    ("REDDINGTON_RETAIN_CHAT_DAYS", 1, 3_650),
    ("REDDINGTON_RETAIN_TRACE_DAYS", 1, 3_650),
    ("REDDINGTON_RETAIN_AUDIT_DAYS", 1, 3_650),
    ("REDDINGTON_RETAIN_RUN_DAYS", 1, 3_650),
    ("REDDINGTON_RETAIN_RUN_COUNT", 1, 10_000_000),
    // Ceilings for every run. Unset is no instance ceiling, which is the default.
    ("REDDINGTON_RUN_MAX_TOKENS", 1, 10_000_000_000),
    ("REDDINGTON_RUN_MAX_COST_CENTS", 1, 100_000_000),
    ("REDDINGTON_RUN_MAX_STEPS", 1, 100_000),
    ("REDDINGTON_RUN_MAX_SECONDS", 1, 604_800),
    ("REDDINGTON_WEBHOOK_FILES_AT_ONCE", 1, 64),
];

/// Rows of one history table the janitor removes per pass. The rest wait for
/// the next pass, so a first clean-up of a large backlog never holds the store long.
pub const HISTORY_BATCH_ROWS: usize = 2_000;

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
                "REDDINGTON_STREAM_READER_WAIT_SECS" => {
                    limits.stream_reader_wait_ms = value * 1_000;
                }
                "REDDINGTON_JANITOR_SECS" => limits.janitor_interval_ms = value * 1_000,
                "REDDINGTON_RETAIN_CHAT_DAYS" => limits.retain_chat_days = Some(value),
                "REDDINGTON_RETAIN_TRACE_DAYS" => limits.retain_trace_days = Some(value),
                "REDDINGTON_RETAIN_AUDIT_DAYS" => limits.retain_audit_days = Some(value),
                "REDDINGTON_RETAIN_RUN_DAYS" => limits.retain_run_days = Some(value),
                "REDDINGTON_RETAIN_RUN_COUNT" => limits.retain_run_count = Some(value),
                "REDDINGTON_RUN_MAX_TOKENS" => limits.run_max_tokens = Some(value),
                "REDDINGTON_RUN_MAX_COST_CENTS" => limits.run_max_cost_cents = Some(value),
                "REDDINGTON_RUN_MAX_STEPS" => limits.run_max_steps = Some(value),
                "REDDINGTON_RUN_MAX_SECONDS" => limits.run_max_seconds = Some(value),
                "REDDINGTON_WEBHOOK_FILES_AT_ONCE" => limits.webhook_files_at_once = value as usize,
                _ => unreachable!("every variable is handled"),
            }
        }
        // Text of a run that never ended is never dropped sooner than text of one that did.
        limits.stream_open_retain_ms = limits.stream_open_retain_ms.max(limits.stream_retain_ms);
        Ok(limits)
    }
}

impl Limits {
    /// The keep times for history, as the janitor applies them.
    pub fn history_policy(&self) -> crate::history_retention::Policy {
        crate::history_retention::Policy::from_days(
            self.retain_chat_days,
            self.retain_trace_days,
            self.retain_audit_days,
        )
        .with_run_days(self.retain_run_days)
        .with_run_count(self.retain_run_count)
    }

    /// The ceilings every run is under, whatever its workflow sets.
    pub fn run_limits(&self) -> crate::run_limits::RunLimits {
        crate::run_limits::RunLimits {
            max_tokens: self.run_max_tokens,
            max_cost_usd: self.run_max_cost_cents.map(|cents| cents as f64 / 100.0),
            max_steps: self.run_max_steps.map(|steps| steps as u32),
            max_seconds: self.run_max_seconds.map(|seconds| seconds as u32),
        }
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
    /// History rows removed because they were past their keep time.
    HistoryRowsPurged,
    /// Janitor passes in which a clean-up step failed and was left for the next pass.
    JanitorFailures,
    /// Model calls refused because their run was at a ceiling.
    ModelCallsRefused,
    /// Runs stopped because they reached a ceiling.
    RunsStoppedByLimit,
    /// Run-time watchdog passes/checks that could not be completed.
    RunTimeWatchFailures,
    /// Answers sent as events that were ended because their caller stayed
    /// connected and did not read them.
    StreamsStalled,
}

const COUNTERS: usize = 16;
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
    "history_rows_purged",
    "janitor_failures",
    "model_calls_refused",
    "runs_stopped_by_limit",
    "run_time_watch_failures",
    "streams_stalled",
];

pub fn count(counter: Counter, amount: u64) {
    COUNTS[counter as usize].fetch_add(amount, Ordering::Relaxed);
}

pub fn counted(counter: Counter) -> u64 {
    COUNTS[counter as usize].load(Ordering::Relaxed)
}

// Only the latest completed sweep in this process is represented here; the
// cumulative counter above records transient and persistent failures.
static RUN_TIME_WATCH_UNRESOLVED: AtomicU64 = AtomicU64::new(0);

pub fn record_run_time_sweep(failures: u64) {
    RUN_TIME_WATCH_UNRESOLVED.store(failures, Ordering::Relaxed);
    if failures != 0 {
        count(Counter::RunTimeWatchFailures, failures);
    }
}

pub fn run_time_watch_unresolved() -> u64 {
    RUN_TIME_WATCH_UNRESOLVED.load(Ordering::Relaxed)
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
            "stream_reader_wait_secs": limits.stream_reader_wait_ms / 1_000,
            "janitor_secs": limits.janitor_interval_ms / 1_000,
            "webhook_files_at_once": limits.webhook_files_at_once,
        },
        // Days each kind of history is kept; `null` means it is kept for ever.
        "retention": limits.history_policy().days(),
        // Ceilings every run is under; `null` means the instance sets none.
        "run_limits": {
            "max_tokens": limits.run_max_tokens,
            "max_cost_cents": limits.run_max_cost_cents,
            "max_steps": limits.run_max_steps,
            "max_seconds": limits.run_max_seconds,
        },
        "counters": counters,
        "run_time_watch_unresolved": run_time_watch_unresolved(),
    })
}

/// The warning to print when the server listens beyond this machine with
/// sign-in off. That only happens in a container, where the address has to be
/// the wildcard for the port to be published at all. Without sign-in the
/// Studio obeys every request that names `localhost` as its host, and anyone
/// who can reach the port can write that name: what keeps others out is
/// publishing the port on 127.0.0.1, as `docker-compose.yml` does.
pub fn open_without_sign_in(
    address: std::net::SocketAddr,
    signed_in: bool,
) -> Option<&'static str> {
    (!signed_in && !address.ip().is_loopback()).then_some(
        "listening on every interface without sign-in: anyone who can reach this port controls the Studio. Publish it on 127.0.0.1 only (as docker-compose.yml does) or set REDDINGTON_AUTH_FILE",
    )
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
            "REDDINGTON_STREAM_READER_WAIT_SECS" => Some("5".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(Limits::default().stream_reader_wait_ms, 30_000);
        assert_eq!(limits.stream_reader_wait_ms, 5_000);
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
            ("REDDINGTON_STREAM_READER_WAIT_SECS", "0"),
            ("REDDINGTON_STREAM_READER_WAIT_SECS", "3601"),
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
    fn history_is_kept_for_ever_unless_a_keep_time_is_set() {
        let limits = Limits::from_lookup(|_| None).unwrap();
        assert!(limits.history_policy().is_off());
        let limits = Limits::from_lookup(|name| match name {
            "REDDINGTON_RETAIN_CHAT_DAYS" => Some("30".into()),
            "REDDINGTON_RETAIN_AUDIT_DAYS" => Some("365".into()),
            _ => None,
        })
        .unwrap();
        let policy = limits.history_policy();
        assert_eq!(policy.chat_ms, Some(30 * 86_400_000));
        assert_eq!(policy.trace_ms, None);
        assert_eq!(policy.audit_ms, Some(365 * 86_400_000));
        assert_eq!(policy.run_ms, None);
        assert_eq!(
            policy.days(),
            json!({"chat_days": 30, "trace_days": null, "audit_days": 365, "run_days": null, "run_count": null})
        );
        // The keep time of run data is one more of them, off like the rest.
        let limits =
            Limits::from_lookup(|name| (name == "REDDINGTON_RETAIN_RUN_DAYS").then(|| "14".into()))
                .unwrap();
        let policy = limits.history_policy();
        assert!(!policy.is_off());
        assert_eq!(policy.run_ms, Some(14 * 86_400_000));
        assert_eq!(policy.days()["run_days"], json!(14));
        assert_eq!(policy.run_count, None);
        // So is the number of runs that keep theirs.
        let counted = Limits::from_lookup(|name| {
            (name == "REDDINGTON_RETAIN_RUN_COUNT").then(|| "500".into())
        })
        .unwrap()
        .history_policy();
        assert!(!counted.is_off());
        assert_eq!((counted.run_ms, counted.run_count), (None, Some(500)));
        assert_eq!(counted.days()["run_count"], json!(500));
        for refused in ["0", "10000001", "many", "-1", "1.5"] {
            let error = Limits::from_lookup(|name| {
                (name == "REDDINGTON_RETAIN_RUN_COUNT").then(|| refused.into())
            })
            .unwrap_err();
            assert!(error.contains("REDDINGTON_RETAIN_RUN_COUNT"), "{error}");
        }
        assert_eq!(
            (policy.chat_ms, policy.trace_ms, policy.audit_ms),
            (None, None, None)
        );
        for bad in ["0", "3651", "ever", ""] {
            assert!(
                Limits::from_lookup(
                    |name| (name == "REDDINGTON_RETAIN_TRACE_DAYS").then(|| bad.to_owned())
                )
                .is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn instance_ceilings_are_off_by_default_and_within_the_workflow_ranges() {
        assert!(Limits::default().run_limits().is_empty());
        let highest = |name: &str| VARIABLES.iter().find(|row| row.0 == name).unwrap().2;
        assert_eq!(
            highest("REDDINGTON_RUN_MAX_TOKENS"),
            crate::run_limits::MAX_TOKENS
        );
        assert_eq!(
            highest("REDDINGTON_RUN_MAX_STEPS"),
            u64::from(crate::run_limits::MAX_STEPS)
        );
        assert_eq!(
            highest("REDDINGTON_RUN_MAX_SECONDS"),
            u64::from(crate::run_limits::MAX_SECONDS)
        );
        assert_eq!(
            highest("REDDINGTON_RUN_MAX_COST_CENTS") as f64 / 100.0,
            crate::run_limits::MAX_COST_USD
        );
        let limits = Limits::from_lookup(|name| match name {
            "REDDINGTON_RUN_MAX_TOKENS" => Some("5000".into()),
            "REDDINGTON_RUN_MAX_COST_CENTS" => Some("250".into()),
            "REDDINGTON_RUN_MAX_STEPS" => Some("40".into()),
            "REDDINGTON_RUN_MAX_SECONDS" => Some("90".into()),
            _ => None,
        })
        .unwrap()
        .run_limits();
        assert_eq!(
            (limits.max_tokens, limits.max_cost_usd, limits.max_steps),
            (Some(5_000), Some(2.5), Some(40))
        );
        assert_eq!(limits.max_seconds, Some(90));
        for bad in ["0", "-1", "1.5", "many"] {
            assert!(
                Limits::from_lookup(
                    |name| (name == "REDDINGTON_RUN_MAX_STEPS").then(|| bad.to_owned())
                )
                .is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn every_variable_and_counter_has_a_name_in_the_snapshot() {
        assert_eq!(VARIABLES.len(), 21);
        assert_eq!(NAMES.len(), COUNTERS);
        count(Counter::JanitorPasses, 2);
        let snapshot = snapshot();
        // Every variable shows in the snapshot: resource limits (the calls
        // with files read at once among them), the four keep times and the
        // keep count, then the run ceilings.
        assert_eq!(
            snapshot["limits"].as_object().unwrap().len()
                + snapshot["retention"].as_object().unwrap().len()
                + snapshot["run_limits"].as_object().unwrap().len(),
            VARIABLES.len()
        );
        assert_eq!(snapshot["counters"].as_object().unwrap().len(), COUNTERS);
        assert!(snapshot["counters"]["janitor_passes"].as_u64().unwrap() >= 2);
        assert_eq!(
            counted(Counter::JanitorPasses),
            snapshot["counters"]["janitor_passes"]
        );
    }

    #[test]
    fn an_open_address_without_sign_in_is_warned_about() {
        let local: std::net::SocketAddr = "127.0.0.1:3217".parse().unwrap();
        let local6: std::net::SocketAddr = "[::1]:3217".parse().unwrap();
        let open: std::net::SocketAddr = "0.0.0.0:3217".parse().unwrap();
        assert!(open_without_sign_in(local, false).is_none());
        assert!(open_without_sign_in(local6, false).is_none());
        assert!(open_without_sign_in(open, true).is_none());
        assert!(open_without_sign_in(open, false).is_some());
    }
}
