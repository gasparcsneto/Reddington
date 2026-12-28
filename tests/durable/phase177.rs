use super::*;
use reddington::studio_chat::ChatMessageInsert;

#[test]
fn workflow_chat_origin_is_atomic_and_not_inherited() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    let session = store
        .create_chat_session(
            serde_json::from_value(json!({"mode":"workflow","workflow_id":"demo"})).unwrap(),
        )
        .unwrap();
    let other = store
        .create_chat_session(
            serde_json::from_value(json!({"mode":"workflow","workflow_id":"demo"})).unwrap(),
        )
        .unwrap();
    let user = store
        .insert_chat_message(
            &session.id,
            ChatMessageInsert {
                role: "user".into(),
                content: "Run this workflow.".into(),
                provider_id: None,
                model_id: None,
                run_id: None,
                trace_nodes: Vec::new(),
                attachments: json!([]),
            },
        )
        .unwrap();
    let control = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    let runs = || {
        control
            .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    assert!(
        store
            .submit_chat_run(admission(None), &other.id, &user.id, "default", 100)
            .is_err()
    );
    assert_eq!(runs(), 0);
    control
        .execute_batch(
            "CREATE TRIGGER refuse_origin BEFORE INSERT ON chat_run_origins
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(
        store
            .submit_chat_run(admission(None), &session.id, &user.id, "default", 110)
            .is_err()
    );
    assert_eq!(runs(), 0);
    control.execute_batch("DROP TRIGGER refuse_origin").unwrap();
    let admitted = store
        .submit_chat_run(admission(None), &session.id, &user.id, "default", 120)
        .unwrap();
    let origin = store.chat_run_origin(admitted.run_id).unwrap().unwrap();
    assert_eq!(origin.session_id, session.id);
    assert_eq!(origin.user_message_id, user.id);
    assert_eq!(origin.workflow_id, "demo");
    assert_eq!(origin.workspace_id, "default");
    assert!(
        store
            .submit_chat_run(admission(None), &session.id, &user.id, "default", 130)
            .is_err()
    );
    assert_eq!(runs(), 1);
    let graph = store.submit(admission(None), 140).unwrap();
    assert!(store.chat_run_origin(graph.run_id).unwrap().is_none());
    store.cancel(admitted.run_id, 150).unwrap();
    let replay = store.replay(admitted.run_id, 160).unwrap();
    assert!(store.chat_run_origin(replay.run_id).unwrap().is_none());
    control
        .execute(
            "UPDATE chat_sessions SET mode='direct_model' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    assert!(store.chat_run_origin(admitted.run_id).unwrap().is_none());
    control
        .execute(
            "UPDATE chat_sessions SET mode='workflow' WHERE id=?1",
            [&session.id],
        )
        .unwrap();
    assert_eq!(
        store.chat_run_origin(admitted.run_id).unwrap(),
        Some(origin)
    );
    store.delete_chat_session(&session.id).unwrap();
    assert!(store.chat_run_origin(admitted.run_id).unwrap().is_none());
    assert_eq!(runs(), 3);
}
