//! Which threads have an answer under way, so that the message it answers is
//! not taken back meanwhile and the answer left with nothing before it.
//!
//! A turn is noted under the store lock, before its message is stored, and
//! taken off after its answer is: whoever holds the lock sees both or neither.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

static UNDER_WAY: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(Mutex::default);

fn under_way() -> MutexGuard<'static, HashMap<String, usize>> {
    UNDER_WAY.lock().unwrap_or_else(|held| held.into_inner())
}

/// Held for as long as the turn lasts, however it ends.
pub struct Turn(String);

pub fn begin(thread: &str) -> Turn {
    *under_way().entry(thread.to_owned()).or_default() += 1;
    Turn(thread.to_owned())
}

pub fn answering(thread: &str) -> bool {
    under_way().contains_key(thread)
}

impl Drop for Turn {
    fn drop(&mut self) {
        let mut threads = under_way();
        if let Some(turns) = threads.get_mut(&self.0) {
            *turns -= 1;
            if *turns == 0 {
                threads.remove(&self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_is_answering_until_its_last_turn_ends() {
        assert!(!answering("turns-one"));
        let first = begin("turns-one");
        let second = begin("turns-one");
        assert!(answering("turns-one") && !answering("turns-two"));
        drop(first);
        assert!(answering("turns-one"));
        drop(second);
        assert!(!answering("turns-one"));
    }
}
