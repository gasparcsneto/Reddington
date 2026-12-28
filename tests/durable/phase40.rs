use super::Database;
use reddington::model::{Publication, StartRun};
use reddington::ports::{ExecutionQueue, NodeExecutor, WorkflowStore};
use reddington::queue_workers::DEAD_AFTER_MS;
use reddington::worker::PureExecutor;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub(super) fn publish_flow(store: &mut reddington::sqlite::SqliteStore) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(json!({
                "schema_version": 1, "id": "fan", "name": "Fan",
                "nodes": [
                    {"id": "start", "kind": "manual"},
                    {"id": "stamp", "kind": "set", "fields": {"stamp": "done"}}
                ],
                "edges": [{"from": "start", "to": "stamp"}]
            }))
            .unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn submit(store: &mut reddington::sqlite::SqliteStore, now: i64) -> i64 {
    store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "fan".into(),
                revision: None,
                input: Default::default(),
                idempotency_key: None,
            },
            now,
        )
        .unwrap()
        .run_id
}

#[test]
fn concurrent_workers_claim_every_step_exactly_once() {
    const RUNS: usize = 12;
    const WORKERS: usize = 6;
    let database = Database::new();
    let mut store = database.open();
    publish_flow(&mut store);
    let runs: Vec<i64> = (0..RUNS)
        .map(|index| submit(&mut store, 100 + index as i64))
        .collect();
    let seen: Arc<Mutex<BTreeMap<(i64, String), usize>>> = Arc::default();
    // Each worker has its own SQLite connection, like separate processes. All
    // are opened before any worker starts: opening takes the write lock for
    // the migrations, and a connection opened while the others already spin
    // on claims has waited past its busy timeout on a slow disk ("database is
    // locked"), which is about this test's loop and not about claiming.
    let stores: Vec<_> = (0..WORKERS).map(|_| database.open()).collect();
    let handles: Vec<_> = stores
        .into_iter()
        .enumerate()
        .map(|(index, mut store)| {
            let seen = seen.clone();
            let total = RUNS * 2;
            std::thread::spawn(move || {
                let worker = format!("worker-{index}");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while std::time::Instant::now() < deadline {
                    let _ = store.worker_heartbeat(&worker, 1_000);
                    match store.claim(&worker, 1_000) {
                        Ok(Some(claim)) => {
                            *seen
                                .lock()
                                .unwrap()
                                .entry((claim.run_id, claim.node.id.clone()))
                                .or_default() += 1;
                            let output = PureExecutor
                                .execute(&claim.node, claim.input.clone())
                                .unwrap();
                            // A busy database is retried; the lease keeps the step ours meanwhile.
                            while store.finish(&claim, &output, 1_000).is_err() {
                                std::thread::yield_now();
                            }
                        }
                        Ok(None) | Err(_) => {
                            if seen.lock().unwrap().len() >= total {
                                break;
                            }
                            std::thread::yield_now();
                        }
                    }
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), RUNS * 2, "every step of every run is claimed");
    assert!(
        seen.values().all(|count| *count == 1),
        "no step is claimed twice: {seen:?}"
    );
    for run in runs {
        assert_eq!(store.run(run).unwrap().state, "succeeded");
    }
    let health = store.queue_health(1_000).unwrap();
    assert_eq!(health["claims"], json!(RUNS * 2));
    assert_eq!(health["workers_alive"], json!(WORKERS));
    assert_eq!(health["leased_steps"], json!(0));
    assert!(health["peak_concurrency"].as_i64().unwrap() >= 1);
    assert_eq!(health["lease_recoveries"], json!(0));
}

#[test]
fn a_dead_registered_worker_loses_its_lease_before_the_deadline() {
    let database = Database::new();
    let mut store = database.open();
    // An HTTP step has a long lease (its timeout), like a model call.
    store
        .publish(Publication {
            workflow: serde_json::from_value(json!({
                "schema_version": 14, "id": "slow", "name": "Slow", "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "manual"},
                    {"id": "call", "kind": "http", "http": {"url": "https://example.com/slow", "timeout_ms": 30000}}
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "call", "to_port": "main"}]
            }))
            .unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let run = store
        .submit(
            StartRun {
                stop_after: None,
                workflow_id: "slow".into(),
                revision: None,
                input: Default::default(),
                idempotency_key: None,
            },
            100,
        )
        .unwrap()
        .run_id;
    let first = store.claim("ghost", 1_000).unwrap().unwrap();
    let output = PureExecutor
        .execute(&first.node, first.input.clone())
        .unwrap();
    store.finish(&first, &output, 1_000).unwrap();

    store.worker_heartbeat("ghost", 1_000).unwrap();
    let held = store.claim("ghost", 1_000).unwrap().unwrap();
    assert_eq!(held.node.id, "call");
    store.worker_heartbeat("alive", 1_000).unwrap();
    // While the ghost's heartbeat is fresh nobody else gets its step.
    assert!(
        store
            .claim("alive", 1_000 + DEAD_AFTER_MS - 1)
            .unwrap()
            .is_none()
    );

    let later = 1_000 + DEAD_AFTER_MS + 1;
    assert!(
        held.deadline_ms > later,
        "the lease itself has not expired yet"
    );
    store.worker_heartbeat("alive", later).unwrap();
    let taken = store
        .claim("alive", later)
        .unwrap()
        .expect("step is recovered");
    assert_eq!((taken.run_id, taken.node.id.as_str()), (run, "call"));
    assert_eq!(taken.epoch, held.epoch + 1);

    // The ghost's late result is rejected; the new holder's is accepted.
    assert!(store.finish(&held, &held.input, later).is_err());
    store.finish(&taken, &taken.input, later).unwrap();
    assert_eq!(store.run(run).unwrap().state, "succeeded");

    let health = store.queue_health(later).unwrap();
    assert_eq!(health["lease_recoveries"], json!(1));
    let state = |id: &str| {
        health["workers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|worker| worker["worker_id"] == json!(id))
            .unwrap()["state"]
            .clone()
    };
    assert_eq!(state("ghost"), json!("dead"));
    assert_eq!(state("alive"), json!("idle"));
}

#[test]
fn unregistered_workers_keep_deadline_only_leases_and_stopped_workers_release_at_once() {
    let database = Database::new();
    let mut store = database.open();
    publish_flow(&mut store);
    submit(&mut store, 100);

    // No heartbeat was ever recorded for "legacy": only its deadline counts.
    let held = store.claim("legacy", 1_000).unwrap().unwrap();
    let later = 1_000 + DEAD_AFTER_MS + 1;
    if held.deadline_ms > later {
        assert!(store.claim("other", later).unwrap().is_none());
    }
    let after_deadline = held.deadline_ms + 1;
    let retaken = store
        .claim("stopper", after_deadline)
        .unwrap()
        .expect("lease expired");
    assert_eq!(retaken.node.id, held.node.id);

    // A worker that shuts down cleanly hands its step back immediately.
    store.worker_heartbeat("stopper", after_deadline).unwrap();
    store.worker_stopped("stopper", after_deadline).unwrap();
    let handed = store
        .claim("other", after_deadline)
        .unwrap()
        .expect("released on stop");
    assert_eq!(handed.node.id, held.node.id);
    assert_eq!(
        store.queue_health(after_deadline).unwrap()["lease_recoveries"],
        json!(2)
    );
}

mod channels {
    use super::{Database, publish_flow};
    use reddington::channel_gateways::GatewayDraft;
    use reddington::ports::ExecutionQueue;
    use reddington::profile_routine_delivery::RoutineDeliveryPolicy;
    use reddington::profile_routines::{
        MissedOccurrencePolicy, RoutineCommand, RoutineDefinition, RoutineSchedule,
    };
    use reddington::profile_scope::ProfileScope;
    use reddington::skills::SkillAccess;
    use serde_json::json;
    use std::collections::BTreeSet;

    fn draft(id: &str, channel: &str) -> GatewayDraft {
        GatewayDraft {
            id: id.into(),
            name: "Support".into(),
            channel: channel.into(),
            workflow_id: Some("fan".into()),
            token_env: "SUPPORT_BOT_TOKEN".into(),
            secret_env: "SUPPORT_HOOK_SECRET".into(),
            ..GatewayDraft::default()
        }
    }

    #[test]
    fn gateways_store_env_names_start_runs_and_dedupe_retries() {
        let database = Database::new();
        let mut store = database.open();
        publish_flow(&mut store);
        let gateway = store
            .create_channel_gateway(draft("support", "telegram"), 10)
            .unwrap();
        assert_eq!(
            (gateway.reply_mode.as_str(), gateway.reply_field.as_str()),
            ("auto", "reply")
        );
        assert!(
            store
                .create_channel_gateway(draft("support", "slack"), 11)
                .is_err()
        );

        let mut leaky = draft("leaky", "slack");
        // A pasted value is not an environment variable name.
        leaky.token_env = "pasted bot token value".into();
        assert!(store.create_channel_gateway(leaky, 12).is_err());
        let mut unknown = draft("ghost", "slack");
        unknown.workflow_id = Some("missing-flow".into());
        assert!(store.create_channel_gateway(unknown, 12).is_err());
        assert!(
            store
                .create_channel_gateway(draft("sms", "sms"), 12)
                .is_err()
        );
        // WhatsApp needs the Evolution API base URL and instance.
        assert!(
            store
                .create_channel_gateway(draft("wa", "whatsapp"), 12)
                .is_err()
        );
        let mut both = draft("both", "slack");
        both.agent_profile_id = Some("writer".into());
        assert!(store.create_channel_gateway(both, 12).is_err());

        let (first, duplicate) = store
            .accept_channel_message(&gateway, "555", "ana", "hello", Some("u-1"), None, 20)
            .unwrap();
        assert!(!duplicate && first.status == "received");
        let run = store.run(first.run_id.unwrap()).unwrap();
        assert_eq!(run.workflow_id, "fan");
        assert_eq!(run.input["text"], json!("hello"));
        assert_eq!(run.input["chat_id"], json!("555"));
        assert_eq!(run.input["channel"], json!("telegram"));
        let (again, duplicate) = store
            .accept_channel_message(&gateway, "555", "ana", "hello", Some("u-1"), None, 21)
            .unwrap();
        assert!(duplicate && again.id == first.id && again.run_id == first.run_id);

        // Text that looks like a credential is logged as withheld and starts nothing.
        let (withheld, _) = store
            .accept_channel_message(
                &gateway,
                "555",
                "ana",
                "my key is sk-abcdefghijklmnopqrstuvwxyz123456",
                Some("u-2"),
                None,
                22,
            )
            .unwrap();
        assert_eq!(
            (withheld.status.as_str(), withheld.run_id),
            ("ignored", None)
        );
        assert!(!withheld.text.contains("sk-"));

        assert!(
            store.channel_finished_messages(10).unwrap().is_empty(),
            "run is still open"
        );
        assert_eq!(store.list_channel_messages("support", 10).unwrap().len(), 2);
        store
            .set_channel_gateway_enabled("support", false, 30)
            .unwrap();
        store.delete_channel_gateway("support").unwrap();
        assert!(store.channel_gateway("support").is_err());
    }

    #[test]
    fn an_agent_profile_target_publishes_a_reply_workflow() {
        let database = Database::new();
        let mut store = database.open();
        let profile = store
            .list_agent_profiles()
            .unwrap()
            .into_iter()
            .next()
            .expect("a seeded agent profile");
        let mut agent = draft("helpdesk", "discord");
        agent.workflow_id = None;
        agent.agent_profile_id = Some(profile.id.clone());
        let gateway = store.create_channel_gateway(agent, 10).unwrap();
        assert_eq!(gateway.workflow_id, "channel-helpdesk");
        let revision =
            reddington::ports::WorkflowStore::revision(&store, "channel-helpdesk", None).unwrap();
        let node = revision.workflow.node("answer").unwrap();
        let binding = node.agent.as_ref().unwrap();
        assert_eq!(binding.profile_id.as_deref(), Some(profile.id.as_str()));
        assert_eq!(binding.prompt.as_deref(), Some("{{input.text}}"));
    }

    #[test]
    fn routine_inbox_items_are_forwarded_once_to_the_channel_rule() {
        let database = Database::new();
        let mut store = database.open();
        publish_flow(&mut store);
        store
            .create_channel_gateway(draft("alerts", "slack"), 10)
            .unwrap();
        let scope =
            || ProfileScope::new(SkillAccess::Profile("alpha"), "alpha", "fixture-member").unwrap();
        let permitted = BTreeSet::from(["alpha".to_owned()]);
        store
            .create_routine(
                scope(),
                "review",
                RoutineDefinition {
                    title: "Weekly review".into(),
                    schedule: RoutineSchedule {
                        anchor_ms: 120_000,
                        interval_ms: Some(60_000),
                        grace_ms: 1_000,
                        misfire: MissedOccurrencePolicy::Skip,
                    },
                },
                || Ok(90_000),
            )
            .unwrap();
        store
            .change_routine(scope(), "review", 1, RoutineCommand::Enable, || Ok(100_000))
            .unwrap();
        store
            .authorize_routine_delivery(scope(), "review", 0, RoutineDeliveryPolicy::OnTime, || {
                Ok(110_000)
            })
            .unwrap();

        assert!(
            store
                .create_channel_routine_delivery("alerts", "bad chat", "alpha", None, 115_000)
                .is_err()
        );
        assert!(
            store
                .create_channel_routine_delivery("missing", "C1", "alpha", None, 115_000)
                .is_err()
        );
        let rule = store
            .create_channel_routine_delivery("alerts", "C1", "alpha", Some("review"), 115_000)
            .unwrap();
        store
            .create_channel_routine_delivery(
                "alerts",
                "C2",
                "alpha",
                Some("other-routine"),
                115_000,
            )
            .unwrap();
        assert!(
            store
                .channel_due_routine_forwards(116_000)
                .unwrap()
                .is_empty()
        );

        store
            .plan_due_routines("alpha", &permitted, 32, || Ok(120_000))
            .unwrap();
        store
            .deliver_pending_routine_occurrences("alpha", &permitted, 32, || Ok(120_000))
            .unwrap();
        let due = store.channel_due_routine_forwards(121_000).unwrap();
        assert_eq!(due.len(), 1, "only the rule for this routine matches");
        assert_eq!(
            (due[0].peer.as_str(), due[0].text.as_str()),
            ("C1", "⏰ Weekly review (review)")
        );
        assert_eq!(due[0].rule_id, rule["id"].as_i64().unwrap());

        // A failed send is retried later; a sent one is never forwarded again.
        store
            .settle_channel_routine_forward(due[0].rule_id, due[0].inbox_id, false, 121_000)
            .unwrap();
        assert!(
            store
                .channel_due_routine_forwards(121_500)
                .unwrap()
                .is_empty()
        );
        let retry = store
            .channel_due_routine_forwards(121_000 + 30_000)
            .unwrap();
        assert_eq!(retry.len(), 1);
        store
            .settle_channel_routine_forward(retry[0].rule_id, retry[0].inbox_id, true, 152_000)
            .unwrap();
        assert!(
            store
                .channel_due_routine_forwards(200_000)
                .unwrap()
                .is_empty()
        );

        store
            .set_channel_gateway_enabled("alerts", false, 200_000)
            .unwrap();
        assert_eq!(
            store
                .list_channel_routine_deliveries("alerts")
                .unwrap()
                .len(),
            2
        );
        store
            .delete_channel_routine_delivery("alerts", rule["id"].as_i64().unwrap())
            .unwrap();
        assert!(
            store
                .delete_channel_routine_delivery("alerts", 999)
                .is_err()
        );
    }
}
