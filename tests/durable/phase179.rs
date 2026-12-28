use super::*;
use reddington::studio_triggers::TriggerRegisterRequest;
use reddington::workspace_routines::RoutineDraft;

#[test]
fn native_schedule_list_is_read_only_and_fenced_to_the_run_workflow() {
    let path = Database::new();
    let mut store = path.open();
    publish(&mut store, 7, None);
    store
        .create_studio_workspace(
            serde_json::from_value(json!({"id":"other-space","name":"Other"})).unwrap(),
            1,
        )
        .unwrap();
    let run = store.submit(admission(None), 10).unwrap();
    assert_eq!(
        store.agent_schedule_list(run.run_id, "default", 5).unwrap()["schedules"],
        json!([])
    );
    let registration = store
        .register_trigger(
            serde_json::from_value::<TriggerRegisterRequest>(json!({
                "workflow_id":"demo","node_id":"start","trigger_type":"schedule",
                "schedule_expr":"interval:60","enabled":false
            }))
            .unwrap(),
            20,
        )
        .unwrap();
    store
        .create_workspace_routine(
            serde_json::from_value::<RoutineDraft>(json!({
                "id":"routine-visible","name":"Schedule","workflow_id":"demo",
                "trigger":{"trigger_type":"schedule","schedule":"@every 1m"},
                "enabled":false,"permission_mode":"full_access",
                "input":{"data":"not returned"}
            }))
            .unwrap(),
            30,
        )
        .unwrap();
    let first = store.agent_schedule_list(run.run_id, "default", 1).unwrap();
    assert_eq!(first["schedules"][0]["id"], "routine-visible");
    assert_eq!(first["truncated"], true);
    let all = store.agent_schedule_list(run.run_id, "default", 5).unwrap();
    assert_eq!(
        all,
        json!({
            "scope":"current_workflow_studio_schedules",
            "schedules":[
                {"source":"routine","id":"routine-visible","schedule":"@every 1m",
                 "enabled":false,"next_ms":null,"last_ms":null},
                {"source":"trigger","id":registration.id,"schedule":"interval:60",
                 "enabled":false,"next_ms":null,"last_ms":null}
            ],
            "truncated":false
        })
    );
    assert!(
        store
            .agent_schedule_list(run.run_id, "other-space", 5)
            .is_err()
    );
    assert!(
        store
            .agent_schedule_list(run.run_id, "default", 11)
            .is_err()
    );
    let db = rusqlite::Connection::open(path.0.join("ledger.sqlite")).unwrap();
    db.execute(
        "UPDATE workspace_routines SET workspace_id='other-space' WHERE id='routine-visible'",
        [],
    )
    .unwrap();
    let scoped = store.agent_schedule_list(run.run_id, "default", 5).unwrap();
    assert_eq!(scoped["schedules"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["schedules"][0]["source"], "trigger");
    store
        .assign_workflow_workspace("demo", "other-space")
        .unwrap();
    assert!(store.agent_schedule_list(run.run_id, "default", 5).is_err());
    let count: i64 = db
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}
