//! HTTP admission for Studio system health and self-check.
use crate::identity::{self, Access};
use crate::studio_triggers_api;
use crate::{ApiResult, Store, db};
use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_system::{SelfCheckReport, SystemHealth};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/system/health", get(system_health))
        .route("/api/system/self-check", post(system_self_check))
        .route("/api/system/metrics", get(system_metrics))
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
