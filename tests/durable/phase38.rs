use super::Database;
use reddington::skill_registry::{PreferredModelClass, SkillDraft};
use serde_json::json;

#[test]
fn agent_memory_is_scoped_bounded_and_refuses_secrets() {
    let database = Database::new();
    let mut store = database.open();
    store
        .agent_memory_write("default", "writer", "tone", "be brief", 10)
        .unwrap();
    let replaced = store
        .agent_memory_write("default", "writer", "tone", "be very brief", 20)
        .unwrap();
    assert_eq!((replaced.created_at, replaced.updated_at), (10, 20));
    store
        .agent_memory_write("default", "writer", "style_100%", "plain words", 30)
        .unwrap();
    store
        .agent_memory_write("default", "editor", "tone", "formal", 40)
        .unwrap();

    // Another agent or workspace never sees these memories.
    assert!(
        store
            .agent_memory_read("default", "editor", "style_100%")
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .agent_memory_read("other", "writer", "tone")
            .unwrap()
            .is_none()
    );
    let found = store
        .agent_memory_search("default", Some("writer"), Some("BRIEF"), 10)
        .unwrap();
    assert_eq!(found.len(), 1);
    // LIKE wildcards in the query are literal.
    assert!(
        store
            .agent_memory_search("default", Some("writer"), Some("%"), 10)
            .unwrap()
            .len()
            == 1
    );
    assert_eq!(
        store
            .agent_memory_search("default", None, None, 10)
            .unwrap()
            .len(),
        3
    );
    let context = store.agent_memory_context("default", "writer").unwrap();
    assert_eq!(
        context[0],
        ("style_100%".to_owned(), "plain words".to_owned())
    );

    let secret = "sk-abcdefghijklmnopqrstuvwxyz123456";
    assert!(
        store
            .agent_memory_write("default", "writer", "key", secret, 50)
            .is_err()
    );
    assert!(
        store
            .agent_memory_write("default", "bad scope", "key", "v", 50)
            .is_err()
    );
    assert!(
        store
            .agent_memory_write("default", "writer", "", "v", 50)
            .is_err()
    );
    assert!(
        store
            .agent_memory_delete("default", "writer", "tone")
            .unwrap()
    );
    assert!(
        !store
            .agent_memory_delete("default", "writer", "tone")
            .unwrap()
    );

    for index in 0..reddington::agent_memory::MAX_MEMORIES_PER_AGENT {
        let _ = store.agent_memory_write("default", "hoarder", &format!("k{index}"), "v", 60);
    }
    assert!(
        store
            .agent_memory_write("default", "hoarder", "one-more", "v", 61)
            .is_err()
    );
    assert!(
        store
            .agent_memory_write("default", "hoarder", "k0", "updated", 62)
            .is_ok()
    );
}

