//! Studio HTTP admission for session checkpoints, teleport, and Side Chat.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::session_checkpoints::{
    ChatCheckpointDraft, CheckpointDraft, CheckpointQuery, CheckpointUpdate, CheckpointView,
    TeleportBundle, TeleportRequest, TeleportResult,
};
use reddington::side_chat::{
    SideChatMessage, SideChatMessageDraft, SideChatPromote, SideChatPromotion, SideChatQuery,
    SideChatThread, SideChatThreadDraft, SideChatThreadUpdate, SideChatTurn,
};
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/checkpoints",
            get(list_checkpoints)
                .post(create_checkpoint)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/checkpoints/from-run",
            post(checkpoint_from_run).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/checkpoints/from-chat",
            post(checkpoint_from_chat).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/checkpoints/import",
            post(import_checkpoint).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/checkpoints/{id}",
            get(read_checkpoint)
                .put(update_checkpoint)
                .delete(delete_checkpoint)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/checkpoints/{id}/teleport",
            post(teleport_checkpoint).layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/checkpoints/{id}/resume",
            post(resume_checkpoint).layer(DefaultBodyLimit::max(1024)),
        )
        .route("/api/checkpoints/{id}/export", get(export_checkpoint))
        .route(
            "/api/side-chat/threads",
            get(list_threads)
                .post(create_thread)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/side-chat/threads/{id}",
            get(read_thread)
                .put(update_thread)
                .delete(delete_thread)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route(
            "/api/side-chat/threads/{id}/messages",
            get(list_messages)
                .post(post_message)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/side-chat/threads/{id}/promote",
            post(promote_thread).layer(DefaultBodyLimit::max(8 * 1024)),
        )
}

fn operator(access: &Access, identity: &identity::Config) -> Result<String, Error> {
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
    Ok(actor.to_owned())
}

#[derive(Deserialize)]
struct RunCheckpointBody {
    run_id: i64,
    label: String,
}

async fn list_checkpoints(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<CheckpointView>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_session_checkpoints(&CheckpointQuery {
                workspace_id: Some(workspace_id),
                ..CheckpointQuery::default()
            })
        })
        .await?,
    ))
}

async fn create_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<CheckpointDraft>,
) -> ApiResult<(StatusCode, Json<CheckpointView>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let created = db(store, move |store| {
        let created = store.create_session_checkpoint(draft, now_ms())?;
        store.assign_checkpoint_workspace(&created.id, &workspace_id)?;
        store.session_checkpoint(&created.id)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn read_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<CheckpointView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.session_checkpoint(&id)).await?,
    ))
}

async fn update_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<CheckpointUpdate>,
) -> ApiResult<Json<CheckpointView>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_session_checkpoint(&id, update, now_ms())
        })
        .await?,
    ))
}

async fn delete_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_session_checkpoint(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn teleport_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<TeleportRequest>,
) -> ApiResult<Json<TeleportResult>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.teleport_checkpoint(&id, request, now_ms())
        })
        .await?,
    ))
}

async fn resume_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<(StatusCode, Json<reddington::model::Admission>)> {
    operator(&access, &identity)?;
    let workspace = crate::studio_live_api::query_workspace(query.as_deref())?;
    let admission = db(store, move |store| {
        store.continue_workflow_checkpoint(&id, &workspace, now_ms())
    })
    .await?;
    let status = if admission.reused {
        StatusCode::OK
    } else {
        StatusCode::ACCEPTED
    };
    Ok((status, Json(admission)))
}

async fn export_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<TeleportBundle>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.export_checkpoint(&id)).await?,
    ))
}

async fn import_checkpoint(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(bundle): Json<TeleportBundle>,
) -> ApiResult<(StatusCode, Json<CheckpointView>)> {
    operator(&access, &identity)?;
    let created = db(store, move |store| {
        store.import_checkpoint(bundle, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn checkpoint_from_run(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(body): Json<RunCheckpointBody>,
) -> ApiResult<(StatusCode, Json<CheckpointView>)> {
    operator(&access, &identity)?;
    let created = db(store, move |store| {
        store.checkpoint_from_run(body.run_id, body.label, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn checkpoint_from_chat(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<ChatCheckpointDraft>,
) -> ApiResult<(StatusCode, Json<CheckpointView>)> {
    operator(&access, &identity)?;
    let created = db(store, move |store| {
        store.checkpoint_from_chat(draft, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn list_threads(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<SideChatThread>>> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    Ok(Json(
        db(store, move |store| {
            store.list_side_chat_threads(&SideChatQuery {
                workspace_id: Some(workspace_id),
                ..SideChatQuery::default()
            })
        })
        .await?,
    ))
}

async fn create_thread(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(draft): Json<SideChatThreadDraft>,
) -> ApiResult<(StatusCode, Json<SideChatThread>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let created = db(store, move |store| {
        let created = store.create_side_chat_thread(draft, now_ms())?;
        store.assign_side_chat_workspace(&created.id, &workspace_id)?;
        store.side_chat_thread(&created.id)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn read_thread(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<SideChatThread>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.side_chat_thread(&id)).await?,
    ))
}

async fn update_thread(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<SideChatThreadUpdate>,
) -> ApiResult<Json<SideChatThread>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_side_chat_thread(&id, update, now_ms())
        })
        .await?,
    ))
}

async fn delete_thread(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_side_chat_thread(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_messages(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<SideChatMessage>>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.list_side_chat_messages(&id)).await?,
    ))
}

async fn post_message(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(draft): Json<SideChatMessageDraft>,
) -> ApiResult<(StatusCode, Json<SideChatTurn>)> {
    operator(&access, &identity)?;
    // Read under the lock, ask the model outside it, store under it again.
    let (thread, asked) = (id.clone(), draft.clone());
    let ask = db(store.clone(), move |store| {
        store.prepare_side_chat_reply(&thread, &asked)
    })
    .await?;
    let mut answered = None;
    let mut silent = Vec::new();
    for provider in ask.providers {
        let provider_id = provider.id.clone();
        let reply =
            reddington::workflow_model::dispatch(&reddington::workflow_model::DispatchRequest {
                model_id: provider.model_id.clone(),
                provider,
                prompt: ask.prompt.clone(),
                skill_markdown: None,
                images: Vec::new(),
                system_prompt: Some(ask.system_prompt.clone()),
            })
            .await;
        match reply {
            Ok(reply) => {
                answered = Some((provider_id, reply));
                break;
            }
            Err(_) => silent.push(provider_id),
        }
    }
    let Some((provider_id, reply)) = answered else {
        return Err(Error::Conflict(format!(
            "no provider answered the side chat (asked: {}); nothing was stored",
            silent.join(", ")
        ))
        .into());
    };
    let created = db(store, move |store| {
        store.post_side_chat_message(&id, draft, &reply, &provider_id, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn promote_thread(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<SideChatPromote>,
) -> ApiResult<Json<SideChatPromotion>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.promote_side_chat(&id, request, now_ms())
        })
        .await?,
    ))
}
