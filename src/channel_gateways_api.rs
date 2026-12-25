//! HTTP surface and reply supervisor for channel gateways.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Extension, Json, Router};
use reddington::channel_gateways::{self as channels, ChannelGateway, GatewayDraft, Inbound};
use reddington::model::Error;
use serde_json::{Value, json};
use std::time::Duration;

pub fn routes() -> Router<Store> {
    let small = || DefaultBodyLimit::max(16 * 1024);
    Router::new()
        .route("/api/channels", get(list).post(create).layer(small()))
        .route(
            "/api/channels/{id}",
            get(read).patch(toggle).delete(remove).layer(small()),
        )
        .route("/api/channels/{id}/messages", get(messages))
        .route("/api/channels/{id}/send", post(send).layer(small()))
        .route(
            "/api/channels/{id}/routine-deliveries",
            get(deliveries).post(add_delivery).layer(small()),
        )
        .route(
            "/api/channels/{id}/routine-deliveries/{rule}",
            delete(remove_delivery),
        )
}

/// The webhook the channel calls. It carries no operator session: each
/// request is authenticated by the channel's own signature or secret.
pub fn public_routes() -> Router<Store> {
    Router::new().route(
        "/api/channels/{id}/inbound",
        post(inbound).layer(DefaultBodyLimit::max(channels::MAX_INBOUND_BYTES)),
    )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<(), Error> {
    if identity.is_some() && !access.authenticated_operator() {
        return Err(Error::Forbidden);
    }
    if !access.operator() || !reddington::model::valid_id(access.actor()) {
        return Err(Error::Forbidden);
    }
    Ok(())
}

fn present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

fn view(gateway: &ChannelGateway) -> Value {
    let mut view = serde_json::to_value(gateway).unwrap_or_default();
    view["token_present"] = json!(present(&gateway.token_env));
    view["secret_present"] = json!(present(&gateway.secret_env));
    view["inbound_path"] = json!(format!("/api/channels/{}/inbound", gateway.id));
    view["verification"] = json!(match gateway.channel.as_str() {
        "telegram" => "X-Telegram-Bot-Api-Secret-Token header (setWebhook secret_token)",
        "slack" => "X-Slack-Signature (signing secret, HMAC-SHA256)",
        _ => "X-Reddington-Channel-Secret header (shared secret)",
    });
    view
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let gateways = db(store, |store| store.list_channel_gateways()).await?;
    Ok(Json(json!({
        "gateways": gateways.iter().map(view).collect::<Vec<_>>(),
        "local_hosts_allowed": channels::local_allowed(),
    })))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    reddington::credential_profiles::reject_raw_secret_fields(&body)?;
    let draft: GatewayDraft = serde_json::from_value(body).map_err(|_| {
        Error::Invalid(
            "invalid gateway payload: send environment variable names, never secret values".into(),
        )
    })?;
    let created = db(store, move |store| {
        store.create_channel_gateway(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(view(&created))))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let gateway = db(store, move |store| store.channel_gateway(&id)).await?;
    Ok(Json(view(&gateway)))
}

async fn toggle(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let enabled = body
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::Invalid("send `enabled` as true or false".into()))?;
    let gateway = db(store, move |store| {
        store.set_channel_gateway_enabled(&id, enabled, now_ms())
    })
    .await?;
    Ok(Json(view(&gateway)))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_channel_gateway(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn messages(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let messages = db(store, move |store| store.list_channel_messages(&id, 100)).await?;
    Ok(Json(json!({ "messages": messages })))
}

async fn send(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let field = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let (Some(peer), Some(text)) = (field("chat_id"), field("text")) else {
        return Err(Error::Invalid("send `chat_id` and `text`".into()).into());
    };
    let gateway = db(store.clone(), move |store| store.channel_gateway(&id)).await?;
    let outcome = channels::send(&gateway, peer, text, field("thread_id")).await;
    let (peer, text, detail) = (
        peer.to_owned(),
        text.to_owned(),
        outcome.clone().err().unwrap_or_default(),
    );
    let status = if outcome.is_ok() { "sent" } else { "failed" };
    let gateway_id = gateway.id.clone();
    let message_id = db(store, move |store| {
        store.insert_channel_message(
            &gateway_id,
            "out",
            &peer,
            "operator",
            None,
            &text,
            None,
            None,
            status,
            &detail,
            now_ms(),
        )
    })
    .await?;
    match outcome {
        Ok(()) => Ok(Json(json!({ "sent": true, "message_id": message_id }))),
        Err(reason) => Err(Error::Invalid(reason).into()),
    }
}

async fn deliveries(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let rules = db(store, move |store| {
        store.channel_gateway(&id)?;
        store.list_channel_routine_deliveries(&id)
    })
    .await?;
    Ok(Json(json!({ "deliveries": rules })))
}

async fn add_delivery(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    operator(&access, &identity)?;
    let field = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let (Some(peer), Some(profile)) = (field("chat_id"), field("profile")) else {
        return Err(Error::Invalid("send `chat_id` and `profile`".into()).into());
    };
    let routine = field("routine_key");
    let rule = db(store, move |store| {
        store.create_channel_routine_delivery(&id, &peer, &profile, routine.as_deref(), now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rule)))
}

async fn remove_delivery(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, rule)): Path<(String, i64)>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| {
        store.delete_channel_routine_delivery(&id, rule)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn rejected(status: StatusCode, error: &str) -> (StatusCode, Json<Value>) {
    (status, Json(json!({ "ok": false, "error": error })))
}

async fn inbound(
    State(store): State<Store>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    // Unknown, disabled and unverified requests all look the same from outside.
    let denied = || rejected(StatusCode::UNAUTHORIZED, "unauthorized");
    if !reddington::model::valid_id(&id) {
        return denied();
    }
    let Ok(gateway) = db(store.clone(), move |store| store.channel_gateway(&id)).await else {
        return denied();
    };
    let secret = std::env::var(&gateway.secret_env).unwrap_or_default();
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    if !gateway.enabled
        || !channels::verify(&gateway.channel, &secret, &header, &body, now_ms() / 1_000)
    {
        return denied();
    }
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return rejected(StatusCode::BAD_REQUEST, "invalid JSON");
    };
    match channels::parse_inbound(&gateway.channel, &payload) {
        Inbound::Challenge(challenge) => (StatusCode::OK, Json(json!({ "challenge": challenge }))),
        Inbound::Ignored(reason) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "ignored": reason })),
        ),
        Inbound::Message {
            peer,
            sender,
            text,
            external_id,
            thread,
        } => {
            let accepted = db(store, move |store| {
                store.accept_channel_message(
                    &gateway,
                    &peer,
                    &sender,
                    &text,
                    external_id.as_deref(),
                    thread.as_deref(),
                    now_ms(),
                )
            })
            .await;
            match accepted {
                Ok((message, duplicate)) => (
                    StatusCode::OK,
                    Json(
                        json!({ "ok": true, "message_id": message.id, "run_id": message.run_id,
                                 "status": message.status, "duplicate": duplicate }),
                    ),
                ),
                Err(crate::ApiError(Error::Capacity)) => {
                    rejected(StatusCode::TOO_MANY_REQUESTS, "queue is full")
                }
                Err(_) => rejected(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "could not start the workflow",
                ),
            }
        }
    }
}

