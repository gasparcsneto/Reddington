use super::*;
use reddington::studio_chat::{ChatMessageInsert, ChatSession};

fn thread(store: &mut SqliteStore) -> ChatSession {
    store
        .create_chat_session(
            serde_json::from_value(json!({"mode":"workflow","workflow_id":"demo"})).unwrap(),
        )
        .unwrap()
}

fn message(store: &mut SqliteStore, session: &str, content: &str, run_id: Option<i64>) -> String {
    store
        .insert_chat_message(
            session,
            ChatMessageInsert {
                role: if run_id.is_some() {
                    "assistant"
                } else {
                    "user"
                }
                .into(),
                content: content.into(),
                provider_id: None,
                model_id: None,
                run_id,
                trace_nodes: Vec::new(),
                attachments: json!([]),
            },
        )
        .unwrap()
        .id
}

fn admitted(store: &mut SqliteStore, session: &str, user: &str, workflow: &str, now: i64) -> i64 {
    let mut request = admission(None);
    request.workflow_id = workflow.into();
    store
        .submit_chat_run(request, session, user, "default", now)
        .unwrap()
        .run_id
}

#[test]
fn workflow_chat_origin_migrates_additively_and_rolls_back_with_admission() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let graph = store.submit(admission(None), 90).unwrap().run_id;
    let session = thread(&mut store);
    let other = thread(&mut store);
    let user = message(&mut store, &session.id, "Admit this workflow.", None);
    drop(store);
    let control = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch("DROP TABLE chat_run_origins; DROP INDEX chat_messages_origin_window;")
        .unwrap();
    let mut store = path.open();
    assert_eq!(
        control
            .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
            .unwrap(),
        CURRENT_SCHEMA_VERSION
    );
    assert!(store.chat_run_origin(graph).unwrap().is_none());
    let runs = || {
        control
            .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert!(
        store
            .submit_chat_run(admission(None), &other.id, &user, "default", 100)
            .is_err()
    );
    assert!(
        store
            .submit_chat_run(admission(None), &session.id, &user, "foreign", 105)
            .is_err()
    );
    control
        .execute_batch(
            "CREATE TRIGGER refuse_origin BEFORE INSERT ON chat_run_origins
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(
        store
            .submit_chat_run(admission(None), &session.id, &user, "default", 110)
            .is_err()
    );
    assert_eq!(runs(), 1);
    control.execute_batch("DROP TRIGGER refuse_origin").unwrap();
    let run = admitted(&mut store, &session.id, &user, "demo", 120);
    assert!(
        store
            .submit_chat_run(admission(None), &session.id, &user, "default", 130)
            .is_err()
    );
    assert_eq!(runs(), 2);

    let mut store = path.open();
    let origin = store.chat_run_origin(run).unwrap().unwrap();
    assert_eq!(origin.session_id, session.id);
    assert_eq!(origin.user_message_id, user);
    assert_eq!(origin.workflow_id, "demo");
    assert_eq!(origin.workspace_id, "default");
    store.cancel(run, 140).unwrap();
    let replay = store.replay(run, 150).unwrap().run_id;
    assert!(store.chat_run_origin(replay).unwrap().is_none());
    assert!(store.search_chat_messages(replay, "workflow", 3).is_err());
    store.delete_chat_session(&session.id).unwrap();
    assert!(store.chat_run_origin(run).unwrap().is_none());
}

#[test]
fn workflow_chat_origin_preserves_the_monthly_run_limit() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    store
        .put_workspace_budget(
            "default",
            serde_json::from_value(json!({
                "monthly_limit_usd":0.0,"warn_at_pct":80.0,"monthly_run_limit":1
            }))
            .unwrap(),
            95,
        )
        .unwrap();
    let session = thread(&mut store);
    let user = message(&mut store, &session.id, "First.", None);
    let first = admitted(&mut store, &session.id, &user, "demo", 100);
    let second_user = message(&mut store, &session.id, "Next.", None);
    let second = admitted(&mut store, &session.id, &second_user, "demo", 110);
    assert_ne!(first, second);
    assert_eq!(store.run(second).unwrap().state, "dead_letter");
}

