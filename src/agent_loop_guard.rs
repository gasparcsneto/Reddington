//! Notices an agent that goes round in circles: the same calls, with the same
//! arguments, that bring back what the model has already read.

use crate::agent_tools::Invocation;

/// Calls in a row that brought nothing new before the model is told.
const TELL_AT: usize = 2;
/// And before the loop is ended: a model that goes on like this after being
/// told would go on to the iteration limit, one paid call after the other.
const STOP_AT: usize = 4;
/// A call that took this long was waiting for something: asking again is right.
const WAITED_MS: i64 = 5_000;
/// Tools that look at what goes on elsewhere, on a machine or with a person.
const WAITING: &[&str] = &["compute_hosts", "compute_request", "compute_logs"];

fn waits(call: &Invocation) -> bool {
    WAITING.contains(&call.tool.as_str()) || call.duration_ms >= WAITED_MS
}

fn same(one: &Invocation, other: &Invocation) -> bool {
    one.tool == other.tool
        && one.arguments == other.arguments
        && one.ok == other.ok
        && one.result == other.result
}

/// How many of the last calls repeat an earlier one, answer included, since
/// the last that brought something new. Two calls made in turn count too.
/// One that waits neither counts nor starts the count again.
fn stale(calls: &[Invocation]) -> usize {
    let mut count = 0;
    for (index, call) in calls.iter().enumerate().rev() {
        if waits(call) {
            continue;
        }
        if !calls[..index].iter().any(|earlier| same(earlier, call)) {
            break;
        }
        count += 1;
    }
    count
}

/// What the model is told with the results, when it goes round in circles.
pub fn advice(calls: &[Invocation]) -> Option<String> {
    let count = stale(calls);
    (count >= TELL_AT).then(|| {
        format!(
            "The last {count} calls repeated earlier ones and brought back nothing new. \
             Do something else, or reply with the final answer."
        )
    })
}

pub fn spent(calls: &[Invocation]) -> bool {
    stale(calls) >= STOP_AT
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(tool: &str, path: &str, result: &str) -> Invocation {
        Invocation {
            tool: tool.into(),
            arguments: json!({ "path": path }),
            ok: true,
            result: json!({ "content": result }),
            duration_ms: 1,
            refused: false,
        }
    }

    #[test]
    fn repeats_are_counted_since_something_new() {
        let (a, b) = (call("fs_read", "a", "x"), call("fs_read", "b", "x"));
        assert_eq!(stale(&[]), 0);
        assert_eq!(stale(&[a.clone(), b.clone()]), 0);
        assert_eq!(stale(&[a.clone(), a.clone(), a.clone()]), 2);
        // Two in turn.
        assert_eq!(
            stale(&[a.clone(), b.clone(), a.clone(), b.clone(), a.clone()]),
            3
        );
        // The same call that brings back something else is new.
        let changed = call("fs_read", "a", "y");
        assert_eq!(stale(&[a.clone(), a.clone(), changed.clone()]), 0);
        assert_eq!(stale(&[a.clone(), a.clone(), changed.clone(), changed]), 1);
        // Another tool, or a failure in place of an answer, is not the same.
        assert_eq!(stale(&[a.clone(), call("fs_list", "a", "x")]), 0);
        let failed = Invocation {
            ok: false,
            ..a.clone()
        };
        assert_eq!(stale(&[a, failed]), 0);
    }

    #[test]
    fn waiting_is_not_going_round_in_circles() {
        let logs = call("compute_logs", "j1", "running");
        assert_eq!(stale(&vec![logs.clone(); 9]), 0);
        let slow = Invocation {
            duration_ms: WAITED_MS,
            ..call("shell_run", "sleep 5; cat state", "running")
        };
        assert_eq!(stale(&vec![slow; 9]), 0);
        // Looking elsewhere in between does not start the count again.
        let a = call("fs_read", "a", "x");
        assert_eq!(stale(&[a.clone(), a.clone(), logs, a]), 2);
    }

    #[test]
    fn told_first_and_ended_after() {
        let a = call("fs_read", "a", "x");
        for (made, told, ended) in [
            (2, false, false),
            (3, true, false),
            (4, true, false),
            (5, true, true),
        ] {
            let calls = vec![a.clone(); made];
            assert_eq!(advice(&calls).is_some(), told, "{made}");
            assert_eq!(spent(&calls), ended, "{made}");
        }
        assert!(advice(&vec![a; 4]).unwrap().contains("last 3 calls"));
    }
}
