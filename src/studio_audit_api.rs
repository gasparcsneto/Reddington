//! HTTP admission for the workspace audit log and activity feed.
use crate::identity::{self, Access};
use crate::{Store, db};
use axum::extract::{RawQuery, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_audit::{AuditQuery, events_to_csv};
use serde_json::json;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/audit", get(list_audit))
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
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
    Ok(())
}

async fn list_audit(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> Result<Response, crate::ApiError> {
    operator(&access, &identity)?;
    let format = crate::studio_live_api::query_value(query.as_deref(), "format")
        .unwrap_or_else(|| "json".into());
    let parsed = AuditQuery {
        workspace_id: crate::studio_live_api::query_value(query.as_deref(), "workspace_id"),
        entity_type: crate::studio_live_api::query_value(query.as_deref(), "entity_type"),
        action: crate::studio_live_api::query_value(query.as_deref(), "action"),
        q: crate::studio_live_api::query_value(query.as_deref(), "q"),
        actor: crate::studio_live_api::query_value(query.as_deref(), "actor"),
        limit: crate::studio_live_api::query_value(query.as_deref(), "limit")
            .and_then(|value| value.parse().ok()),
    };
    let events = db(store, move |store| store.list_audit_events(&parsed)).await?;
    if format == "csv" {
        let csv = events_to_csv(&events);
        let mut response = csv.into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/csv; charset=utf-8"),
        );
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment; filename=\"audit.csv\""),
        );
        return Ok(response);
    }
    Ok(Json(json!({
        "events": events,
        "count": events.len(),
    }))
    .into_response())
}
