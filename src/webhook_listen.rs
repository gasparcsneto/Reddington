//! Listening for one test call on a webhook trigger.
//!
//! While a workflow is being built its webhook is often paused, or not ready
//! to take what the other service really sends. An editor can ask the Studio
//! to listen: for two minutes the trigger's test URL takes one call, also
//! while the trigger is paused, runs the workflow with it and keeps what
//! arrived so the editor can see it. The test URL is no second door: it
//! answers only while someone listens, and only once.
//!
//! What is listened for is kept in this process's memory and nowhere else: it
//! is gone after a restart, and a second server on the same database does not
//! see it.
use crate::model::{Error, Result};
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// The prefix of the test URL of a webhook trigger: its path follows.
pub const TEST_PREFIX: &str = "/api/webhook-tests/";
/// How long the Studio listens for the call.
pub const LISTEN_MS: i64 = 120_000;
/// How long what arrived, or that nothing did, stays readable.
pub const KEEP_MS: i64 = 600_000;
/// How many triggers can be listened on at once.
pub const MAX_LISTENING: usize = 32;
/// How many calls that arrived (or listenings that ended) stay readable at
/// once. With the 64 KiB limit of a webhook body this bounds what the
/// process holds for the editor, whatever is listened for and however often.
pub const MAX_KEPT: usize = 64;

/// The call that arrived, as the workflow received it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Received {
    pub at_ms: i64,
    pub method: String,
    /// Without the headers that carry a credential.
    pub headers: Map<String, Value>,
    pub query: Map<String, Value>,
    pub body: Value,
    /// The run the call started, once it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    /// The HTTP status the caller was answered with, once it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answered: Option<u16>,
}

/// What the editor is shown for a trigger.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Listening {
    /// `idle`, `listening`, `received` or `expired`.
    pub state: &'static str,
    /// The path of the test URL, to be put after the server's address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received: Option<Received>,
}

impl Listening {
    fn idle() -> Self {
        Self {
            state: "idle",
            test_path: None,
            expires_ms: None,
            received: None,
        }
    }
}

struct Entry {
    test_path: String,
    expires_ms: i64,
    received: Option<Received>,
}

impl Entry {
    fn waiting(&self, now: i64) -> bool {
        self.received.is_none() && now < self.expires_ms
    }

    /// When it stopped waiting: the call arrived, or the time ended.
    fn since(&self) -> i64 {
        self.received
            .as_ref()
            .map_or(self.expires_ms, |received| received.at_ms)
    }

    /// Past the time it stays readable.
    fn forgotten(&self, now: i64) -> bool {
        now >= self.since().saturating_add(KEEP_MS)
    }

    fn shown(&self, now: i64) -> Listening {
        Listening {
            state: match &self.received {
                Some(_) => "received",
                None if now < self.expires_ms => "listening",
                None => "expired",
            },
            test_path: Some(self.test_path.clone()),
            expires_ms: Some(self.expires_ms),
            received: self.received.clone(),
        }
    }
}

/// The triggers being listened on, by trigger id.
#[derive(Default)]
pub struct Listeners {
    entries: HashMap<String, Entry>,
}

/// The path of a trigger's test URL.
pub fn test_path(webhook_path: &str) -> String {
    format!("{TEST_PREFIX}{}", webhook_path.trim_matches('/'))
}

impl Listeners {
    fn forget(&mut self, now: i64) {
        self.entries.retain(|_, entry| !entry.forgotten(now));
    }

    /// Drops the oldest of what is only kept to be read, down to `MAX_KEPT`.
    fn bound(&mut self, now: i64) {
        let mut kept: Vec<(i64, String)> = self
            .entries
            .iter()
            .filter(|(_, entry)| !entry.waiting(now))
            .map(|(id, entry)| (entry.since(), id.clone()))
            .collect();
        if kept.len() <= MAX_KEPT {
            return;
        }
        kept.sort();
        for (_, id) in kept.iter().take(kept.len() - MAX_KEPT) {
            self.entries.remove(id);
        }
    }

    /// Starts listening on a trigger, anew if it was listened on before.
    pub fn listen(&mut self, trigger_id: &str, webhook_path: &str, now: i64) -> Result<Listening> {
        self.forget(now);
        let others = self
            .entries
            .iter()
            .filter(|(id, entry)| id.as_str() != trigger_id && entry.waiting(now))
            .count();
        if others >= MAX_LISTENING {
            return Err(Error::Conflict(format!(
                "{MAX_LISTENING} webhooks are already listening for a test call; stop one or wait two minutes"
            )));
        }
        let entry = Entry {
            test_path: test_path(webhook_path),
            expires_ms: now.saturating_add(LISTEN_MS),
            received: None,
        };
        let shown = entry.shown(now);
        self.entries.insert(trigger_id.to_owned(), entry);
        self.bound(now);
        Ok(shown)
    }

    /// Takes the one call a trigger is listening for. False when nobody
    /// listens, the time is over or a call was already taken.
    pub fn take(&mut self, trigger_id: &str, received: Received, now: i64) -> bool {
        match self.entries.get_mut(trigger_id) {
            Some(entry) if entry.waiting(now) => {
                entry.received = Some(received);
                true
            }
            _ => false,
        }
    }

    /// Adds how the call that was taken ended.
    pub fn settle(&mut self, trigger_id: &str, run_id: Option<i64>, answered: u16) {
        if let Some(received) = self
            .entries
            .get_mut(trigger_id)
            .and_then(|entry| entry.received.as_mut())
        {
            received.run_id = run_id;
            received.answered = Some(answered);
        }
    }

