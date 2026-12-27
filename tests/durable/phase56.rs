//! Harness threads in the chat: the thread keeps its mode and the session its
//! harness can reopen, a reply is scrubbed instead of refused, and a thread's
//! sandbox follows the thread, not the rule for runs.
use super::Database;
use reddington::harness::Mode;
use reddington::model::Error;
use reddington::sandbox::Level;
use reddington::studio_chat::{ChatMessageInsert, ChatSessionDraft, TraceNode};
use serde_json::json;

const DAY: i64 = 86_400_000;

fn raw(path: &Database) -> rusqlite::Connection {
    rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap()
}

fn thread(store: &mut reddington::sqlite::SqliteStore) -> String {
    store
        .create_chat_session(ChatSessionDraft {
            mode: Some("direct_model".into()),
            provider_id: Some("llama-local".into()),
            ..ChatSessionDraft::default()
        })
        .unwrap()
        .id
}

fn reply(content: &str) -> ChatMessageInsert {
    ChatMessageInsert {
        role: "user".into(),
        content: content.into(),
        provider_id: None,
        model_id: None,
        run_id: None,
        trace_nodes: vec![TraceNode {
            node_id: "t-1".into(),
            label: "Run the tests".into(),
            kind: "harness_tool".into(),
            status: "completed".into(),
            duration_ms: 0,
        }],
        attachments: json!([]),
    }
}

#[test]
fn a_thread_keeps_its_mode_and_the_session_its_harness_can_reopen() {
    let path = Database::new();
    let mut store = path.open();
    let id = thread(&mut store);
    assert!(store.harness_thread(&id).unwrap().is_none());

    let opened = store.open_harness_thread(&id, "coder", 10).unwrap();
    assert_eq!(
        (
            opened.permission_mode.as_str(),
            opened.turns,
            opened.created_ms
        ),
        ("manual", 0, 10)
    );
    assert!(opened.acp_session_id.is_none());

    store.set_harness_mode(&id, Mode::Auto, 20).unwrap();
    store
        .record_harness_turn(&id, Some("sess-1"), "end_turn", 30)
        .unwrap();
    let again = store.open_harness_thread(&id, "coder", 40).unwrap();
    assert_eq!(again.acp_session_id.as_deref(), Some("sess-1"));
    assert_eq!(
        (
            again.permission_mode.as_str(),
            again.turns,
            again.created_ms
        ),
        ("auto", 1, 10)
    );
    assert_eq!(again.last_stop_reason.as_deref(), Some("end_turn"));

    // Another harness cannot reopen the first one's session; the mode stays.
    let moved = store.open_harness_thread(&id, "other", 50).unwrap();
    assert_eq!(moved.harness_id, "other");
    assert!(moved.acp_session_id.is_none());
    assert_eq!(moved.permission_mode, "auto");

    // The session id is the harness's: it is never serialized to a client.
    store
        .record_harness_turn(&id, Some("sess-2"), "cancelled", 60)
        .unwrap();
    let shown = serde_json::to_string(&store.harness_thread(&id).unwrap().unwrap()).unwrap();
    assert!(!shown.contains("sess-2") && !shown.contains("acp_session_id"));
}

#[test]
fn what_is_not_a_thread_or_a_mode_is_refused() {
    let path = Database::new();
    let mut store = path.open();
    let id = thread(&mut store);
    assert!(matches!(
        store.open_harness_thread("chat-0000000000000000", "coder", 1),
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.open_harness_thread(&id, "no good", 1),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        store.set_harness_mode(&id, Mode::Plan, 1),
        Err(Error::NotFound)
    ));
    store.open_harness_thread(&id, "coder", 1).unwrap();
    assert!(
        raw(&path)
            .execute(
                "UPDATE chat_harness_sessions SET permission_mode='always' WHERE session_id=?1",
                [&id],
            )
            .is_err()
    );
    for (text, mode) in [
        ("plan", Mode::Plan),
        ("manual", Mode::Manual),
        ("auto", Mode::Auto),
        ("full_access", Mode::FullAccess),
    ] {
        assert_eq!(Mode::parse(text).unwrap(), mode);
        assert_eq!(mode.as_str(), text);
    }
    assert!(Mode::parse("always").is_none());
}

#[test]
fn a_reply_is_scrubbed_and_stored_where_a_persons_message_is_refused() {
    let path = Database::new();
    let mut store = path.open();
    let id = thread(&mut store);
    let key = format!("sk-{}", "x1Y2".repeat(6));
    let text = format!("the key is {key} and \u{1b}[31mthis\u{1b}[0m is task-1");

    assert!(store.insert_chat_message(&id, reply(&text)).is_err());

    let stored = store.insert_harness_reply(&id, reply(&text)).unwrap();
    assert_eq!(stored.role, "assistant");
    assert_eq!(stored.content, "the key is [redacted] and this is task-1");
    assert_eq!(stored.trace_nodes[0].kind, "harness_tool");

    let long = store
        .insert_harness_reply(&id, reply(&"word ".repeat(8_000)))
        .unwrap();
    assert!(long.content.len() <= reddington::studio_chat::MAX_CONTENT);
    assert!(
        long.content
            .ends_with("[reply cut: it was longer than a chat message holds]")
    );

    let empty = store.insert_harness_reply(&id, reply(" \n")).unwrap();
    assert_eq!(empty.content, "(the harness ended the turn without text)");

    let bytes = std::fs::read(path.0.join("ledger.sqlite")).unwrap();
    assert!(
        !bytes
            .windows(key.len())
            .any(|window| window == key.as_bytes())
    );
}

