//! Studio HTTP admission for the MCP connector registry and health checks.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::mcp_connectors::{
    ConnectorCheck, ConnectorDraft, ConnectorQuery, ConnectorUpdate, McpConnector,
};
use reddington::model::Error;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/mcp-connectors",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/mcp-connectors/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/mcp-connectors/{id}/check", post(check))
        .route("/api/mcp-connectors/{id}/tools", post(tools))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() {
        return Err(Error::Forbidden);
    }
    let actor = access.actor();
    if !reddington::model::valid_id(actor) {
        return Err(Error::Forbidden);
    }
    Ok(actor.to_owned())
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<McpConnector>>> {
    operator(&access, &identity)?;
    let query = parse_connector_query(query.as_deref());
    Ok(Json(
        db(store, move |store| store.list_mcp_connectors(&query)).await?,
    ))
}

fn parse_connector_query(raw: Option<&str>) -> ConnectorQuery {
    let mut query = ConnectorQuery::default();
    let Some(raw) = raw else {
        return query;
    };
    for pair in raw.split('&') {
        let mut parts = pair.splitn(2, '=');
        match (parts.next(), parts.next()) {
            (Some("q"), Some(value)) => query.q = Some(value.replace('+', " ")),
            (Some("enabled"), Some("true" | "1")) => query.enabled = Some(true),
            (Some("enabled"), Some("false" | "0")) => query.enabled = Some(false),
            _ => {}
        }
    }
    query
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<McpConnector>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.mcp_connector(&id)).await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<ConnectorDraft>,
) -> ApiResult<(StatusCode, Json<McpConnector>)> {
    operator(&access, &identity)?;
    draft.validate()?;
    let connector = db(store, move |store| {
        store.create_mcp_connector(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(connector)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<ConnectorUpdate>,
) -> ApiResult<Json<McpConnector>> {
    operator(&access, &identity)?;
    update.validate()?;
    Ok(Json(
        db(store, move |store| {
            store.update_mcp_connector(&id, update, now_ms())
        })
        .await?,
    ))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_mcp_connector(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn check(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<ConnectorCheck>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.check_mcp_connector(&id, now_ms())).await?,
    ))
}

/// Live `tools/list` discovery against the connector's MCP server.
async fn tools(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    let connector = db(store, move |store| store.mcp_connector(&id)).await?;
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
    Ok(Json(serde_json::json!({
        "connector_id": connector.id,
        "transport": connector.transport,
        "server": output.get("mcp_server"),
        "tools": output.get("mcp_tools"),
    })))
}
