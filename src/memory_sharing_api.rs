//! Authenticated HTTP entry points for explicit profile memory grants.
use crate::identity::{self, Access};
use crate::{ApiError, ApiResult, Store, db, now_ms, query_integer};
use axum::extract::{DefaultBodyLimit, FromRequest, Path, RawQuery, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::memory_sharing::{
    MemoryMember, MemoryShareAudit, MemoryShareRequest, OutgoingMemoryPage, OutgoingMemoryShare,
    ShareUse, ShareableMemory, SharedMemory, SharedMemoryPage,
};
use reddington::model::{Error, Result};
use reddington::sqlite::SqliteStore;
use serde::Deserialize;
use serde_json::json;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/memory-shares",
            get(incoming)
                .post(issue)
                .layer(DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/memory-shares/source/{key}", get(source))
        .route("/api/memory-shares/outgoing", get(outgoing))
        .route("/api/memory-shares/audit", get(audit))
        .route("/api/memory-shares/{id}", get(read).delete(revoke))
}

async fn sharing<T: Send + 'static>(
    store: Store,
    config: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut SqliteStore, &MemoryMember, &[MemoryMember], &Access) -> Result<T>
    + Send
    + 'static,
) -> ApiResult<T> {
    let identity = config.ok_or(Error::Forbidden)?;
    db(store, move |s| {
        identity.with_live_memory_sharing(&access, |actor, members| {
            operation(s, actor, members, &access)
        })
    })
    .await
}

fn live_clock(access: &Access) -> Result<i64> {
    access.active().then(now_ms).ok_or(Error::Forbidden)
}

fn cursor(query: Option<&str>) -> Result<Option<&str>> {
    query
        .map(|query| {
            query
                .strip_prefix("after=")
                .ok_or_else(|| Error::Invalid("expected a shared memory cursor".into()))
        })
        .transpose()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    key: String,
    revision: String,
    recipient: String,
    recipient_profile: String,
    usage: ShareUse,
    expires_ms: i64,
    request_key: String,
}

async fn issue(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    request: Request,
) -> std::result::Result<Json<OutgoingMemoryShare>, Response> {
    let identity = config
        .filter(|identity| identity.allows_memory_sharing(&access))
        .ok_or_else(|| ApiError(Error::Forbidden).into_response())?;
    let Json(draft) = Json::<Draft>::from_request(request, &())
        .await
        .map_err(|rejection| {
            (
                rejection.status(),
                Json(json!({"error":"invalid_input","message":"Invalid memory share request"})),
            )
                .into_response()
        })?;
    sharing(
        store,
        Some(identity),
        access,
        move |s, actor, members, access| {
            let recipient = members
                .iter()
                .find(|member| {
                    member.principal == draft.recipient && member.profile == draft.recipient_profile
                })
                .ok_or(Error::NotFound)?;
            let share = s.issue_memory_share(
                actor,
                members,
                MemoryShareRequest {
                    key: draft.key,
                    revision: draft.revision,
                    recipient: recipient.clone(),
                    usage: draft.usage,
                    expires_ms: draft.expires_ms,
                    request_key: draft.request_key,
                },
                || live_clock(access),
            )?;
            Ok(OutgoingMemoryShare {
                share,
                recipient: draft.recipient,
                recipient_profile: draft.recipient_profile,
            })
        },
    )
    .await
    .map(Json)
    .map_err(IntoResponse::into_response)
}

async fn source(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(key): Path<String>,
) -> ApiResult<Json<ShareableMemory>> {
    sharing(store, config, access, move |s, actor, members, access| {
        s.shareable_memory(actor, members, &key, live_clock(access)?)
    })
    .await
    .map(Json)
}

async fn incoming(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<SharedMemoryPage>> {
    sharing(store, config, access, move |s, actor, members, access| {
        s.list_shared_memory(actor, members, 10, cursor(query.as_deref())?, || {
            live_clock(access)
        })
    })
    .await
    .map(Json)
}

async fn outgoing(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<OutgoingMemoryPage>> {
    sharing(store, config, access, move |s, actor, members, access| {
        s.list_outgoing_memory_shares(actor, members, 10, cursor(query.as_deref())?, || {
            live_clock(access)
        })
    })
    .await
    .map(Json)
}

async fn read(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<SharedMemory>> {
    sharing(store, config, access, move |s, actor, members, access| {
        s.read_shared_memory(actor, members, &id, || live_clock(access))
    })
    .await
    .map(Json)
}

async fn revoke(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    sharing(store, config, access, move |s, actor, members, access| {
        s.revoke_memory_share(actor, members, &id, || live_clock(access))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn audit(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<MemoryShareAudit>>> {
    let identity = config.ok_or(Error::Forbidden)?;
    let after = query_integer(query, "after")?.unwrap_or(0);
    db(store, move |s| {
        identity.with_live_operator(&access, |_| s.memory_share_audit(after))
    })
    .await
    .map(Json)
}
