use super::Database;
use reddington::model::Publication;
use reddington::ports::WorkflowStore;
use reddington::sqlite::SqliteStore;
use reddington::studio_packages::{ExportRequest, ImportPackage, digest, references};
use reddington::workspace_tables::CreateTableRequest;
use serde_json::{Value, json};

fn publish(store: &mut SqliteStore, workflow: Value) {
    store
        .publish(Publication {
            workflow: serde_json::from_value(workflow).unwrap(),
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
}

fn flow(id: &str, node: Value) -> Value {
    json!({
        "schema_version": 26, "id": id, "name": id, "permission_mode": "auto",
        "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, node],
        "edges": [{"from": "start", "from_port": "main", "to": "act", "to_port": "main"}]
    })
}

fn source() -> (Database, Value) {
    let database = Database::new();
    let mut store = database.open();
    publish(
        &mut store,
        flow(
            "child",
            json!({"id": "act", "kind": "set", "fields": {"done": true}}),
        ),
    );
    publish(
        &mut store,
        flow(
            "parent",
            json!({"id": "act", "kind": "subworkflow", "subworkflow": {"workflow_id": "child", "max_depth": 2}}),
        ),
    );
    store
        .create_model_provider(
            serde_json::from_value(json!({
                "id": "team-model", "name": "Team model", "kind": "openai_compatible",
                "classification": "abliterated", "locality": "cloud", "model_id": "team-1",
                "base_url": "https://models.example.com/v1", "api_key_env": "TEAM_MODEL_KEY", "enabled": true
            }))
            .unwrap(),
            "ana",
            50,
        )
        .unwrap();
    publish(
        &mut store,
        flow(
            "asks",
            json!({"id": "act", "kind": "llm", "model": {"provider_id": "team-model", "prompt": "Hi"}}),
        ),
    );
    store
        .create_workspace_table(
            &serde_json::from_value::<CreateTableRequest>(json!({
                "name": "leads", "columns": [{"name": "email", "type": "string"}]
            }))
            .unwrap(),
        )
        .unwrap();
    let request = ExportRequest {
        id: "kit".into(),
        name: "Kit".into(),
        workflow_ids: vec!["parent".into(), "asks".into()],
        table_names: vec!["leads".into()],
        include_dependencies: true,
        ..ExportRequest::default()
    };
    let package = store.export_package(&request, 100).unwrap();
    (database, package)
}

#[test]
fn export_follows_sub_workflows_and_names_what_it_needs() {
    let (database, package) = source();
    let ids: Vec<&str> = package["contents"]["workflows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["asks", "child", "parent"]);
    assert_eq!(package["contents"]["data_tables"][0]["name"], "leads");
    // The need keeps the model tier and location, and names the key variable without its value.
    let need = &package["requirements"]["providers"][0];
    assert_eq!(
        (
            &need["id"],
            &need["model_tier"],
            &need["location"],
            &need["api_key_env"]
        ),
        (
            &json!("team-model"),
            &json!("abliterated"),
            &json!("cloud"),
            &json!("TEAM_MODEL_KEY")
        )
    );
    assert!(
        package["env_template"]
            .as_str()
            .unwrap()
            .contains("TEAM_MODEL_KEY=\n")
    );
    assert_eq!(package["integrity"]["sha256"], digest(&package));
    assert_eq!(
        references(&package["contents"]["workflows"][2])
            .workflows
            .len(),
        1
    );

    let mut store = database.open();
    let alone = store
        .export_package(
            &ExportRequest {
                id: "solo".into(),
                name: "Solo".into(),
                workflow_ids: vec!["parent".into()],
                ..ExportRequest::default()
            },
            100,
        )
        .unwrap();
    // `ExportRequest::default()` leaves dependencies out: only the chosen workflow is packed.
    assert_eq!(alone["contents"]["workflows"].as_array().unwrap().len(), 1);
    assert!(
        store
            .export_package(
                &ExportRequest {
                    id: "none".into(),
                    name: "None".into(),
                    ..ExportRequest::default()
                },
                100
            )
            .is_err()
    );
    let unknown = ExportRequest {
        id: "bad".into(),
        name: "Bad".into(),
        workflow_ids: vec!["nope".into()],
        ..ExportRequest::default()
    };
    assert!(store.export_package(&unknown, 100).is_err());
}

#[test]
fn import_maps_providers_records_the_package_and_is_repeatable() {
    let (_source, package) = source();
    let database = Database::new();
    let mut store = database.open();
    let local = store
        .list_model_providers()
        .unwrap()
        .into_iter()
        .find(|provider| provider.enabled)
        .expect("a built-in provider")
        .id;

    let report = store.inspect_package(&package, None).unwrap();
    assert_eq!(report["ready"], false);
    // No abliterated cloud provider exists here, so nothing is suggested: the tier is never swapped silently.
    assert_eq!(report["requirements"]["providers"][0]["status"], "missing");
    assert_eq!(
        report["requirements"]["providers"][0]["suggested"],
        Value::Null
    );
    assert!(
        report["requirements"]["providers"][0]["all_local"]
            .as_array()
            .unwrap()
            .contains(&json!(local))
    );

    let request = |dry_run: bool, map: &[(&str, &str)]| ImportPackage {
        package: package.clone(),
        provider_map: map
            .iter()
            .map(|(from, to)| ((*from).to_owned(), (*to).to_owned()))
            .collect(),
        dry_run,
        ..ImportPackage::default()
    };
    let preview = store
        .import_package(request(true, &[]), "ana", 200)
        .unwrap();
    assert_eq!(preview["created"]["workflows"], 3);
    assert!(
        preview["blocking"][0]
            .as_str()
            .unwrap()
            .contains("team-model")
    );
    let refused = store
        .import_package(request(false, &[]), "ana", 200)
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("team-model") && refused.contains("map it"),
        "{refused}"
    );
    assert!(
        store.revision("parent", None).is_err(),
        "a dry run changes nothing"
    );
    assert!(store.list_installed_packages(None).unwrap().is_empty());

    assert!(
        store
            .import_package(
                request(false, &[("team-model", "no-such-provider")]),
                "ana",
                200
            )
            .is_err()
    );
    assert!(
        store
            .import_package(request(false, &[("other", local.as_str())]), "ana", 200)
            .is_err()
    );

    let done = store
        .import_package(
            request(false, &[("team-model", local.as_str())]),
            "ana",
            210,
        )
        .unwrap();
    assert_eq!(
        (
            done["created"]["workflows"].clone(),
            done["created"]["data_tables"].clone()
        ),
        (json!(3), json!(1))
    );
    let asks = serde_json::to_value(store.revision("asks", None).unwrap().workflow).unwrap();
    assert_eq!(asks["nodes"][1]["model"]["provider_id"], json!(local));
    let installed = store.list_installed_packages(None).unwrap();
    assert_eq!(
        (
            installed[0]["id"].clone(),
            installed[0]["installed_by"].clone()
        ),
        (json!("kit"), json!("ana"))
    );

    // Importing again keeps what is there, including the table and its rows.
    let again = store
        .import_package(
            request(false, &[("team-model", local.as_str())]),
            "bia",
            220,
        )
        .unwrap();
    assert_eq!(
        (
            again["skipped"]["workflows"].clone(),
            again["skipped"]["data_tables"].clone()
        ),
        (json!(3), json!(1))
    );
    assert_eq!(store.list_installed_packages(None).unwrap().len(), 1);
    assert_eq!(store.revision("asks", None).unwrap().revision, 1);

    let mut tampered = package.clone();
    tampered["contents"]["workflows"][0]["name"] = json!("patched");
    assert!(
        store
            .import_package(
                ImportPackage {
                    package: tampered,
                    ..ImportPackage::default()
                },
                "ana",
                230
            )
            .is_err()
    );

    store.forget_installed_package(None, "kit").unwrap();
    assert!(store.forget_installed_package(None, "kit").is_err());
    assert!(
        store.revision("parent", None).is_ok(),
        "forgetting a package keeps its workflows"
    );
}

#[test]
fn same_provider_id_does_not_bypass_package_class_or_enabled_checks() {
    let (_source, package) = source();
    for (tier, location, enabled, available) in [
        ("abliterated", "cloud", true, true),
        ("standard", "cloud", true, false),
        ("abliterated", "local", true, false),
        ("abliterated", "cloud", false, false),
    ] {
        let database = Database::new();
        let mut store = database.open();
        let base_url = if location == "cloud" {
            "https://models.example.com/v1"
        } else {
            "http://127.0.0.1:9999/v1"
        };
        store
            .create_model_provider(
                serde_json::from_value(json!({
                    "id": "team-model", "name": "Same ID", "kind": "openai_compatible",
                    "classification": tier, "locality": location, "model_id": "target",
                    "base_url": base_url,
                    "api_key_env": "TARGET_MODEL_KEY", "enabled": enabled
                }))
                .unwrap(),
                "ana",
                50,
            )
            .unwrap();
        let report = store.inspect_package(&package, None).unwrap();
        let need = &report["requirements"]["providers"][0];
        assert_eq!(need["status"] == "available", available, "{need}");
        assert_eq!(need["suggested"] == "team-model", available, "{need}");
        assert_eq!(
            need["all_local"]
                .as_array()
                .unwrap()
                .contains(&json!("team-model")),
            enabled
        );
        if !available {
            let request = ImportPackage {
                package: package.clone(),
                dry_run: true,
                ..ImportPackage::default()
            };
            let preview = store.import_package(request, "ana", 200).unwrap();
            assert_eq!(preview["blocking"].as_array().unwrap().len(), 1);
            assert!(store.list_installed_packages(None).unwrap().is_empty());
        }
    }
}