    pub fn shown(&mut self, trigger_id: &str, now: i64) -> Listening {
        self.forget(now);
        self.entries
            .get(trigger_id)
            .map_or_else(Listening::idle, |entry| entry.shown(now))
    }

    /// Stops listening and forgets what arrived.
    pub fn stop(&mut self, trigger_id: &str) {
        self.entries.remove(trigger_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(at_ms: i64) -> Received {
        Received {
            at_ms,
            method: "POST".into(),
            headers: Map::new(),
            query: Map::new(),
            body: json!({"order": 7}),
            run_id: None,
            answered: None,
        }
    }

    #[test]
    fn one_call_is_taken_and_only_while_listening() {
        let mut listeners = Listeners::default();
        // Nobody listens: nothing is taken, and nothing is remembered.
        assert!(!listeners.take("t1", call(5), 5));
        assert_eq!(listeners.shown("t1", 5), Listening::idle());

        let started = listeners.listen("t1", "/orders/new/", 1_000).unwrap();
        assert_eq!(started.state, "listening");
        assert_eq!(
            started.test_path.as_deref(),
            Some("/api/webhook-tests/orders/new")
        );
        assert_eq!(started.expires_ms, Some(1_000 + LISTEN_MS));
        // Another trigger's call is not this one's.
        assert!(!listeners.take("t2", call(1_500), 1_500));

        assert!(listeners.take("t1", call(2_000), 2_000));
        // The second call finds nobody listening.
        assert!(!listeners.take("t1", call(2_001), 2_001));
        let shown = listeners.shown("t1", 2_002);
        assert_eq!(shown.state, "received");
        assert_eq!(shown.received.as_ref().unwrap().body, json!({"order": 7}));
        assert_eq!(shown.received.as_ref().unwrap().run_id, None);

        listeners.settle("t1", Some(41), 200);
        let shown = listeners.shown("t1", 2_003);
        assert_eq!(shown.received.as_ref().unwrap().run_id, Some(41));
        assert_eq!(shown.received.as_ref().unwrap().answered, Some(200));
        // Settling a trigger nobody listened on changes nothing.
        listeners.settle("t9", Some(1), 200);
        assert_eq!(listeners.shown("t9", 2_003), Listening::idle());
    }

    #[test]
    fn listening_ends_by_itself_and_is_forgotten_later() {
        let mut listeners = Listeners::default();
        listeners.listen("t1", "orders", 0).unwrap();
        assert!(listeners.shown("t1", LISTEN_MS - 1).state == "listening");
        // At the end of the two minutes no call is taken any more.
        assert!(!listeners.take("t1", call(LISTEN_MS), LISTEN_MS));
        assert_eq!(listeners.shown("t1", LISTEN_MS).state, "expired");
        assert_eq!(
            listeners.shown("t1", LISTEN_MS + KEEP_MS - 1).state,
            "expired"
        );
        assert_eq!(
            listeners.shown("t1", LISTEN_MS + KEEP_MS),
            Listening::idle()
        );

        // What arrived is kept for as long, counted from when it arrived.
        listeners.listen("t2", "orders", 0).unwrap();
        assert!(listeners.take("t2", call(100), 100));
        assert_eq!(listeners.shown("t2", 100 + KEEP_MS - 1).state, "received");
        assert_eq!(listeners.shown("t2", 100 + KEEP_MS), Listening::idle());
    }

    #[test]
    fn listening_again_starts_anew_and_stopping_forgets() {
        let mut listeners = Listeners::default();
        listeners.listen("t1", "orders", 0).unwrap();
        assert!(listeners.take("t1", call(10), 10));
        // Asked again: the earlier call is dropped and one more may arrive.
        let again = listeners.listen("t1", "orders", 20).unwrap();
        assert_eq!(again.state, "listening");
        assert_eq!(again.received, None);
        assert!(listeners.take("t1", call(30), 30));
        listeners.stop("t1");
        assert_eq!(listeners.shown("t1", 31), Listening::idle());
        assert!(!listeners.take("t1", call(32), 32));
    }

    #[test]
    fn what_is_kept_to_be_read_is_bounded() {
        let mut listeners = Listeners::default();
        // Many triggers, one after another, each receives its call.
        for index in 0..(MAX_KEPT as i64 + 10) {
            let id = format!("t{index}");
            listeners.listen(&id, "orders", index).unwrap();
            assert!(listeners.take(&id, call(index), index));
        }
        let now = MAX_KEPT as i64 + 10;
        listeners.listen("last", "orders", now).unwrap();
        assert_eq!(listeners.entries.len(), MAX_KEPT + 1);
        // The oldest went first; the newest and the one that waits are there.
        assert_eq!(listeners.shown("t0", now), Listening::idle());
        assert_eq!(listeners.shown("t9", now), Listening::idle());
        assert_eq!(listeners.shown("t10", now).state, "received");
        assert_eq!(listeners.shown("last", now).state, "listening");
    }

    #[test]
    fn only_so_many_listen_at_once() {
        let mut listeners = Listeners::default();
        for index in 0..MAX_LISTENING {
            listeners.listen(&format!("t{index}"), "orders", 0).unwrap();
        }
        let refused = listeners.listen("one-more", "orders", 1).unwrap_err();
        assert!(matches!(refused, Error::Conflict(_)));
        // One that is already listening may start anew: it adds none.
        listeners.listen("t0", "orders", 1).unwrap();
        // One that has received its call no longer counts, nor one whose time is over.
        assert!(listeners.take("t1", call(2), 2));
        listeners.listen("one-more", "orders", 3).unwrap();
        assert!(listeners.listen("another", "orders", 4).is_err());
        listeners
            .listen("another", "orders", LISTEN_MS + 2)
            .unwrap();
    }
}
