//! Studio HTTP admission for heterogeneous agent profiles and delegation traces.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms, query_integer};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::agent_profiles::{
    AgentProfile, AgentProfileDraft, AgentProfileResolution, AgentProfileUpdate, DelegationTrace,
    ResolvedRoute,
};
use reddington::agent_toolsets::{AgentToolset, ToolsetChange};
use reddington::model::Error;
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/agent-toolsets",
            get(list_toolsets)
                .post(create_toolset)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/agent-toolsets/{id}",
            axum::routing::put(update_toolset)
                .delete(remove_toolset)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/agent-profiles",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/agent-profiles/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/agent-profiles/{id}/resolve",
            post(resolve_profile).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/runs/{id}/delegation-traces", get(traces))
        .route("/api/runs/{id}/steps/{node}/delegation-trace", get(trace))
        .route(
            "/api/workflows/{id}/agent-nodes/{node}/plan",
            post(plan_node).layer(DefaultBodyLimit::max(4 * 1024)),
        )
}

async fn list_toolsets(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<AgentToolset>>> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| store.agent_toolsets(&workspace)).await?,
    ))
}

async fn create_toolset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<ToolsetChange>,
) -> ApiResult<(StatusCode, Json<AgentToolset>)> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    let saved = db(store, move |store| {
        store.save_agent_toolset(&workspace, None, draft)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

async fn update_toolset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    Json(draft): Json<ToolsetChange>,
) -> ApiResult<Json<AgentToolset>> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.save_agent_toolset(&workspace, Some(id), draft)
        })
        .await?,
    ))
}

async fn remove_toolset(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    let revision = crate::studio_live_api::query_value(query.as_deref(), "revision")
        .and_then(|revision| revision.parse::<i64>().ok())
        .filter(|revision| *revision > 0)
        .ok_or_else(|| Error::Invalid("toolset revision is required".into()))?;
    db(store, move |store| {
        store.delete_agent_toolset(&workspace, id, revision)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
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
) -> ApiResult<Json<Vec<AgentProfile>>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, |store| store.list_agent_profiles()).await?))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<AgentProfile>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.agent_profile(&id)).await?,
    ))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<AgentProfileDraft>,
) -> ApiResult<(StatusCode, Json<AgentProfile>)> {
    let actor = operator(&access, &identity)?;
    draft.validate()?;
    let profile = db(store, move |store| {
        store.create_agent_profile(draft, &actor, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(profile)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<AgentProfileUpdate>,
) -> ApiResult<Json<AgentProfile>> {
    let actor = operator(&access, &identity)?;
    update.validate()?;
    Ok(Json(
        db(store, move |store| {
            store.update_agent_profile(&id, update, &actor, now_ms())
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
    let actor = operator(&access, &identity)?;
    db(store, move |store| {
        store.delete_agent_profile(&id, &actor, now_ms())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanRequest {
    #[serde(default)]
    revision: Option<i64>,
}

async fn resolve_profile(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<AgentProfileResolution>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.resolve_profile_defaults(&id)).await?,
    ))
}

async fn traces(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<Vec<DelegationTrace>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.refresh_delegation_traces(id, now_ms())?;
            store.delegation_traces(id)
        })
        .await?,
    ))
}

async fn trace(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, node)): Path<(i64, String)>,
) -> ApiResult<Json<DelegationTrace>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.refresh_delegation_traces(id, now_ms())?;
            store.delegation_trace(id, &node)
        })
        .await?,
    ))
}

async fn plan_node(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, node)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    Json(request): Json<PlanRequest>,
) -> ApiResult<Json<ResolvedRoute>> {
    operator(&access, &identity)?;
    let revision = match request.revision {
        Some(revision) => Some(revision),
        None => query_integer(query, "revision")?,
    };
    Ok(Json(
        db(store, move |store| {
            store.plan_agent_node(&id, &node, revision)
        })
        .await?,
    ))
}
