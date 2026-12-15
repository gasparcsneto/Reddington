//! Operator-only management of local pure-workflow schedules.
use crate::identity::{Access, Config, Identity};
use crate::profile_resource_api::{HttpResult, body, clock, integer, pagination};
use crate::{ApiError, Store, db};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, RawQuery, Request, State};
use axum::http::{StatusCode, request::Parts};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::{Error, Result as StoreResult};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use reddington::workflow_schedule::{
    WorkflowSchedule, WorkflowScheduleCommand, WorkflowScheduleDefinition, WorkflowScheduleHistory,
    WorkflowSchedulePage,
};
use serde::Deserialize;
use std::sync::Arc;

const INVALID_PAGE: &str = "invalid workflow schedule pagination";
const INVALID_REQUEST: &str = "Invalid workflow schedule request";

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workflow-schedules",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/workflow-schedules/{key}", get(history))
        .route(
            "/api/workflow-schedules/{key}/commands",
            post(change).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/workflows/{id}/revisions/{revision}/schedule-revocation",
            post(revoke),
        )
}

struct Operator {
    identity: Arc<Identity>,
    access: Access,
}

impl FromRequestParts<Store> for Operator {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &Store) -> Result<Self, Self::Rejection> {
        let access = parts
            .extensions
            .get::<Access>()
            .filter(|access| access.authenticated_operator())
            .cloned()
            .ok_or(Error::Forbidden)?;
        let identity = parts
            .extensions
            .get::<Config>()
            .cloned()
            .flatten()
            .ok_or(Error::Forbidden)?;
        Ok(Self { identity, access })
    }
}

impl Operator {
    async fn run<T: Send + 'static>(
        self,
        store: Store,
        operation: impl FnOnce(&mut SqliteStore, SkillAccess<'_>, &Access) -> StoreResult<T>
        + Send
        + 'static,
    ) -> HttpResult<T> {
        db(store, move |store| {
            self.identity.with_live_operator(&self.access, |_| {
                operation(
                    store,
                    SkillAccess::Operator(self.access.actor()),
                    &self.access,
                )
            })
        })
        .await
        .map_err(IntoResponse::into_response)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    key: String,
    definition: WorkflowScheduleDefinition,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_revision: i64,
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Replace {
        definition: WorkflowScheduleDefinition,
    },
    Enable {},
    Pause {},
}

impl From<Change> for WorkflowScheduleCommand {
    fn from(change: Change) -> Self {
        match change {
            Change::Replace { definition } => Self::Replace(definition),
            Change::Enable {} => Self::Enable,
            Change::Pause {} => Self::Pause,
        }
    }
}

async fn list(
    operator: Operator,
    State(store): State<Store>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<WorkflowSchedulePage>> {
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after.map(str::to_owned);
    operator
        .run(store, move |store, scope, _| {
            store.workflow_schedules(scope, after.as_deref(), limit)
        })
        .await
        .map(Json)
}

async fn history(
    operator: Operator,
    State(store): State<Store>,
    Path(key): Path<String>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<WorkflowScheduleHistory>> {
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after
        .map(|value| integer(value, INVALID_PAGE))
        .transpose()?;
    operator
        .run(store, move |store, scope, _| {
            store.workflow_schedule_history(scope, &key, after, limit)
        })
        .await
        .map(Json)
}

async fn create(
    operator: Operator,
    State(store): State<Store>,
    request: Request,
) -> HttpResult<(StatusCode, Json<WorkflowSchedule>)> {
    let draft = body::<Draft>(request, INVALID_REQUEST).await?;
    operator
        .run(store, move |store, scope, access| {
            store.create_workflow_schedule(scope, &draft.key, draft.definition, || clock(access))
        })
        .await
        .map(|schedule| (StatusCode::CREATED, Json(schedule)))
}

async fn change(
    operator: Operator,
    State(store): State<Store>,
    Path(key): Path<String>,
    request: Request,
) -> HttpResult<Json<WorkflowSchedule>> {
    let update = body::<Update>(request, INVALID_REQUEST).await?;
    operator
        .run(store, move |store, scope, access| {
            store.change_workflow_schedule(
                scope,
                &key,
                update.expected_revision,
                update.change.into(),
                || clock(access),
            )
        })
        .await
        .map(Json)
}

async fn revoke(
    operator: Operator,
    State(store): State<Store>,
    Path((workflow, revision)): Path<(String, String)>,
) -> HttpResult<StatusCode> {
    let publication = integer(&revision, "invalid scheduled workflow publication")?;
    operator
        .run(store, move |store, scope, access| {
            store.revoke_workflow_schedule_publication(scope, &workflow, publication, || {
                clock(access)
            })
        })
        .await
        .map(|()| StatusCode::NO_CONTENT)
}
