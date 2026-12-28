use super::*;
use reddington::studio_chat::ChatMessageInsert;

fn message(store: &mut SqliteStore, session: &str, role: &str, content: &str) -> String {
    store
        .insert_chat_message(
            session,
            ChatMessageInsert {
                role: role.into(),
                content: content.into(),
                provider_id: None,
                model_id: None,
                run_id: None,
                trace_nodes: Vec::new(),
                attachments: json!([]),
            },
        )
        .unwrap()
        .id
}

#[test]
fn message_search_is_fenced_by_the_admitted_thread_and_user_message() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let draft = json!({"mode":"workflow","workflow_id":"demo"});
    let thread = store
        .create_chat_session(serde_json::from_value(draft.clone()).unwrap())
        .unwrap();
    let other = store
        .create_chat_session(serde_json::from_value(draft).unwrap())
        .unwrap();
    let prior = message(&mut store, &thread.id, "user", "Visible % Marker");
    let secret = message(&mut store, &thread.id, "assistant", "Redact this fixture");
    let control = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    control
        .execute(
            "UPDATE chat_messages SET content=?1 WHERE id=?2",
            [
                "Authorization: Bearer ordinary-fixture-value",
                secret.as_str(),
            ],
        )
        .unwrap();
    message(&mut store, &other.id, "user", "Private % marker");
    let anchor = message(&mut store, &thread.id, "user", "Current % marker");
    let admitted = store
        .submit_chat_run(admission(None), &thread.id, &anchor, "default", 100)
        .unwrap();
    let late = message(&mut store, &thread.id, "assistant", "Later % marker");
    control
        .execute("UPDATE chat_messages SET created_at=0 WHERE id=?1", [&late])
        .unwrap();
    let found = store
        .search_chat_messages(admitted.run_id, "% MARKER", 3)
        .unwrap();
    assert_eq!(
        found,
        json!({
            "messages":[{"message_id":prior,"role":"user","snippet":"Visible % Marker",
                         "snippet_truncated":false}],
            "scope":"prior_100_messages_in_origin_thread","truncated":false
        })
    );
    assert_eq!(
        store
            .search_chat_messages(admitted.run_id, "ordinary-fixture-value", 3)
            .unwrap()["messages"],
        json!([])
    );
    assert!(store.search_chat_messages(admitted.run_id, "", 3).is_err());
    assert!(
        store
            .search_chat_messages(admitted.run_id, "marker", 6)
            .is_err()
    );
    let graph = store.submit(admission(None), 110).unwrap();
    assert!(
        store
            .search_chat_messages(graph.run_id, "marker", 3)
            .is_err()
    );
    store.cancel(admitted.run_id, 120).unwrap();
    let replay = store.replay(admitted.run_id, 130).unwrap();
    assert!(
        store
            .search_chat_messages(replay.run_id, "marker", 3)
            .is_err()
    );
    control
        .execute(
            "UPDATE chat_sessions SET mode='direct_model' WHERE id=?1",
            [&thread.id],
        )
        .unwrap();
    assert!(
        store
            .search_chat_messages(admitted.run_id, "marker", 3)
            .is_err()
    );
    store.delete_chat_session(&thread.id).unwrap();
    assert!(
        store
            .search_chat_messages(admitted.run_id, "marker", 3)
            .is_err()
    );
}

#[test]
fn message_search_reports_bounded_history_and_utf8_snippets() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let thread = store
        .create_chat_session(
            serde_json::from_value(json!({"mode":"workflow","workflow_id":"demo"})).unwrap(),
        )
        .unwrap();
    message(&mut store, &thread.id, "user", "old-only");
    for _ in 0..100 {
        message(&mut store, &thread.id, "user", "other");
    }
    let text = format!("{}needle{}", "é".repeat(180), "ç".repeat(180));
    message(&mut store, &thread.id, "assistant", &text);
    let anchor = message(&mut store, &thread.id, "user", "Search.");
    let run = store
        .submit_chat_run(admission(None), &thread.id, &anchor, "default", 100)
        .unwrap();
    // Use the existing chat timestamps; the matching message must be newer
    // than the old-only row even when inserts happen within one millisecond.
    let control = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    control
        .execute(
            "UPDATE chat_messages SET created_at=rowid WHERE session_id=?1",
            [&thread.id],
        )
        .unwrap();
    let missing = store
        .search_chat_messages(run.run_id, "old-only", 1)
        .unwrap();
    assert_eq!(missing["messages"], json!([]));
    assert_eq!(missing["truncated"], true);
    let result = store.search_chat_messages(run.run_id, "needle", 1).unwrap();
    let snippet = result["messages"][0]["snippet"].as_str().unwrap();
    assert!(snippet.contains("needle"));
    assert!(snippet.len() <= 320);
    assert_eq!(result["messages"][0]["snippet_truncated"], true);
}
