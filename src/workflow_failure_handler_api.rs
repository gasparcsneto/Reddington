//! Authenticated operator management of pinned workflow failure handlers.

use crate::Store;
use crate::profile_resource_api::{HttpResult, Operator, body, clock, integer, pagination};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, Request, State};
use axum::routing::get;
use axum::{Json, Router};
use reddington::model::Error;
use reddington::workflow_failure_handler::{Binding, BindingEvents};
use reddington::workflow_portability::PublicationRef;
use serde::Deserialize;

const INVALID_PAGE: &str = "Invalid failure handler event pagination";
const INVALID_UPDATE: &str = "Invalid failure handler update";

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/workflows/{id}/revisions/{revision}/failure-handler",
            get(read).put(update).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/workflows/{id}/revisions/{revision}/failure-handler/events",
            get(events),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    expected_generation: i64,
    change: Change,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
enum Change {
    Bind { target: PublicationRef },
    Revoke {},
}

fn source(id: String, revision: &str) -> HttpResult<PublicationRef> {
    Ok(PublicationRef {
        id,
        revision: integer(revision, "Invalid source workflow publication")?,
    })
}

async fn read(
    operator: Operator,
    State(store): State<Store>,
    Path((id, revision)): Path<(String, String)>,
) -> HttpResult<Json<Option<Binding>>> {
    let source = source(id, &revision)?;
    operator
        .run(store, move |store, access, _| {
            store.failure_handler_binding(access, &source)
        })
        .await
        .map(Json)
}

async fn update(
    operator: Operator,
    State(store): State<Store>,
    Path((id, revision)): Path<(String, String)>,
    request: Request,
) -> HttpResult<Json<Binding>> {
    let source = source(id, &revision)?;
    let update = body::<Update>(request, INVALID_UPDATE).await?;
    operator
        .run(store, move |store, scope, access| {
            let (target, enabled) = match update.change {
                Change::Bind { target } => (target, true),
                Change::Revoke {} => {
                    let previous = store
                        .failure_handler_binding(scope, &source)?
                        .ok_or(Error::NotFound)?;
                    (previous.target, false)
                }
            };
            store.configure_failure_handler_with_clock(
                scope,
                source,
                target,
                update.expected_generation,
                enabled,
                || clock(access),
            )
        })
        .await
        .map(Json)
}

async fn events(
    operator: Operator,
    State(store): State<Store>,
    Path((id, revision)): Path<(String, String)>,
    RawQuery(raw): RawQuery,
) -> HttpResult<Json<BindingEvents>> {
    let source = source(id, &revision)?;
    let (after, limit) = pagination(raw.as_deref(), INVALID_PAGE)?;
    let after = after
        .map(|cursor| integer(cursor, INVALID_PAGE))
        .transpose()?
        .unwrap_or(0);
    operator
        .run(store, move |store, scope, _| {
            store.failure_handler_binding_events(scope, &source, after, limit)
        })
        .await
        .map(Json)
}
