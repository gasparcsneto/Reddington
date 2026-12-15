//! HTTP entry points for an authenticated profile's durable goals.
use crate::identity::{self, Access, Identity};
use crate::{ApiError, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::{Error, Result as StoreResult};
use reddington::profile_goals::{
    GoalCommand, GoalDefinition, GoalHistory, GoalPage, GoalScope, ProfileGoal,
};
use reddington::sqlite::SqliteStore;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use std::sync::Arc;

type HttpResult<T> = Result<T, Response>;
const PAGE_SIZE: u32 = 20;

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

struct Caller {
    identity: Arc<Identity>,
    access: Access,
    profile: String,
}

fn clock(access: &Access) -> StoreResult<i64> {
    access.active().then(now_ms).ok_or(Error::Forbidden)
}

fn response_error(access: &Access, error: ApiError) -> Response {
    if access.active() {
        return error.into_response();
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"unauthenticated","message":"Sign in to the local workspace"})),
    )
        .into_response()
}

impl Caller {
    fn new(identity: identity::Config, access: Access, profile: String) -> HttpResult<Self> {
        if access.profile() != Some(profile.as_str()) {
            return Err(response_error(&access, ApiError(Error::Forbidden)));
        }
        let identity = identity.ok_or_else(|| ApiError(Error::Forbidden).into_response())?;
        Ok(Self {
            identity,
            access,
            profile,
        })
    }

    async fn run<T: Send + 'static>(
        self,
        store: Store,
        operation: impl FnOnce(&mut SqliteStore, GoalScope<'_>, &Access) -> StoreResult<T>
        + Send
        + 'static,
    ) -> HttpResult<T> {
        let access = self.access.clone();
        let result = db(store, move |store| {
            self.identity
                .with_live_skill_access(&self.access, |access| {
                    let scope = GoalScope::new(access, &self.profile, self.access.actor())?;
                    operation(store, scope, &self.access)
                })
        })
        .await
        .map_err(|error| response_error(&access, error))?;
        clock(&access).map_err(|error| response_error(&access, ApiError(error)))?;
        Ok(result)
    }
}

async fn body<T: DeserializeOwned>(request: Request) -> HttpResult<T> {
    let Json(value) = Json::<T>::from_request(request, &())
        .await
        .map_err(|error| {
            (
                error.status(),
                Json(json!({"error":"invalid_input","message":"Invalid goal request"})),
            )
                .into_response()
        })?;
    Ok(value)
}

fn invalid_page() -> Response {
    ApiError(Error::Invalid("invalid goal pagination".into())).into_response()
}

fn integer<T: std::str::FromStr>(value: &str) -> HttpResult<T> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(invalid_page());
    }
    value.parse().map_err(|_| invalid_page())
}

fn pagination(raw: Option<&str>) -> HttpResult<(Option<&str>, u32)> {
    let mut after = None;
    let mut limit = None;
    if let Some(raw) = raw.filter(|query| !query.is_empty()) {
        for field in raw.split('&') {
            let (name, value) = field.split_once('=').ok_or_else(invalid_page)?;
            match name {
                "after" if after.is_none() => after = Some(value),
                "limit" if limit.is_none() => limit = Some(integer(value)?),
                _ => return Err(invalid_page()),
            }
        }
    }
    Ok((after, limit.unwrap_or(PAGE_SIZE)))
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
    let draft = body::<Draft>(request).await?;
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
    let update = body::<Update>(request).await?;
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
    let (after, limit) = pagination(raw.as_deref())?;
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
    let (after, limit) = pagination(raw.as_deref())?;
    let after = after.map(integer).transpose()?;
    caller
        .run(store, move |store, scope, _| {
            store.goal_history(scope, &key, after, limit)
        })
        .await
        .map(Json)
}
