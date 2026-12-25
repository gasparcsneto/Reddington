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
