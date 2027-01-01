//! CPU time and resident memory of the current server process.

use serde::Serialize;
use std::sync::OnceLock;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ProcessUsage {
    /// Whether this build has a platform collector.
    pub supported: bool,
    /// Monotonic time since the first local sample, usable only for deltas.
    pub sampled_monotonic_micros: u64,
    /// Cumulative user and kernel CPU time of all threads of this process.
    pub cpu_total_micros: Option<u64>,
    /// Approximate current resident memory of this process.
    pub resident_memory_bytes: Option<u64>,
}

/// Sample the server process itself. Workers in other processes are separate.
/// A failed reading is absent, even when the platform is supported.
pub fn snapshot() -> ProcessUsage {
    static FIRST_SAMPLE: OnceLock<Instant> = OnceLock::new();

    let epoch = FIRST_SAMPLE.get_or_init(Instant::now);
    let cpu_total_micros = cpu_time();
    let sampled_monotonic_micros = u64::try_from(epoch.elapsed().as_micros()).unwrap_or(u64::MAX);
    ProcessUsage {
        supported: cfg!(target_os = "linux"),
        sampled_monotonic_micros,
        cpu_total_micros,
        resident_memory_bytes: resident_memory(),
    }
}

#[cfg(target_os = "linux")]
fn cpu_time() -> Option<u64> {
    let mut reading = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: the pointer is valid for a timespec write, and the value is
    // read only after clock_gettime has reported success.
    let reading = unsafe {
        if libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, reading.as_mut_ptr()) != 0 {
            return None;
        }
        reading.assume_init()
    };
    cpu_micros(i128::from(reading.tv_sec), i128::from(reading.tv_nsec))
}

#[cfg(not(target_os = "linux"))]
fn cpu_time() -> Option<u64> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn cpu_micros(seconds: i128, nanos: i128) -> Option<u64> {
    if !(0..1_000_000_000).contains(&nanos) {
        return None;
    }
    u64::try_from(seconds)
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(u64::try_from(nanos / 1_000).ok()?)
}

#[cfg(target_os = "linux")]
fn resident_memory() -> Option<u64> {
    use std::io::Read;

    // The kernel file is normally much smaller. Bound reads even if it is
    // unusually large, and treat a missing RSS field as unavailable.
    const STATUS_BYTES: u64 = 16 * 1024;
    let mut status = String::new();
    std::fs::File::open("/proc/self/status")
        .ok()?
        .take(STATUS_BYTES)
        .read_to_string(&mut status)
        .ok()?;
    parse_resident_memory(&status)
}

#[cfg(not(target_os = "linux"))]
fn resident_memory() -> Option<u64> {
    None
}

#[cfg(any(target_os = "linux", test))]
fn parse_resident_memory(status: &str) -> Option<u64> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let mut fields = line.split_ascii_whitespace();
    let kibibytes: u64 = fields.next()?.parse().ok()?;
    if fields.next()? != "kB" || fields.next().is_some() {
        return None;
    }
    kibibytes.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::{cpu_micros, parse_resident_memory};

    #[test]
    fn converts_cpu_time_without_rounding_up() {
        assert_eq!(cpu_micros(2, 345_678_999), Some(2_345_678));
        assert_eq!(cpu_micros(0, 0), Some(0));
        assert_eq!(cpu_micros(-1, 0), None);
        assert_eq!(cpu_micros(1, -1), None);
        assert_eq!(cpu_micros(1, 1_000_000_000), None);
        assert_eq!(cpu_micros(i128::from(u64::MAX), 0), None);
    }

    #[test]
    fn reads_only_the_exact_rss_value_and_unit() {
        assert_eq!(
            parse_resident_memory("Name:\texample\nVmHWM:\t80 kB\nVmRSS:\t64 kB\n"),
            Some(65_536),
        );
        for invalid in [
            "VmHWM: 64 kB\n",
            "VmRSS: 64",
            "VmRSS: -64 kB\n",
            "VmRSS: 64 MB\n",
            "VmRSS: 64 kB extra\n",
            "VmRSS: 18446744073709551615 kB\n",
        ] {
            assert_eq!(parse_resident_memory(invalid), None);
        }
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn other_platforms_report_unavailable_values() {
        let sample = super::snapshot();
        assert!(!sample.supported);
        assert_eq!(sample.cpu_total_micros, None);
        assert_eq!(sample.resident_memory_bytes, None);
    }
}
