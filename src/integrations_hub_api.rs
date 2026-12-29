//! Studio HTTP surface of the integrations hub: MCP preset catalog, API-spec
//! import, credential templates, OAuth2 connections, plugins, n8n conversion.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::credential_profiles::{CredentialDraft, CredentialProfile};
use reddington::integrations_hub::{self as hub, CREDENTIAL_TEMPLATES, MCP_PRESETS};
use reddington::mcp_connectors::{ConnectorDraft, ConnectorTransport};
use reddington::model::Error;
use reddington::oauth_connections::{self as oauth, OAuthDraft};
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    let small = || DefaultBodyLimit::max(16 * 1024);
    let large = || DefaultBodyLimit::max(hub::MAX_SPEC_BYTES + 64 * 1024);
    Router::new()
        .route("/api/integrations/mcp-catalog", get(mcp_catalog))
        .route(
            "/api/integrations/mcp-catalog/{id}/install",
            post(install_preset).layer(small()),
        )
        .route(
            "/api/integrations/mcp-connectors/{id}/discover",
            post(discover),
        )
        .route("/api/integrations/actions", get(actions))
        .route(
            "/api/integrations/import-spec",
            post(import_spec).layer(large()),
        )
        .route("/api/integrations/packages", get(packages))
        .route(
            "/api/integrations/packages/{id}",
            get(package).delete(remove_package),
        )
        .route(
            "/api/integrations/credential-templates",
            get(credential_templates),
        )
        .route(
            "/api/integrations/credential-templates/{id}/apply",
            post(apply_template).layer(small()),
        )
        .route(
            "/api/integrations/oauth",
            get(oauth_list).post(oauth_create).layer(small()),
        )
        .route(
            "/api/integrations/oauth/{id}",
            get(oauth_read).delete(oauth_remove),
        )
        .route(
            "/api/integrations/oauth/{id}/authorize",
            post(oauth_authorize).layer(small()),
        )
        .route("/api/integrations/oauth/{id}/refresh", post(oauth_refresh))
        .route(
            "/api/integrations/plugins",
            get(plugins).post(install_plugin).layer(large()),
        )
        .route(
            "/api/integrations/plugins/validate",
            post(validate_plugin).layer(large()),
        )
        .route(
            "/api/integrations/plugins/{id}",
            get(plugin)
                .patch(toggle_plugin)
                .delete(remove_plugin)
                .layer(small()),
        )
        .route(
            "/api/integrations/curl/import",
            post(import_curl).layer(DefaultBodyLimit::max(4 * CURL_COMMAND + 1024)),
        )
        .route(
            "/api/integrations/n8n/convert",
            post(convert_n8n).layer(large()),
        )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() || !reddington::model::valid_id(access.actor()) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn text<'a>(body: &'a Value, key: &str) -> Option<&'a str> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn query_value(raw: Option<&str>, name: &str) -> Option<String> {
    raw?.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' if value.is_char_boundary(index + 1)
                && value.get(index + 1..index + 3).is_some() =>
            {
                match u8::from_str_radix(&value[index + 1..index + 3], 16) {
                    Ok(byte) => {
                        out.push(byte);
                        index += 3;
                        continue;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            other => out.push(other),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --- MCP catalog -----------------------------------------------------------

async fn mcp_catalog(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let (connectors, actions) = db(store, |store| {
        Ok((
            store.list_mcp_connectors(&Default::default())?,
            store.integration_actions()?,
        ))
    })
    .await?;
    let presets: Vec<Value> = MCP_PRESETS
        .iter()
        .map(|preset| {
            let installed = connectors
                .iter()
                .find(|connector| connector.id == preset.id);
            let tools: Vec<&Value> = actions
                .iter()
                .filter(|action| {
                    action["node"]["mcp_tool"]["connector_id"].as_str() == Some(preset.id)
                })
                .collect();
            let mut entry = serde_json::to_value(preset).unwrap_or_default();
            entry["installed"] = json!(installed.is_some());
            entry["ready"] = json!(preset.endpoint.is_some() || preset.command.is_some());
            entry["secret_configured"] = json!(installed.is_some_and(|c| c.secret_configured));
            entry["tools"] = json!(tools);
            entry
        })
        .collect();
    Ok(Json(json!({
        "presets": presets,
        "stdio_enabled": reddington::workflow_mcp_tool::stdio_enabled(),
        "note": "Presets are editable templates that have not been verified against each vendor: confirm the endpoint or command before use.",
    })))
}

async fn install_preset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    let preset = hub::mcp_preset(&id).ok_or(Error::NotFound)?;
    let body = body.map(|Json(body)| body).unwrap_or(json!({}));
    reddington::credential_profiles::reject_raw_secret_fields(&body)?;
    let endpoint = text(&body, "endpoint").or(preset.endpoint);
    let command = text(&body, "command").or(preset.command);
    // An explicit endpoint or command picks the transport; otherwise the preset's.
    let transport = match (text(&body, "endpoint"), text(&body, "command")) {
        (Some(_), None) => ConnectorTransport::Http,
        (None, Some(_)) => ConnectorTransport::Stdio,
        _ if preset.transport == "http" => ConnectorTransport::Http,
        _ => ConnectorTransport::Stdio,
    };
    let draft = ConnectorDraft {
        id: text(&body, "id").unwrap_or(preset.id).to_owned(),
        name: text(&body, "name").unwrap_or(preset.name).to_owned(),
        transport,
        endpoint: (transport == ConnectorTransport::Http)
            .then(|| endpoint.map(str::to_owned))
            .flatten(),
        command: (transport == ConnectorTransport::Stdio)
            .then(|| command.map(str::to_owned))
            .flatten(),
        api_key_env: text(&body, "api_key_env")
            .or(preset.api_key_env)
            .map(str::to_owned),
        tags: vec![preset.category.to_owned(), "catalog".to_owned()],
        enabled: true,
    };
    draft.validate().map_err(|error| match error {
        Error::Invalid(message) if endpoint.is_none() && command.is_none() => {
            Error::Invalid(format!(
                "{message}: this preset has no reference server, so send `endpoint` or `command`"
            ))
        }
        other => other,
    })?;
    let connector = db(store.clone(), move |store| {
        store.create_mcp_connector(draft, now_ms())
    })
    .await?;
    let discovery = if body.get("discover").and_then(Value::as_bool) == Some(false) {
        json!({ "skipped": true })
    } else {
        match discover_tools(store, connector.id.clone()).await {
            Ok(found) => found,
            Err(error) => json!({ "error": error.to_string() }),
        }
    };
    Ok((
        StatusCode::CREATED,
        Json(json!({ "connector": connector, "discovery": discovery })),
    ))
}

/// Runs `tools/list` against the connector and stores what it finds so the
/// tools show up as node actions and in the agent tool bridge.
async fn discover_tools(store: Store, id: String) -> Result<Value, Error> {
    let lookup = id.clone();
    let connector = db(store.clone(), move |store| store.mcp_connector(&lookup))
        .await
        .map_err(|error| error.0)?;
    let call = reddington::workflow_mcp_tool::resolve(
        &connector,
        None,
        &Default::default(),
        &Default::default(),
    )?;
    let reply = reddington::workflow_mcp_tool::dispatch(&call)
        .await
        .map_err(|failure| Error::Invalid(format!("{}: {}", failure.kind, failure.message)))?;
    let output =
        reddington::workflow_mcp_tool::apply_reply(Default::default(), &call, &reply, false)
            .map_err(|failure| Error::Invalid(failure.message))?;
    let tools = output
        .get("mcp_tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let listed = tools.clone();
    let saved = db(store, move |store| {
        store.save_connector_tools(&id, &listed, now_ms())
    })
    .await
    .map_err(|error| error.0)?;
    Ok(json!({ "connector_id": connector.id, "saved": saved, "tools": tools }))
}

async fn discover(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    Ok(Json(discover_tools(store, id).await?))
}

async fn actions(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let actions = db(store, |store| store.integration_actions()).await?;
    Ok(Json(json!({ "actions": actions })))
}

// --- Spec import -----------------------------------------------------------

async fn import_spec(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(raw): Json<Box<serde_json::value::RawValue>>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    let body = hub::parse_unique_json(raw.get())?;
    // Where a spec that names its server as a path, or not at all, is served
    // from: the `base_url` sent with it, else the address it came from.
    let mut origin = text(&body, "base_url").map(str::to_owned);
    let spec = match (
        body.get("spec").filter(|spec| !spec.is_null()),
        text(&body, "url"),
    ) {
        (Some(spec), None) => spec.clone(),
        (None, Some(url)) => {
            origin = origin.or_else(|| {
                let (scheme, rest) = url.split_once("://")?;
                let authority = rest.split(['/', '?', '#']).next()?;
                Some(format!("{scheme}://{authority}"))
            });
            hub::fetch_spec(url).await?
        }
        _ => {
            return Err(Error::Invalid("send either `spec` (JSON or YAML) or `url`".into()).into());
        }
    };
    let package = hub::import_spec(text(&body, "name"), &spec, origin.as_deref())?;
    let save = body.get("save").and_then(Value::as_bool) != Some(false);
    let stored = package.clone();
    if save {
        db(store, move |store| {
            store.save_integration_package(&stored, now_ms())
        })
        .await?;
    }
    let mut reply = serde_json::to_value(&package).unwrap_or_default();
    reply["saved"] = json!(save);
    reply["operation_count"] = json!(package.operations.len());
    Ok((
        if save {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        },
        Json(reply),
    ))
}

async fn packages(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let packages = db(store, |store| store.list_integration_packages(false)).await?;
    Ok(Json(json!({ "packages": packages })))
}

async fn package(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let found = db(store, move |store| {
        store
            .list_integration_packages(true)?
            .into_iter()
            .find(|package| package["id"].as_str() == Some(id.as_str()))
            .ok_or(Error::NotFound)
    })
    .await?;
    Ok(Json(found))
}

async fn remove_package(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_integration_package(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- Credential templates --------------------------------------------------

async fn credential_templates(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let templates: Vec<Value> = CREDENTIAL_TEMPLATES
        .iter()
        .map(|template| {
            let mut entry = serde_json::to_value(template).unwrap_or_default();
            entry["env_present"] =
                json!(std::env::var_os(template.env_var_name).is_some_and(|v| !v.is_empty()));
            entry["profile_ready"] = json!(template.kind != "connection_env");
            entry
        })
        .collect();
    Ok(Json(json!({
        "templates": templates,
        "note": "Templates are starting points that have not been verified against each vendor: confirm headers and base URLs in the vendor docs.",
    })))
}

async fn apply_template(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    body: Option<Json<Value>>,
) -> ApiResult<(StatusCode, Json<CredentialProfile>)> {
    operator(&access, &identity)?;
    let template = hub::credential_template(&id).ok_or(Error::NotFound)?;
    if template.kind == "connection_env" {
        return Err(Error::Invalid(format!(
            "{} is not an HTTP API: keep its connection string in {} and connect through an MCP server",
            template.name, template.env_var_name
        ))
        .into());
    }
    let body = body.map(|Json(body)| body).unwrap_or(json!({}));
    reddington::credential_profiles::reject_raw_secret_fields(&body)?;
    let own = |key: &str| text(&body, key).map(str::to_owned);
    let draft = CredentialDraft {
        id: Some(own("id").unwrap_or_else(|| template.id.to_owned())),
        workspace_id: own("workspace_id"),
        name: own("name").unwrap_or_else(|| template.name.to_owned()),
        kind: template.kind.to_owned(),
        header_name: Some(template.header_name.to_owned()),
        prefix: Some(template.prefix.to_owned()),
        env_var_name: own("env_var_name").unwrap_or_else(|| template.env_var_name.to_owned()),
        secondary_env_var_name: own("secondary_env_var_name")
            .or_else(|| template.secondary_env_var_name.map(str::to_owned)),
        base_url: own("base_url").or_else(|| template.base_url.map(str::to_owned)),
        notes: Some(
            format!("From the {} template. {}", template.name, template.notes)
                .trim()
                .to_owned(),
        ),
    };
    let created = db(store, move |store| store.create_credential_profile(draft)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

// --- OAuth2 ----------------------------------------------------------------

fn oauth_view(connection: &oauth::OAuthConnection) -> Value {
    let mut view = serde_json::to_value(connection).unwrap_or_default();
    view["status"] = oauth::status(connection);
    view
}

async fn oauth_list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let connections = db(store, |store| store.list_oauth_connections()).await?;
    Ok(Json(
        json!({ "connections": connections.iter().map(oauth_view).collect::<Vec<_>>() }),
    ))
}

async fn oauth_create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    reddington::credential_profiles::reject_raw_secret_fields(&body)?;
    let draft: OAuthDraft = serde_json::from_value(body)
        .map_err(|_| Error::Invalid("invalid OAuth connection payload: send environment variable names, never secret values".into()))?;
    let created = db(store, move |store| {
        store.create_oauth_connection(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(oauth_view(&created))))
}

async fn oauth_read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let connection = db(store, move |store| store.oauth_connection(&id)).await?;
    Ok(Json(oauth_view(&connection)))
}

async fn oauth_remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_oauth_connection(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn oauth_authorize(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Option<Json<Value>>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let body = body.map(|Json(body)| body).unwrap_or(json!({}));
    let redirect_uri = match text(&body, "redirect_uri") {
        Some(uri) => uri.to_owned(),
        None => {
            let host = headers
                .get(header::HOST)
                .and_then(|value| value.to_str().ok())
                .filter(|host| {
                    host.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
                })
                .ok_or_else(|| Error::Invalid("send `redirect_uri`".into()))?;
            format!("http://{host}/api/integrations/oauth/callback")
        }
    };
    if !(redirect_uri.starts_with("https://") || redirect_uri.starts_with("http://"))
        || redirect_uri.len() > 512
    {
        return Err(Error::Invalid("invalid redirect_uri".into()).into());
    }
    let connection = db(store, move |store| store.oauth_connection(&id)).await?;
    let authorize_url = oauth::begin_authorization(&connection, &redirect_uri)?;
    Ok(Json(
        json!({ "authorize_url": authorize_url, "redirect_uri": redirect_uri, "expires_in": 600 }),
    ))
}

/// The provider redirects the operator's browser here. The unguessable
/// `state` issued by `authorize` is what ties the code to a connection.
/// Where the provider sends the browser back. It arrives as a plain page
/// load, without the Studio's session, so it cannot sit behind sign-in: what
/// admits it is the one-time `state` that only the browser which started the
/// authorization was given.
pub fn public_routes() -> Router<Store> {
    Router::new().route("/api/integrations/oauth/callback", get(oauth_callback))
}

async fn oauth_callback(RawQuery(query): RawQuery) -> (StatusCode, Html<String>) {
    let page = |status: StatusCode, title: &str, detail: &str| {
        let escape = |text: &str| {
            text.replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        };
        (
            status,
            Html(format!(
                "<!doctype html><meta charset=\"utf-8\"><title>Reddington OAuth2</title><body style=\"font:15px system-ui;margin:3rem\"><h1>{}</h1><p>{}</p><p>You can close this tab and return to the Studio.</p></body>",
                escape(title),
                escape(detail)
            )),
        )
    };
    let query = query.as_deref();
    if let Some(error) = query_value(query, "error") {
        let code: String = error
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(60)
            .collect();
        return page(
            StatusCode::BAD_REQUEST,
            "Authorization was not granted",
            &code,
        );
    }
    let (Some(state), Some(code)) = (query_value(query, "state"), query_value(query, "code"))
    else {
        return page(
            StatusCode::BAD_REQUEST,
            "Authorization failed",
            "missing state or code",
        );
    };
    match oauth::complete_authorization(&state, &code).await {
        Ok(id) => page(
            StatusCode::OK,
            "Connection authorized",
            &format!("OAuth2 connection `{id}` is ready."),
        ),
        Err(error) => page(
            StatusCode::BAD_REQUEST,
            "Authorization failed",
            &error.to_string(),
        ),
    }
}

async fn oauth_refresh(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let connection = db(store, move |store| store.oauth_connection(&id)).await?;
    oauth::ensure_token(&connection, true).await?;
    Ok(Json(oauth_view(&connection)))
}

// --- Plugins ---------------------------------------------------------------

async fn plugins(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let plugins = db(store, |store| store.list_plugins()).await?;
    Ok(Json(
        json!({ "plugins": plugins, "manifest_version": 1, "operation_types": ["http", "mcp", "script"] }),
    ))
}

async fn validate_plugin(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(manifest): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    Ok(Json(match hub::validate_manifest(&manifest) {
        Ok(normalised) => json!({ "valid": true, "manifest": normalised }),
        Err(error) => json!({ "valid": false, "error": error.to_string() }),
    }))
}

async fn install_plugin(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(manifest): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    let installed = db(store, move |store| {
        store.install_plugin(&manifest, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(installed)))
}

async fn plugin(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.plugin(&id)).await?))
}

async fn toggle_plugin(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::Invalid("send `enabled` as true or false".into()))?;
    Ok(Json(
        db(store, move |store| {
            store.set_plugin_enabled(&id, enabled, now_ms())
        })
        .await?,
    ))
}

async fn remove_plugin(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.remove_plugin(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

// --- curl ------------------------------------------------------------------

/// The longest command read. Its JSON form can be several times as long.
const CURL_COMMAND: usize = reddington::curl_import::MAX_COMMAND;

/// A pasted `curl` command as the fields of an HTTP node. Nothing is stored
/// and nothing is logged: the command may hold a credential, and the answer
/// names what was left out without repeating it.
async fn import_curl(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let command = body
        .get("command")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid("command must be the text of a curl command".into()))?;
    Ok(Json(reddington::curl_import::import(command)?))
}

// --- n8n -------------------------------------------------------------------

async fn convert_n8n(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(raw): Json<Box<serde_json::value::RawValue>>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let body = hub::parse_unique_json(raw.get())?;
    let decoded = hub::decode_n8n_source(body.get("workflow").unwrap_or(&body))?;
    let source = decoded.as_ref();
    // The providers an AI node of the export may point at: the one asked
    // for, or the one here that serves the model n8n used.
    let chosen = text(&body, "model_provider_id").map(str::to_owned);
    let models = db(store.clone(), move |store| {
        let known = store.list_model_providers()?;
        if let Some(chosen) = &chosen
            && !known.iter().any(|provider| &provider.id == chosen)
        {
            return Err(Error::Invalid(
                "model_provider_id names a model provider that does not exist".into(),
            ));
        }
        Ok(hub::N8nModels {
            chosen,
            known: known
                .into_iter()
                .filter(|provider| provider.enabled)
                .map(|provider| (provider.id, provider.model_id))
                .collect(),
        })
    })
    .await?;
    let mut converted = hub::convert_n8n_with(source, &models)?;
    if let Some(id) = text(&body, "workflow_id") {
        converted["workflow"]["id"] = json!(id);
    }
    converted["bundle"] =
        json!({ "format": "reddington.workflow", "workflow": converted["workflow"] });
    let save = body.get("save").and_then(Value::as_bool) == Some(true);
    if save {
        if converted["report"]["valid"] != json!(true) {
            return Err(Error::Invalid(format!(
                "the converted workflow is not valid yet: {}",
                converted["report"]["validation_error"]
                    .as_str()
                    .unwrap_or("see the report")
            ))
            .into());
        }
        let request = serde_json::from_value(json!({ "bundle": converted["bundle"] }))
            .map_err(|_| Error::Invalid("converted workflow could not be imported".into()))?;
        let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
        let revision = db(store, move |store| {
            let revision = store.import_workflow(request)?;
            if revision.revision == 1 {
                store.assign_workflow_workspace(&revision.workflow.id, &workspace_id)?;
            }
            Ok(revision)
        })
        .await?;
        converted["saved"] =
            json!({ "workflow_id": revision.workflow.id, "revision": revision.revision });
    }
    Ok(Json(converted))
}
