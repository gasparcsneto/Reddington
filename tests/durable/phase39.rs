use super::Database;
use reddington::integrations_hub::import_spec;
use reddington::mcp_connectors::{ConnectorDraft, ConnectorTransport};
use reddington::oauth_connections::{OAuthDraft, status, token_env_name};
use serde_json::json;

#[test]
fn hub_actions_come_from_discovered_tools_packages_and_enabled_plugins() {
    let database = Database::new();
    let mut store = database.open();
    store
        .create_mcp_connector(
            ConnectorDraft {
                id: "files".into(),
                name: "Files".into(),
                transport: ConnectorTransport::Http,
                endpoint: Some("https://mcp.example.com/mcp".into()),
                command: None,
                api_key_env: None,
                tags: Vec::new(),
                enabled: true,
            },
            10,
        )
        .unwrap();
    let tools = [
        json!({"name": "search", "description": "Search files", "input_schema": {"type": "object"}}),
        json!({"description": "nameless tools are skipped"}),
    ];
    assert_eq!(store.save_connector_tools("files", &tools, 20).unwrap(), 1);
    assert!(store.save_connector_tools("missing", &tools, 20).is_err());

    let spec = json!({"openapi": "3.0.0", "info": {"title": "Orders"},
        "servers": [{"url": "https://orders.example.com"}],
        "paths": {"/orders": {"get": {"operationId": "listOrders"}}}});
    let package = import_spec(None, &spec, None).unwrap();
    store.save_integration_package(&package, 30).unwrap();
    store.save_integration_package(&package, 31).unwrap();
    assert_eq!(store.list_integration_packages(false).unwrap().len(), 1);

    let manifest = json!({"manifest_version": 1, "id": "shout", "name": "Shout", "version": "0.1.0",
        "operations": [{"id": "up", "type": "script", "script": {"script": "result = {'ok': True}"}}]});
    let plugin = store.install_plugin(&manifest, 40).unwrap();
    assert_eq!(plugin["enabled"], json!(true));
    assert!(
        store
            .install_plugin(&json!({"manifest_version": 1}), 41)
            .is_err()
    );

    let ids = |store: &reddington::sqlite::SqliteStore| -> Vec<String> {
        store
            .integration_actions()
            .unwrap()
            .iter()
            .map(|action| action["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        ids(&store),
        [
            "mcp:files:search",
            "api:orders:listorders-1",
            "plugin:shout:up"
        ]
    );
    store.set_plugin_enabled("shout", false, 50).unwrap();
    assert_eq!(ids(&store).len(), 2);
    store.remove_plugin("shout").unwrap();
    assert!(store.plugin("shout").is_err());
    store.delete_integration_package("orders").unwrap();
    assert!(store.delete_integration_package("orders").is_err());
    assert_eq!(ids(&store), ["mcp:files:search"]);
}

#[test]
fn oauth_connections_store_only_env_names_and_act_as_bearer_profiles() {
    let database = Database::new();
    let mut store = database.open();
    let draft = |id: &str| OAuthDraft {
        id: id.into(),
        name: "Google".into(),
        template_id: Some("gmail".into()),
        client_id_env: "GOOGLE_CLIENT_ID".into(),
        client_secret_env: Some("GOOGLE_CLIENT_SECRET".into()),
        ..OAuthDraft::default()
    };
    let created = store
        .create_oauth_connection(draft("google-main"), 10)
        .unwrap();
    assert_eq!(created.grant_type, "authorization_code");
    assert_eq!(created.token_url, "https://oauth2.googleapis.com/token");
    assert_eq!(
        created.authorize_url.as_deref(),
        Some("https://accounts.google.com/o/oauth2/v2/auth")
    );
    assert!(matches!(
        store.create_oauth_connection(draft("google-main"), 11),
        Err(reddington::model::Error::Conflict(_))
    ));

    let mut leaky = draft("leaky");
    leaky.client_secret_env = Some("GOCSPX-abcdefghijklmnopqrstuvwxyz".into());
    assert!(store.create_oauth_connection(leaky, 12).is_err());
    let mut no_oauth = draft("stripe-oauth");
    no_oauth.template_id = Some("stripe".into());
    assert!(store.create_oauth_connection(no_oauth, 12).is_err());
    let mut machine = draft("machine");
    machine.template_id = None;
    machine.grant_type = Some("client_credentials".into());
    machine.client_secret_env = None;
    machine.token_url = Some("https://id.example.com/token".into());
    assert!(store.create_oauth_connection(machine, 12).is_err());

    // A node references the connection like a bearer credential profile.
    let spec = store
        .credential_auth_spec("default", "google-main")
        .unwrap();
    assert_eq!(spec.env_var_name, token_env_name("google-main"));
    assert_eq!(
        (spec.header_name.as_str(), spec.prefix.as_str()),
        ("Authorization", "Bearer ")
    );
    let view = status(&created);
    assert_eq!(view["authorized"], json!(false));
    assert_eq!(view["renewable"], json!(false));
    assert!(reddington::oauth_connections::secret_value(&spec.env_var_name).is_none());

    assert_eq!(store.list_oauth_connections().unwrap().len(), 1);
    store.delete_oauth_connection("google-main").unwrap();
    assert!(store.oauth_connection("google-main").is_err());
    assert!(
        store
            .credential_auth_spec("default", "google-main")
            .is_err()
    );
}