#[test]
fn a_threads_sandbox_follows_the_thread_and_not_the_rule_for_runs() {
    let path = Database::new();
    let mut store = path.open();
    let kept = thread(&mut store);
    let idle = thread(&mut store);
    let gone = thread(&mut store);
    for (key, used) in [(&kept, 9 * DAY), (&idle, DAY), (&gone, 9 * DAY)] {
        store.open_harness_thread(key, "coder", used).unwrap();
        store
            .open_sandbox(key, "default", None, Level::None, used)
            .unwrap();
    }
    store
        .open_sandbox("run-7", "default", Some(7), Level::None, DAY)
        .unwrap();

    // The rule for runs never takes a thread's sandbox, however old.
    let runs: Vec<String> = store
        .idle_sandboxes(10 * DAY, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.session_key)
        .collect();
    assert_eq!(runs, ["run-7"]);

    // Nothing is stale while every thread exists and was used recently.
    assert!(store.stale_chat_sandboxes(DAY, 10).unwrap().is_empty());

    // Deleting the thread drops its harness state; its sandbox is then owed a removal.
    store.delete_chat_session(&gone).unwrap();
    assert!(store.harness_thread(&gone).unwrap().is_none());
    let stale: Vec<String> = store
        .stale_chat_sandboxes(5 * DAY, 10)
        .unwrap()
        .into_iter()
        .map(|row| row.session_key)
        .collect();
    assert_eq!(stale, [idle.clone(), gone.clone()]);
    assert!(stale.iter().all(|key| key.starts_with("chat-")));
    assert_eq!(store.stale_chat_sandboxes(5 * DAY, 1).unwrap().len(), 1);

    // Harness state whose thread vanished another way is dropped by the same pass.
    raw(&path)
        .execute("DELETE FROM chat_sessions WHERE id=?1", [&idle])
        .unwrap();
    store.stale_chat_sandboxes(0, 10).unwrap();
    assert!(store.harness_thread(&idle).unwrap().is_none());
    assert!(store.harness_thread(&kept).unwrap().is_some());
}

#[test]
fn a_version_64_database_is_upgraded_in_place() {
    let path = Database::new();
    drop(path.open());
    raw(&path)
        .execute_batch("DROP TABLE chat_harness_sessions; PRAGMA user_version=64;")
        .unwrap();
    let mut store = path.open();
    let version: i64 = raw(&path)
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, super::CURRENT_SCHEMA_VERSION);
    let id = thread(&mut store);
    store.open_harness_thread(&id, "coder", 1).unwrap();
}

#[test]
fn explicit_child_threads_are_empty_bounded_and_keep_the_workspace() {
    let path = Database::new();
    let mut store = path.open();
    for id in ["child-acp-one", "child-acp-two"] {
        let draft = serde_json::from_value(json!({
            "id": id, "name": id, "kind": "acp", "classification": "standard",
            "locality": "local", "model_id": "coding", "harness": "fixture",
            "enabled": true
        }))
        .unwrap();
        store.create_model_provider(draft, "owner", 1).unwrap();
    }
    let parent = store
        .create_chat_session(ChatSessionDraft {
            title: Some("Parent".into()),
            provider_id: Some("child-acp-one".into()),
            system_prompt: Some("Private persona".into()),
            pinned: Some(true),
            ..ChatSessionDraft::default()
        })
        .unwrap();
    store
        .insert_chat_message(&parent.id, reply("Parent context"))
        .unwrap();
    let child = store
        .create_harness_child_thread(&parent.id, "child-acp-two", "Child")
        .unwrap();
    assert_eq!(child.parent_session_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(child.workspace_id, parent.workspace_id);
    assert_eq!(child.provider_id.as_deref(), Some("child-acp-two"));
    assert!(!child.pinned);
    assert!(child.system_prompt.is_none());
    assert!(child.forked_from_message_id.is_none());
    assert!(store.list_chat_messages(&child.id).unwrap().is_empty());
    assert!(store.harness_thread(&child.id).unwrap().is_none());
    assert!(
        store
            .create_harness_child_thread(&child.id, "child-acp-one", "Nested")
            .is_err()
    );
    assert!(
        store
            .create_harness_child_thread(&parent.id, "llama-local", "Not ACP")
            .is_err()
    );
    for _ in 0..7 {
        store
            .create_harness_child_thread(&parent.id, "child-acp-one", "Child")
            .unwrap();
    }
    assert_eq!(store.harness_child_threads(&parent.id).unwrap().len(), 8);
    assert!(matches!(
        store.create_harness_child_thread(&parent.id, "child-acp-one", "Overflow"),
        Err(Error::Conflict(_))
    ));
}
