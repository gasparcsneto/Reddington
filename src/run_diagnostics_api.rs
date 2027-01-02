//! Scoped diagnosis, cancellation and single-intent replay for Studio runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, mcp_workflow, now_ms};
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::{Error, valid_id};
use reddington::run_history_ops::RunDiagnostics;
use serde::Serialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/diagnostics", get(diagnostics))
        .route("/api/runs/{id}/diagnostics/replay", post(replay))
        .route("/api/runs/{id}/diagnostics/cancel", post(cancel))
}

#[derive(Serialize)]
struct ReplayResponse {
    run_id: i64,
}

#[derive(Serialize)]
struct CancelResponse {
    run_id: i64,
    state: &'static str,
}

fn current_role(identity: &identity::Config, access: &Access) -> Result<StudioRole, Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    access.studio_role().ok_or(Error::Forbidden)
}

fn replay_intent(headers: &HeaderMap) -> Result<String, Error> {
    let headers = headers.get_all("idempotency-key");
    let mut values = headers.iter();
    let key = values
        .next()
        .and_then(|value| value.to_str().ok())
        .filter(|value| valid_id(value) && values.next().is_none())
        .ok_or_else(|| Error::Invalid("send one valid Idempotency-Key for this replay".into()))?;
    Ok(key.to_owned())
}

async fn diagnostics(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<RunDiagnostics>> {
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| {
        let role = current_role(&identity, &access)?;
        store.run_diagnostics(id, &workspace, role, supervisor.is_some())
    })
    .await
    .map(Json)
}

async fn replay(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(supervisor): Extension<mcp_workflow::Config>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> ApiResult<Json<ReplayResponse>> {
    if current_role(&identity, &access)? != StudioRole::Owner || supervisor.is_some() {
        return Err(Error::Forbidden.into());
    }
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    let key = replay_intent(&headers)?;
    let run_id = db(store, move |store| match identity {
        Some(identity) => identity.with_live_operator(&access, |_| {
            let actor = format!("@{}", access.actor());
            store.replay_diagnostic_run(id, &workspace, &actor, &key, now_ms())
        }),
        None => store.replay_diagnostic_run(id, &workspace, access.actor(), &key, now_ms()),
    })
    .await?;
    Ok(Json(ReplayResponse { run_id }))
}

async fn cancel(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<CancelResponse>> {
    if current_role(&identity, &access)? < StudioRole::Editor {
        return Err(Error::Forbidden.into());
    }
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    db(store, move |store| match identity {
        Some(identity) => identity.with_live_editor(&access, |_| {
            store.cancel_diagnostic_run(id, &workspace, now_ms())
        }),
        None => store.cancel_diagnostic_run(id, &workspace, now_ms()),
    })
    .await?;
    Ok(Json(CancelResponse {
        run_id: id,
        state: "cancelled",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn one_bounded_intent_key_is_required() {
        let mut headers = HeaderMap::new();
        assert!(replay_intent(&headers).is_err());
        headers.insert("idempotency-key", HeaderValue::from_static("a:b"));
        assert!(replay_intent(&headers).is_err());
        headers.insert("idempotency-key", HeaderValue::from_static("retry-01"));
        assert_eq!(replay_intent(&headers).unwrap(), "retry-01");
        headers.append("idempotency-key", HeaderValue::from_static("retry-02"));
        assert!(replay_intent(&headers).is_err());
    }
}
