//! Shared pacing for local SQLite supervisors.

use std::time::Duration;

pub(crate) const IDLE: Duration = Duration::from_secs(1);
pub(crate) const DRAIN: Duration = Duration::from_millis(25);
const MAX_RETRY_EXPONENT: u32 = 5;

#[derive(Default)]
pub(crate) struct Cadence {
    consecutive_failures: u32,
}

impl Cadence {
    pub(crate) fn delay(&mut self, failed: bool, backlog: bool) -> Duration {
        if failed {
            let exponent = self.consecutive_failures.min(MAX_RETRY_EXPONENT);
            self.consecutive_failures = (exponent + 1).min(MAX_RETRY_EXPONENT);
            return Duration::from_millis(250 << exponent);
        }
        self.consecutive_failures = 0;
        if backlog { DRAIN } else { IDLE }
    }
}
