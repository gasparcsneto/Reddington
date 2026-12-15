//! HTTP entry points for an authenticated profile's Kanban boards.
use crate::Store;
use crate::identity::{self, Access};
use crate::profile_resource_api::{Caller, HttpResult, body, clock, integer, pagination};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::profile_kanban::{
    KanbanBoard, KanbanChange, KanbanCommand, KanbanPage, KanbanSnapshot,
};
use serde::Deserialize;

const INVALID_PAGE: &str = "invalid Kanban pagination";
const INVALID_REQUEST: &str = "Invalid Kanban request";

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/agents/{profile}/kanban/boards",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/agents/{profile}/kanban/boards/{key}", get(read))
        .route(
            "/api/agents/{profile}/kanban/boards/{key}/commands",
            post(change).layer(DefaultBodyLimit::max(8 * 1024)),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    key: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_revision: i64,
    card: String,
    change: KanbanCommand,
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    request: Request,
) -> HttpResult<(StatusCode, Json<KanbanBoard>)> {
    let caller = Caller::new(identity, access, profile)?;
    let draft = body::<Draft>(request, INVALID_REQUEST).await?;
    caller
        .run(store, move |store, scope, access| {
            store.create_kanban_board(scope, &draft.key, draft.title, || clock(access))
        })
        .await
        .map(|board| (StatusCode::CREATED, Json(board)))
}

async fn change(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    request: Request,
) -> HttpResult<Json<KanbanBoard>> {
    let caller = Caller::new(identity, access, profile)?;
    let update = body::<Update>(request, INVALID_REQUEST).await?;
    let change = KanbanChange {
        key: update.card,
        command: update.change,
    };
    caller
        .run(store, move |store, scope, access| {
            store.change_kanban_board(scope, &key, update.expected_revision, change, || {
                clock(access)
            })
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
) -> HttpResult<Json<KanbanPage>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after.map(str::to_owned);
    caller
        .run(store, move |store, scope, _| {
            store.kanban_boards(scope, after.as_deref(), limit)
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
) -> HttpResult<Json<KanbanSnapshot>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after
        .map(|value| integer(value, INVALID_PAGE))
        .transpose()?;
    caller
        .run(store, move |store, scope, _| {
            store.kanban_snapshot(scope, &key, after, limit)
        })
        .await
        .map(Json)
}