/// Sends replies for finished runs and forwards routine inbox items.
pub async fn supervise(store: Store) {
    loop {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let finished = db(store.clone(), |store| store.channel_finished_messages(20)).await;
        for (message, gateway, run) in finished.unwrap_or_default() {
            let (status, detail) = if run.state != "succeeded" {
                ("failed", format!("run ended as {}", run.state))
            } else if gateway.reply_mode != "auto" {
                ("no_reply", "reply_mode is none".to_owned())
            } else {
                match channels::reply_text(&run, &gateway.reply_field) {
                    None => (
                        "no_reply",
                        format!("run output has no `{}` text", gateway.reply_field),
                    ),
                    Some(text) => {
                        let sent = channels::send(
                            &gateway,
                            &message.peer,
                            &text,
                            message.thread.as_deref(),
                        )
                        .await;
                        let (out_status, out_detail) = match &sent {
                            Ok(()) => ("sent", String::new()),
                            Err(reason) => ("failed", reason.clone()),
                        };
                        let (gateway_id, peer, thread, run_id) = (
                            gateway.id.clone(),
                            message.peer.clone(),
                            message.thread.clone(),
                            message.run_id,
                        );
                        let detail = out_detail.clone();
                        let _ = db(store.clone(), move |store| {
                            store.insert_channel_message(
                                &gateway_id,
                                "out",
                                &peer,
                                "workflow",
                                thread.as_deref(),
                                &text,
                                None,
                                run_id,
                                out_status,
                                &detail,
                                now_ms(),
                            )
                        })
                        .await;
                        match sent {
                            Ok(()) => ("replied", String::new()),
                            Err(reason) => ("failed", reason),
                        }
                    }
                }
            };
            let _ = db(store.clone(), move |store| {
                store.settle_channel_message(message.id, status, &detail, now_ms())
            })
            .await;
        }
        let due = db(store.clone(), |store| {
            store.channel_due_routine_forwards(now_ms())
        })
        .await;
        for forward in due.unwrap_or_default() {
            let sent = channels::send(&forward.gateway, &forward.peer, &forward.text, None).await;
            let (status, detail) = match &sent {
                Ok(()) => ("sent", String::new()),
                Err(reason) => ("failed", reason.clone()),
            };
            let ok = sent.is_ok();
            let _ = db(store.clone(), move |store| {
                store.insert_channel_message(
                    &forward.gateway.id,
                    "out",
                    &forward.peer,
                    "routine",
                    None,
                    &forward.text,
                    None,
                    None,
                    status,
                    &detail,
                    now_ms(),
                )?;
                store.settle_channel_routine_forward(
                    forward.rule_id,
                    forward.inbox_id,
                    ok,
                    now_ms(),
                )
            })
            .await;
        }
    }
}