#[test]
fn skills_are_versioned_and_roll_back() {
    let database = Database::new();
    let mut store = database.open();
    let arguments = |value: serde_json::Value| value.as_object().unwrap().clone();
    let created = store
        .agent_skill_save(
            &arguments(
                json!({"id": "brief", "name": "Brief", "prompt_template": "Write a brief."}),
            ),
            true,
            "agent:writer",
            10,
        )
        .unwrap();
    assert_eq!(created["version"], json!(1));
    let updated = store
        .agent_skill_save(
            &arguments(json!({"id": "brief", "prompt_template": "Write a SHORT brief.", "note": "tighter"})),
            false,
            "agent:writer",
            20,
        )
        .unwrap();
    assert_eq!(updated["version"], json!(2));
    assert_eq!(store.studio_skill("brief").unwrap().name, "Brief");

    let (skill, recorded) = store.rollback_skill("brief", 1, "operator", 30).unwrap();
    assert_eq!(skill.prompt_template, "Write a brief.");
    assert_eq!(
        (recorded.version, recorded.note.as_deref()),
        (3, Some("rollback to v1"))
    );
    let versions = store.list_skill_versions("brief").unwrap();
    assert_eq!(
        versions.iter().map(|v| v.version).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
    assert_eq!(
        versions[1].snapshot["prompt_template"],
        json!("Write a SHORT brief.")
    );

    assert!(store.rollback_skill("brief", 9, "operator", 40).is_err());
    assert!(
        store
            .agent_skill_save(
                &arguments(json!({"id": "brief", "name": "x", "prompt_template": "y"})),
                true,
                "a",
                50
            )
            .is_err()
    );
    assert!(
        store
            .agent_skill_save(
                &arguments(json!({"id": "missing", "name": "x"})),
                false,
                "a",
                50
            )
            .is_err()
    );
    let leak = json!({"id": "leak", "name": "Leak", "prompt_template": "use sk-abcdefghijklmnopqrstuvwxyz123456"});
    assert!(
        store
            .agent_skill_save(&arguments(leak), true, "a", 60)
            .is_err()
    );

    // Skills made in the Studio get history too once snapshotted.
    store
        .create_studio_skill(
            SkillDraft {
                id: "manual".into(),
                name: "Manual".into(),
                description: String::new(),
                prompt_template: "By hand.".into(),
                tags: Vec::new(),
                preferred_model_class: PreferredModelClass::Standard,
                allowed_tool_ids: Vec::new(),
                enabled: true,
            },
            70,
        )
        .unwrap();
    assert_eq!(
        store
            .snapshot_skill_version("manual", "operator", None, 71)
            .unwrap()
            .version,
        1
    );
}

#[test]
fn explicit_skill_toggles_are_idempotent_and_recorded_atomically() {
    let database = Database::new();
    let mut store = database.open();
    let arguments = json!({
        "id": "switch",
        "name": "Switch",
        "prompt_template": "Write a short note."
    });
    store
        .agent_skill_save(arguments.as_object().unwrap(), true, "writer", 10)
        .unwrap();
    let disabled = store
        .set_studio_skill_enabled_recorded("switch", false, "operator", 20)
        .unwrap();
    assert!(!disabled.enabled);
    assert_eq!(disabled.updated_at, 20);
    assert_eq!(
        store
            .set_studio_skill_enabled_recorded("switch", false, "operator", 30)
            .unwrap(),
        disabled
    );
    let versions = store.list_skill_versions("switch").unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].note.as_deref(), Some("disabled"));
    assert_eq!(versions[0].author, "operator");
    assert_eq!(versions[0].snapshot["enabled"], json!(false));
    assert_eq!(versions[1].snapshot["enabled"], json!(true));

    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER refuse_skill_history BEFORE INSERT ON studio_skill_versions
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(
        store
            .set_studio_skill_enabled_recorded("switch", true, "operator", 40)
            .is_err()
    );
    assert_eq!(store.studio_skill("switch").unwrap(), disabled);
    assert_eq!(store.list_skill_versions("switch").unwrap().len(), 2);
    control
        .execute_batch("DROP TRIGGER refuse_skill_history")
        .unwrap();

    let (rolled, _) = store.rollback_skill("switch", 1, "operator", 50).unwrap();
    assert!(!rolled.enabled);
    let enabled = store
        .set_studio_skill_enabled_recorded("switch", true, "operator", 60)
        .unwrap();
    assert!(enabled.enabled);
    let versions = store.list_skill_versions("switch").unwrap();
    assert_eq!(versions.len(), 4);
    assert_eq!(versions[0].note.as_deref(), Some("enabled"));
    assert_eq!(versions[0].snapshot["enabled"], json!(true));
    assert_eq!(versions[1].note.as_deref(), Some("rollback to v1"));
    assert_eq!(versions[1].snapshot["enabled"], json!(false));
}

