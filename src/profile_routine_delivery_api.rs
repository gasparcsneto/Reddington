//! Authenticated routine delivery grants and same-profile inbox.
use crate::Store;
use crate::identity::{self, Access};
use crate::profile_resource_api::{Caller, HttpResult, body, clock, integer, pagination};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::profile_routine_delivery::{
    RoutineDeliveryGrant, RoutineDeliveryPolicy, RoutineInboxItem,
};
use reddington::profile_routines::RoutinePage;
use serde::Deserialize;

const INVALID_INBOX_PAGE: &str = "invalid routine inbox pagination";
const INVALID_GRANT_REQUEST: &str = "Invalid routine delivery request";

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/agents/{profile}/routines/inbox", get(inbox))
        .route(
            "/api/agents/{profile}/routines/schedules/{key}/delivery",
            get(read_grant)
                .post(change_grant)
                .layer(DefaultBodyLimit::max(2 * 1024)),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_generation: i64,
    change: DeliveryChange,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum DeliveryChange {
    Authorize { policy: RoutineDeliveryPolicy },
    Revoke {},
}

async fn read_grant(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
) -> HttpResult<Json<Option<RoutineDeliveryGrant>>> {
    let caller = Caller::new(identity, access, profile)?;
    caller
        .run(store, move |store, scope, _| {
            store.routine_delivery_grant(scope, &key)
        })
        .await
        .map(Json)
}

async fn change_grant(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, key)): Path<(String, String)>,
    request: Request,
) -> HttpResult<Json<RoutineDeliveryGrant>> {
    let caller = Caller::new(identity, access, profile)?;
    let update = body::<Update>(request, INVALID_GRANT_REQUEST).await?;
    caller
        .run(store, move |store, scope, access| {
            let generation = update.expected_generation;
            match update.change {
                DeliveryChange::Authorize { policy } => {
                    store.authorize_routine_delivery(scope, &key, generation, policy, || {
                        clock(access)
                    })
                }
                DeliveryChange::Revoke {} => {
                    store.revoke_routine_delivery(scope, &key, generation, || clock(access))
                }
            }
        })
        .await
        .map(Json)
}

async fn inbox(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<RoutinePage<RoutineInboxItem, i64>>> {
    let caller = Caller::new(identity, access, profile)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_INBOX_PAGE)?;
    let after = after
        .map(|value| integer(value, INVALID_INBOX_PAGE))
        .transpose()?;
    caller
        .run(store, move |store, scope, _| {
            store.routine_inbox(scope, after, limit)
        })
        .await
        .map(Json)
}
