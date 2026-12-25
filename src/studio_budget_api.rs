//! HTTP admission for workspace budgets and cost analytics.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_budget::{AnalyticsCosts, BudgetDraft, WorkspaceBudget};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workspaces/{id}/budget",
            get(read_budget)
                .put(write_budget)
                .layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/analytics/costs", get(costs))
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

async fn read_budget(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceBudget>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.workspace_budget(&id)).await?,
    ))
}

async fn write_budget(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(draft): Json<BudgetDraft>,
) -> ApiResult<Json<WorkspaceBudget>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.put_workspace_budget(&id, draft, now_ms())
        })
        .await?,
    ))
}

async fn costs(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<AnalyticsCosts>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.analytics_costs(&workspace_id)).await?,
    ))
}