#[test]
fn skill_rollback_content_and_history_commit_together() {
    let database = Database::new();
    let mut store = database.open();
    for (create, prompt, now) in [
        (true, "First instructions.", 10),
        (false, "New instructions.", 20),
    ] {
        let arguments = json!({
            "id": "atomic-restore",
            "name": "Atomic restore",
            "prompt_template": prompt
        });
        store
            .agent_skill_save(arguments.as_object().unwrap(), create, "writer", now)
            .unwrap();
    }
    let current = store
        .set_studio_skill_enabled_recorded("atomic-restore", false, "operator", 30)
        .unwrap();
    let history = store.list_skill_versions("atomic-restore").unwrap();
    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    control
        .execute_batch(
            "CREATE TRIGGER refuse_rollback_history BEFORE INSERT ON studio_skill_versions
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
        )
        .unwrap();
    assert!(
        store
            .rollback_skill("atomic-restore", 1, "operator", 40)
            .is_err()
    );
    assert_eq!(store.studio_skill("atomic-restore").unwrap(), current);
    assert_eq!(
        store.list_skill_versions("atomic-restore").unwrap(),
        history
    );
    control
        .execute_batch("DROP TRIGGER refuse_rollback_history")
        .unwrap();
    let (restored, record) = store
        .rollback_skill("atomic-restore", 1, "operator", 50)
        .unwrap();
    assert!(!restored.enabled);
    assert_eq!(restored.prompt_template, "First instructions.");
    assert_eq!(record.version, 4);
    assert_eq!(record.note.as_deref(), Some("rollback to v1"));
    assert_eq!(record.snapshot, serde_json::to_value(&restored).unwrap());
    assert_eq!(store.studio_skill("atomic-restore").unwrap(), restored);
}

#[test]
fn agent_skill_create_and_edit_are_atomic_with_history() {
    let database = Database::new();
    let mut store = database.open();
    let draft = json!({
        "id": "atomic-save",
        "name": "Atomic save",
        "prompt_template": "Initial instructions.",
        "note": "creation"
    });
    let draft = draft.as_object().unwrap();
    let control = rusqlite::Connection::open(database.0.join("ledger.sqlite")).unwrap();
    let refuse = || {
        control
            .execute_batch(
                "CREATE TRIGGER refuse_agent_history BEFORE INSERT ON studio_skill_versions
                 BEGIN SELECT RAISE(ABORT,'fixture'); END;",
            )
            .unwrap();
    };
    let allow = || {
        control
            .execute_batch("DROP TRIGGER refuse_agent_history")
            .unwrap();
    };
    refuse();
    assert!(store.agent_skill_save(draft, true, "writer", 10).is_err());
    assert!(store.studio_skill("atomic-save").is_err());
    assert!(store.list_skill_versions("atomic-save").unwrap().is_empty());
    allow();
    assert_eq!(
        store.agent_skill_save(draft, true, "writer", 20).unwrap()["version"],
        json!(1)
    );
    let current = store
        .set_studio_skill_enabled_recorded("atomic-save", false, "operator", 30)
        .unwrap();
    let history = store.list_skill_versions("atomic-save").unwrap();
    let change = json!({
        "id": "atomic-save",
        "prompt_template": "Changed instructions.",
        "note": "agent edit"
    });
    let change = change.as_object().unwrap();
    refuse();
    assert!(store.agent_skill_save(change, false, "writer", 40).is_err());
    assert_eq!(store.studio_skill("atomic-save").unwrap(), current);
    assert_eq!(store.list_skill_versions("atomic-save").unwrap(), history);
    allow();
    assert_eq!(
        store.agent_skill_save(change, false, "writer", 50).unwrap()["version"],
        json!(3)
    );
    let saved = store.studio_skill("atomic-save").unwrap();
    assert!(!saved.enabled);
    assert_eq!(saved.prompt_template, "Changed instructions.");
    let head = store.skill_version("atomic-save", 3).unwrap();
    assert_eq!(head.note.as_deref(), Some("agent edit"));
    assert_eq!(head.snapshot, serde_json::to_value(&saved).unwrap());
}