#[test]
fn message_search_uses_only_prior_messages_proven_for_the_live_origin() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let mut alternative = workflow(8);
    alternative.id = "alternative".into();
    store
        .publish(Publication {
            workflow: alternative,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
    let session = thread(&mut store);
    let other = thread(&mut store);
    let foreign = message(&mut store, &other.id, "Foreign % marker", None);
    admitted(&mut store, &other.id, &foreign, "demo", 90);
    message(&mut store, &session.id, "Legacy % marker", None);
    let prior = message(&mut store, &session.id, "Visible % Marker", None);
    let prior_run = admitted(&mut store, &session.id, &prior, "demo", 100);
    let reply = message(&mut store, &session.id, "Answer % Marker", Some(prior_run));
    let credential = message(&mut store, &session.id, "Fixture header", Some(prior_run));
    let control = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    control
        .execute(
            "UPDATE chat_messages SET content=?1 WHERE id=?2",
            ["Authorization: synthetic credential field", &credential],
        )
        .unwrap();
    control
        .execute(
            "UPDATE chat_sessions SET workflow_id='alternative' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    let relinked = message(&mut store, &session.id, "Relinked % marker", None);
    admitted(&mut store, &session.id, &relinked, "alternative", 110);
    control
        .execute(
            "UPDATE chat_sessions SET workflow_id='demo' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    let anchor = message(&mut store, &session.id, "Current % marker", None);
    let origin = admitted(&mut store, &session.id, &anchor, "demo", 120);
    let late = message(&mut store, &session.id, "Later % marker", Some(prior_run));
    control
        .execute("UPDATE chat_messages SET created_at=0 WHERE id=?1", [&late])
        .unwrap();

    assert_eq!(
        store.search_chat_messages(origin, "% MARKER", 3).unwrap(),
        json!({
            "messages":[
                {"message_id":reply,"role":"assistant","snippet":"Answer % Marker","snippet_truncated":false},
                {"message_id":prior,"role":"user","snippet":"Visible % Marker","snippet_truncated":false}
            ],
            "scope":"prior_100_messages_in_origin_thread","truncated":false,"untrusted":true
        })
    );
    assert_eq!(
        store.search_chat_messages(origin, "synthetic", 3).unwrap()["messages"],
        json!([])
    );
    assert!(store.search_chat_messages(origin, "visible", 6).is_err());
    store
        .create_studio_workspace(
            serde_json::from_value(json!({"id":"foreign","name":"Foreign workspace"})).unwrap(),
            130,
        )
        .unwrap();
    store.assign_workflow_workspace("demo", "foreign").unwrap();
    assert!(store.search_chat_messages(origin, "visible", 3).is_err());
}

#[test]
fn message_search_stops_using_expired_runs_without_removing_the_chat_history() {
    const NOW: i64 = 1_800_000_000_000;
    const MINUTE: i64 = 60_000;
    let path = Database::new();
    let mut store = path.open();
    super::phase108::publish(
        &mut store,
        "demo",
        Some(json!({"success_minutes":5,"failure_minutes":5})),
    );
    let session = thread(&mut store);
    let old = message(&mut store, &session.id, "Old context", None);
    let started = NOW - 6 * MINUTE;
    let earlier = admitted(&mut store, &session.id, &old, "demo", started);
    while tick(&mut store, &PureExecutor, "worker", || started + 1).unwrap() {}
    assert_eq!(store.run(earlier).unwrap().state, "succeeded");
    let current = message(&mut store, &session.id, "Now search.", None);
    let run = admitted(&mut store, &session.id, &current, "demo", NOW);
    assert_eq!(
        store.search_chat_messages(run, "context", 1).unwrap()["messages"][0]["message_id"],
        old
    );
    assert_eq!(super::phase108::pass(&mut store, NOW), 1);
    assert_eq!(super::phase108::expired(&store, &[earlier]), [true]);
    assert_eq!(
        store.search_chat_messages(run, "context", 1).unwrap()["messages"],
        json!([])
    );
    assert!(
        store
            .chat_session_detail(&session.id)
            .unwrap()
            .messages
            .iter()
            .any(|item| item.id == old)
    );
    store.cancel(run, NOW + 1).unwrap();
    assert_eq!(super::phase108::pass(&mut store, NOW + 6 * MINUTE), 1);
    assert!(store.search_chat_messages(run, "context", 1).is_err());
}

#[test]
fn message_search_reports_limits_and_preserves_utf8_snippets() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let session = thread(&mut store);
    let old = message(&mut store, &session.id, "out-of-window", None);
    let prior_run = admitted(&mut store, &session.id, &old, "demo", 100);
    for _ in 0..100 {
        message(&mut store, &session.id, "other", Some(prior_run));
    }
    let text = format!("{}needle{}", "é".repeat(180), "ç".repeat(180));
    message(&mut store, &session.id, &text, Some(prior_run));
    let anchor = message(&mut store, &session.id, "Where is it?", None);
    let run = admitted(&mut store, &session.id, &anchor, "demo", 110);

    let missing = store.search_chat_messages(run, "out-of-window", 1).unwrap();
    assert_eq!(missing["messages"], json!([]));
    assert_eq!(missing["truncated"], true);
    let result = store.search_chat_messages(run, "needle", 1).unwrap();
    let snippet = result["messages"][0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("needle"));
    assert!(snippet.len() <= 320);
    assert_eq!(result["messages"][0]["snippet_truncated"], true);
}
