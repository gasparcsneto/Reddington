//! HTTP admission for Studio system health and self-check.
use crate::identity::{self, Access};
use crate::studio_triggers_api;
use crate::{ApiResult, Store, db};
use axum::extract::{RawQuery, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::access_roles::StudioRole;
use reddington::model::Error;
use reddington::studio_system::{SelfCheckReport, SystemHealth};
use reddington::studio_workspaces::resolve_workspace_id;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/system/health", get(system_health))
        .route("/api/system/self-check", post(system_self_check))
        .route("/api/system/metrics", get(system_metrics))
        .route("/api/system/diagnostics", get(system_diagnostics))
        .route(
            "/api/system/security-reports",
            get(list_security_reports).post(create_security_report),
        )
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

async fn owner_report<T: Send + 'static>(
    store: Store,
    identity: identity::Config,
    access: Access,
    query: Option<&str>,
    operation: impl FnOnce(&mut reddington::sqlite::SqliteStore, &str) -> Result<T, Error>
    + Send
    + 'static,
) -> ApiResult<T> {
    operator(&access, &identity)?;
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden.into());
    }
    let workspace = crate::studio_live_api::query_value(query, "workspace_id")
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            Error::Invalid("security reports require an explicit workspace_id".into())
        })?;
    let workspace = resolve_workspace_id(Some(&workspace))?;
    db(store, move |store| match identity {
        Some(identity) => identity.with_live_operator(&access, |_| operation(store, &workspace)),
        None => operation(store, &workspace),
    })
    .await
}

async fn list_security_reports(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    let reports = owner_report(
        store,
        identity,
        access,
        query.as_deref(),
        |store, workspace| store.security_reports(workspace),
    )
    .await?;
    Ok(Json(json!({"reports": reports})))
}

async fn create_security_report(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let report = owner_report(
        store,
        identity,
        access,
        query.as_deref(),
        |store, workspace| store.create_security_report(workspace, crate::now_ms()),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(report)))
}

async fn system_health(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<SystemHealth>> {
    operator(&access, &identity)?;
    let scheduler_active = studio_triggers_api::scheduler_enabled();
    let mut report = db(store, move |store| {
        reddington::studio_system::health(store, scheduler_active)
    })
    .await?;
    // Live text this process holds in memory for canvas and chat readers.
    report.protection["streams"] = crate::token_streams::stats();
    Ok(Json(report))
}

/// The numbers of System Health in the Prometheus text format, for whoever
/// may read System Health.
async fn system_metrics(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<impl IntoResponse> {
    operator(&access, &identity)?;
    let now = crate::now_ms();
    let mut page = db(store, move |store| reddington::metrics::collect(store, now)).await?;
    reddington::metrics::add_streams(&mut page, &crate::token_streams::stats());
    Ok((
        [(CONTENT_TYPE, reddington::metrics::CONTENT_TYPE)],
        page.finish(),
    ))
}

async fn system_diagnostics(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<impl IntoResponse> {
    operator(&access, &identity)?;
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden.into());
    }
    let report = db(store, move |store| {
        let collect = || {
            reddington::studio_system::diagnostics(
                store,
                crate::now_ms(),
                studio_triggers_api::scheduler_enabled(),
            )
        };
        match identity {
            Some(identity) => identity.with_live_operator(&access, |_| collect()),
            None => collect(),
        }
    })
    .await?;
    Ok((
        [
            (
                CONTENT_DISPOSITION,
                "attachment; filename=reddington-diagnostics.json",
            ),
            (CACHE_CONTROL, "no-store"),
        ],
        Json(report),
    ))
}

async fn system_self_check(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<SelfCheckReport>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, reddington::studio_system::self_check).await?,
    ))
}
