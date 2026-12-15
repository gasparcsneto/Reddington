//! HTTP entry points for an authenticated profile's durable goals.
use crate::Store;
use crate::identity::{self, Access};
use crate::profile_resource_api::{Caller, HttpResult, body, clock, integer, pagination};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::profile_goals::{GoalCommand, GoalDefinition, GoalHistory, GoalPage, ProfileGoal};
use serde::Deserialize;

const INVALID_PAGE: &str = "invalid goal pagination";

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/agents/{profile}/goals",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/agents/{profile}/goals/{key}", get(read))
        .route(
            "/api/agents/{profile}/goals/{key}/commands",
            post(change).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/agents/{profile}/goals/{key}/events", get(events))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    key: String,
    definition: GoalDefinition,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_revision: i64,
    change: GoalCommand,
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    request: Request,
) -> HttpResult<(StatusCode, Json<ProfileGoal>)> {
    let caller = Caller::new(identity, access, profile)?;
    let draft = body::<Draft>(request, "Invalid goal request").await?;
    caller
        .run(store, move |store, scope, access| {
            store.create_goal_with_clock(scope, &draft.key, draft.definition, || clock(access))
        })
        .await
        .map(|goal| (StatusCode::CREATED, Json(goal)))
}

async fn change(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    request: Request,
) -> HttpResult<Json<ProfileGoal>> {
    let caller = Caller::new(identity, access, profile)?;
    let update = body::<Update>(request, "Invalid goal request").await?;
    caller
        .run(store, move |store, scope, access| {
            store.change_goal_with_clock(
                scope,
                &key,
                update.expected_revision,
                update.change,
                || clock(access),
            )
        })
        .await
        .map(Json)
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
) -> HttpResult<Json<ProfileGoal>> {
    Caller::new(identity, access, profile)?
        .run(store, move |store, scope, _| store.goal(scope, &key))
        .await
        .map(Json)
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<GoalPage>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after.map(str::to_owned);
    caller
        .run(store, move |store, scope, _| {
            store.goals(scope, after.as_deref(), limit)
        })
        .await
        .map(Json)
}

async fn events(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<GoalHistory>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after
        .map(|value| integer(value, INVALID_PAGE))
        .transpose()?;
    caller
        .run(store, move |store, scope, _| {
            store.goal_history(scope, &key, after, limit)
        })
        .await
        .map(Json)
}
