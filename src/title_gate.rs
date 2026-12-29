//! When a thread may ask its model for a name: one call at a time, and a few
//! in a minute. Kept by the server, since a disabled button holds back one
//! page and not another tab or a script.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Calls a thread may make in [`WINDOW`], whatever came of them.
pub const CALLS: usize = 3;
pub const WINDOW: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Thread {
    asking: bool,
    calls: Vec<Instant>,
}

#[derive(Default)]
pub struct Gate(Mutex<HashMap<String, Thread>>);

pub static GATE: LazyLock<Gate> = LazyLock::new(Gate::default);

/// The one request of its thread that may ask. Letting go of it, in whatever
/// way the request ends (a caller that hangs up included), lets the next in.
pub struct Turn<'a> {
    gate: &'a Gate,
    thread: String,
}

impl Gate {
    fn threads(&self) -> MutexGuard<'_, HashMap<String, Thread>> {
        self.0.lock().unwrap_or_else(|held| held.into_inner())
    }

    /// `None` while another request of the thread is under way.
    pub fn enter(&self, thread: &str, now: Instant) -> Option<Turn<'_>> {
        let mut threads = self.threads();
        threads.retain(|_, thread| {
            thread
                .calls
                .retain(|call| now.saturating_duration_since(*call) < WINDOW);
            thread.asking || !thread.calls.is_empty()
        });
        let entry = threads.entry(thread.to_owned()).or_default();
        if entry.asking {
            return None;
        }
        entry.asking = true;
        Some(Turn {
            gate: self,
            thread: thread.to_owned(),
        })
    }
}

impl Turn<'_> {
    /// Counts a call that is about to be made. `Err` says how long until the
    /// thread may make one, and nothing is counted.
    pub fn call(&self, now: Instant) -> Result<(), Duration> {
        let mut threads = self.gate.threads();
        let entry = threads.entry(self.thread.clone()).or_default();
        entry
            .calls
            .retain(|call| now.saturating_duration_since(*call) < WINDOW);
        if entry.calls.len() >= CALLS {
            return Err(WINDOW - now.saturating_duration_since(entry.calls[0]));
        }
        entry.calls.push(now);
        Ok(())
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if let Some(entry) = self.gate.threads().get_mut(&self.thread) {
            entry.asking = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_asks_once_at_a_time_and_others_do_not_wait_for_it() {
        let gate = Gate::default();
        let now = Instant::now();
        let turn = gate.enter("one", now).unwrap();
        assert!(gate.enter("one", now).is_none());
        // Being refused does not let the first one's place go.
        assert!(gate.enter("one", now).is_none());
        assert!(gate.enter("two", now).is_some());
        drop(turn);
        assert!(gate.enter("one", now).is_some());
    }

    #[test]
    fn a_few_calls_in_a_minute_whatever_came_of_them() {
        let gate = Gate::default();
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        for second in 0..CALLS as u64 {
            let turn = gate.enter("one", at(second)).unwrap();
            assert_eq!(turn.call(at(second)), Ok(()));
        }
        let turn = gate.enter("one", at(10)).unwrap();
        assert_eq!(turn.call(at(10)), Err(Duration::from_secs(50)));
        // What was refused is not counted, and another thread has its own count.
        assert_eq!(turn.call(at(59)), Err(Duration::from_secs(1)));
        assert_eq!(gate.enter("two", at(59)).unwrap().call(at(59)), Ok(()));
        // The first call is a minute old; the second is not.
        assert_eq!(turn.call(at(60)), Ok(()));
        assert!(turn.call(at(60)).is_err());
    }

    #[test]
    fn a_thread_that_asks_no_more_is_forgotten() {
        let gate = Gate::default();
        let start = Instant::now();
        // A request refused before any call leaves nothing behind.
        drop(gate.enter("nothing", start).unwrap());
        gate.enter("one", start).unwrap().call(start).unwrap();
        let held = gate.enter("held", start).unwrap();
        let _later = gate.enter("two", start + WINDOW).unwrap();
        let mut kept: Vec<String> = gate.threads().keys().cloned().collect();
        kept.sort();
        assert_eq!(kept, ["held", "two"]);
        drop(held);
    }
}
