//! HTTP admission for notify node tests and the notifications feed.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_notify::{
    NotificationList, NotificationRecord, NotifyResult, NotifyTestRequest, dispatch_live,
};
use serde_json::json;

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/nodes/notify/test", post(test_notify))
        .route("/api/notifications", get(list_notifications))
        .route("/api/notifications/read-all", post(read_all))
        .route("/api/notifications/{id}/read", post(read_one))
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

fn query_value(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let name = parts.next().unwrap_or("");
        let value = parts.next().unwrap_or("");
        if name == key {
            return Some(value.replace('+', " "));
        }
    }
    None
}

async fn test_notify(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<NotifyTestRequest>,
) -> ApiResult<Json<NotifyResult>> {
    operator(&access, &identity)?;
    // The Studio names the workspace in the address. Without this the request
    // acted on the default workspace, whichever one was open.
    if request.workspace_id.is_none() {
        request.workspace_id =
            crate::studio_live_api::query_value(query.as_deref(), "workspace_id");
    }
    let prepared = {
        let request_for_prepare = request.clone();
        db(store.clone(), move |store| {
            store.prepare_notify_test(&request_for_prepare)
        })
        .await
    };
    let (workspace_id, prepared) = match prepared? {
        Ok(value) => value,
        Err(error) => {
            return Ok(Json(NotifyResult {
                ok: false,
                channel: request.channel.as_str().into(),
                delivery_mode: if request.binding().effective_dry_run() {
                    "dry_run".into()
                } else {
                    "live".into()
                },
                status: "failed".into(),
                payload: json!({}),
                notification_id: None,
                response_status: None,
                error: Some(error),
            }));
        }
    };
    let mut response_status = None;
    let mut error = None;
    if prepared.live {
        match dispatch_live(&prepared).await {
            Ok(code) => {
                response_status = Some(code);
                if !(200..300).contains(&code) {
                    error = Some(format!("notify HTTP dispatch returned status {code}"));
                }
            }
            Err(message) => error = Some(message),
        }
    }
    let request_for_settle = request.clone();
    let prepared_for_settle = prepared.clone();
    Ok(Json(
        db(store, move |store| {
            Ok(store.settle_notify_test(
                &workspace_id,
                &request_for_settle,
                &prepared_for_settle,
                response_status,
                error,
            ))
        })
        .await?,
    ))
}

async fn list_notifications(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<NotificationList>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let channel = query_value(query.as_deref(), "channel");
    let unread_only = matches!(
        query_value(query.as_deref(), "unread_only").as_deref(),
        Some("1" | "true" | "yes")
    );
    let limit = query_value(query.as_deref(), "limit").and_then(|value| value.parse().ok());
    Ok(Json(
        db(store, move |store| {
            store.list_notifications(
                workspace_id.as_deref(),
                channel.as_deref(),
                unread_only,
                limit,
            )
        })
        .await?,
    ))
}

async fn read_one(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<NotificationRecord>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.mark_notification_read(&id)).await?,
    ))
}

async fn read_all(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let updated = db(store, move |store| {
        store.mark_all_notifications_read(workspace_id.as_deref())
    })
    .await?;
    Ok(Json(json!({ "ok": true, "updated": updated })))
}
