//! ACP receipts share the actual Studio message transactions.
use super::Database;
use reddington::harness_turns::Outcome;
use reddington::model::Error;
use reddington::studio_chat::{ChatMessageInsert, ChatSessionDraft};
use serde_json::json;

fn message(content: &str) -> ChatMessageInsert {
    ChatMessageInsert {
        role: "user".into(),
        content: content.into(),
        provider_id: Some("coder".into()),
        model_id: None,
        run_id: None,
        trace_nodes: Vec::new(),
        attachments: json!([]),
    }
}

#[test]
fn a_rejected_receipt_rolls_back_its_user_or_assistant_message() {
    let directory = Database::new();
    let mut store = directory.open();
    let session = store
        .create_chat_session(ChatSessionDraft::default())
        .unwrap()
        .id;
    let first = store
        .insert_harness_user_message(&session, message("first"), "coder")
        .unwrap();
    assert_eq!(store.chat_session(&session).unwrap().title, "first");
    assert!(matches!(
        store.insert_harness_user_message(&session, message("second"), "coder"),
        Err(Error::Conflict(_))
    ));
    assert_eq!(store.list_chat_messages(&session).unwrap().len(), 1);
    assert!(
        store
            .finish_harness_turn_with_reply(
                &session,
                "cmsg-0000000000000000",
                message("wrong turn"),
                Outcome::Completed,
                None,
            )
            .is_err()
    );
    assert_eq!(store.list_chat_messages(&session).unwrap().len(), 1);
    assert_eq!(
        store.last_harness_turn(&session).unwrap().unwrap().state,
        "running"
    );
    let key = format!("sk-{}", "x1Y2".repeat(6));
    let result = store
        .finish_harness_turn_with_reply(
            &session,
            &first.id,
            message(&format!("answer {key}")),
            Outcome::Completed,
            None,
        )
        .unwrap();
    assert_eq!(result.content, "answer [redacted]");
    let last = store.last_harness_turn(&session).unwrap().unwrap();
    assert_eq!(last.state, "completed");
    assert_eq!(
        last.assistant_message_id.as_deref(),
        Some(result.id.as_str())
    );
    assert_eq!(store.list_chat_messages(&session).unwrap().len(), 2);
}

#[test]
fn opening_a_worker_store_does_not_recover_a_live_turn_and_server_recovery_does_not_replay() {
    let directory = Database::new();
    let mut store = directory.open();
    let session = store
        .create_chat_session(ChatSessionDraft::default())
        .unwrap()
        .id;
    store.open_harness_thread(&session, "coder", 10).unwrap();
    store
        .record_harness_turn(&session, Some("sess-1"), "end_turn", 20)
        .unwrap();
    let user = store
        .insert_harness_user_message(&session, message("next"), "coder")
        .unwrap();
    let mut worker = directory.open();
    assert_eq!(
        worker.last_harness_turn(&session).unwrap().unwrap().state,
        "running"
    );
    assert_eq!(worker.interrupt_harness_turns(30).unwrap(), 1);
    drop(worker);
    let last = store.last_harness_turn(&session).unwrap().unwrap();
    assert_eq!(last.state, "interrupted");
    assert_eq!(last.user_message_id, user.id);
    assert!(last.assistant_message_id.is_none());
    assert!(
        last.finished_ms
            .is_some_and(|finished| finished >= last.started_ms)
    );
    assert!(
        store
            .harness_thread(&session)
            .unwrap()
            .unwrap()
            .acp_session_id
            .is_none()
    );
    assert_eq!(store.list_chat_messages(&session).unwrap().len(), 1);
    assert_eq!(store.interrupt_harness_turns(40).unwrap(), 0);
    store.delete_chat_session(&session).unwrap();
    let raw = rusqlite::Connection::open(directory.0.join("ledger.sqlite")).unwrap();
    let count: i64 = raw
        .query_row("SELECT COUNT(*) FROM chat_harness_turns", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
}
