//! Manual configuration and private history for profile routines.
use crate::Store;
use crate::identity::{self, Access};
use crate::profile_resource_api::{
    Caller, HttpResult, PAGE_SIZE, body, clock, integer, invalid_page, pagination,
};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::profile_routines::{
    ProfileRoutine, RoutineCommand, RoutineDefinition, RoutineHistoryCursors, RoutinePage,
    RoutineSnapshot,
};
use serde::Deserialize;

const INVALID_PAGE: &str = "invalid routine pagination";
const INVALID_REQUEST: &str = "Invalid routine request";

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/agents/{profile}/routines/schedules",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/agents/{profile}/routines/schedules/{key}", get(read))
        .route(
            "/api/agents/{profile}/routines/schedules/{key}/commands",
            post(change).layer(DefaultBodyLimit::max(8 * 1024)),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    key: String,
    definition: RoutineDefinition,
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
    Replace { definition: RoutineDefinition },
    Enable {},
    Pause {},
}

impl From<Change> for RoutineCommand {
    fn from(change: Change) -> Self {
        match change {
            Change::Replace { definition } => Self::Replace { definition },
            Change::Enable {} => Self::Enable,
            Change::Pause {} => Self::Pause,
        }
    }
}

fn history_page(raw: Option<&str>) -> HttpResult<(RoutineHistoryCursors, u32)> {
    let mut cursors = RoutineHistoryCursors::default();
    let mut limit = None;
    if let Some(raw) = raw.filter(|query| !query.is_empty()) {
        for field in raw.split('&') {
            let (name, value) = field
                .split_once('=')
                .ok_or_else(|| invalid_page(INVALID_PAGE))?;
            if name == "limit" && limit.is_none() {
                limit = Some(integer(value, INVALID_PAGE)?);
                continue;
            }
            let cursor = match name {
                "after_revision" => &mut cursors.after_revision,
                "after_decision_ms" => &mut cursors.after_decision_ms,
                "after_occurrence_ms" => &mut cursors.after_occurrence_ms,
                _ => return Err(invalid_page(INVALID_PAGE)),
            };
            if cursor.is_some() {
                return Err(invalid_page(INVALID_PAGE));
            }
            *cursor = Some(integer(value, INVALID_PAGE)?);
        }
    }
    Ok((cursors, limit.unwrap_or(PAGE_SIZE)))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    request: Request,
) -> HttpResult<(StatusCode, Json<ProfileRoutine>)> {
    let caller = Caller::new(identity, access, profile)?;
    let draft = body::<Draft>(request, INVALID_REQUEST).await?;
    caller
        .run(store, move |store, scope, access| {
            store.create_routine(scope, &draft.key, draft.definition, || clock(access))
        })
        .await
        .map(|routine| (StatusCode::CREATED, Json(routine)))
}

async fn change(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    request: Request,
) -> HttpResult<Json<ProfileRoutine>> {
    let caller = Caller::new(identity, access, profile)?;
    let update = body::<Update>(request, INVALID_REQUEST).await?;
    caller
        .run(store, move |store, scope, access| {
            store.change_routine(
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

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<RoutinePage<ProfileRoutine, String>>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after.map(str::to_owned);
    caller
        .run(store, move |store, scope, _| {
            store.routines(scope, after.as_deref(), limit)
        })
        .await
        .map(Json)
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<RoutineSnapshot>> {
    let caller = Caller::new(identity, access, profile)?;
    let (cursors, limit) = history_page(raw.as_deref())?;
    caller
        .run(store, move |store, scope, _| {
            store.routine_snapshot(scope, &key, cursors, limit)
        })
        .await
        .map(Json)
}
