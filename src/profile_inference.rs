//! Authenticated profile model turns with supervised local streaming.
use crate::identity::{self, Access, Identity};
use crate::inference::{self, BUFFERED_FRAMES, Event, LocalModel, ModelConfig, WINDOW};
use crate::{ApiError, ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::model_turns::{
    ModelTurn, ModelTurnAdmission, ModelTurnDispatch, ModelTurnPolicy, ModelTurnRequest,
    ModelTurnStop,
};
use reddington::skills::SkillAccess;
use reddington::sqlite::SqliteStore;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio::time::Instant;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/agents/{profile}/{session}/model-turns",
            post(start).layer(DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/agents/{profile}/{session}/model-turns/{request_key}",
            get(read),
        )
}

fn refresh_receipt(store: &SqliteStore, turn: ModelTurn) -> reddington::model::Result<ModelTurn> {
    let now = now_ms();
    if turn.state != "running" || now < turn.deadline_ms {
        return Ok(turn);
    }
    store.recover_model_turns(now)?;
    store.model_turn(
        SkillAccess::Profile(&turn.profile),
        &turn.profile,
        &turn.session,
        &turn.request_key,
    )
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, session, key)): Path<(String, String, String)>,
) -> ApiResult<Json<ModelTurn>> {
    let identity = identity.ok_or(Error::Forbidden)?;
    Ok(Json(
        db(store, move |store| {
            identity.with_live_model_login(&access, &profile, |login| {
                let turn = store.model_turn(login.access, &profile, &session, &key)?;
                refresh_receipt(store, turn)
            })
        })
        .await?,
    ))
}

async fn start(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Extension(model): Extension<ModelConfig>,
    Path((profile, session)): Path<(String, String)>,
    Json(request): Json<ModelTurnRequest>,
) -> ApiResult<Response> {
    let identity = identity.ok_or(Error::Forbidden)?;
    let model = model.ok_or(Error::Forbidden)?;
    if access.profile() != Some(profile.as_str()) || !model.allows_profile(&profile) {
        return Err(Error::Forbidden.into());
    }
    if request.skill.is_some() || request.recall_key.is_some() {
        return Err(
            Error::Invalid("Local model context attachments are unavailable".into()).into(),
        );
    }
    let permit = model.reserve();
    let slot_reserved = permit.is_some();
    let config = model.clone();
    let authority = identity.clone();
    let login_access = access.clone();
    let admission = db(store.clone(), move |store| {
        authority.with_live_model_login(&login_access, &profile, |login| {
            let admitted = store.admit_model_turn(
                login,
                &session,
                request,
                ModelTurnPolicy {
                    config_id: &config.config_id,
                    granted: true,
                    slot_reserved,
                },
                || login_access.active().then(now_ms).ok_or(Error::Forbidden),
            )?;
            match admitted {
                ModelTurnAdmission::Existing(turn) => {
                    Ok(ModelTurnAdmission::Existing(refresh_receipt(store, turn)?))
                }
                new => Ok(new),
            }
        })
    })
    .await?;

    let dispatch = match admission {
        ModelTurnAdmission::Admitted(dispatch) => dispatch,
        ModelTurnAdmission::Existing(turn) => {
            return Ok(Json(json!({"reused": true, "turn": turn})).into_response());
        }
    };
    let permit = permit.ok_or(Error::Capacity)?;
    let (tx, rx) = mpsc::channel(BUFFERED_FRAMES);
    tx.try_send(Event::Started {
        turn_id: dispatch.receipt.id,
    })
    .expect("empty stream channel");
    let controller = Attempt {
        store,
        identity,
        access: access.clone(),
    };
    tokio::spawn(controller.run(model, permit, dispatch, tx));
    Ok(inference::stream_response(
        StatusCode::ACCEPTED,
        rx,
        Some(access),
    ))
}

struct Attempt {
    store: Store,
    identity: Arc<Identity>,
    access: Access,
}

impl Attempt {
    async fn run(
        self,
        model: Arc<LocalModel>,
        permit: OwnedSemaphorePermit,
        dispatch: ModelTurnDispatch,
        tx: mpsc::Sender<Event>,
    ) {
        let id = dispatch.receipt.id;
        let remaining = Duration::from_millis(
            dispatch.receipt.deadline_ms.saturating_sub(now_ms()).max(0) as u64,
        );
        let deadline = Instant::now() + remaining.min(WINDOW);
        let result =
            inference::generate(&model, &dispatch.input, &tx, Some(&self.access), deadline).await;
        let problem = match result {
            Ok(output) => {
                let event = Event::finished(&output);
                let profile = dispatch.receipt.profile;
                let access = self.access.clone();
                let identity = self.identity.clone();
                let end_stream = tx.clone();
                let outcome = db(self.store.clone(), move |store| {
                    identity.with_live_model_login(&access, &profile, |login| {
                        store.complete_model_turn(login, id, output, || {
                            if !access.active() {
                                return Err(Error::Forbidden);
                            }
                            if end_stream.is_closed() || Instant::now() >= deadline {
                                return Err(Error::StaleLease);
                            }
                            Ok(now_ms())
                        })
                    })
                })
                .await;
                match outcome {
                    Ok(()) => {
                        drop(permit);
                        inference::notify(&tx, event).await;
                        return;
                    }
                    Err(ApiError(Error::Forbidden)) => ModelTurnStop::SessionEnded,
                    Err(ApiError(Error::StaleLease)) if tx.is_closed() => {
                        ModelTurnStop::Disconnected
                    }
                    Err(ApiError(Error::StaleLease)) => ModelTurnStop::Timeout,
                    Err(_) => ModelTurnStop::ProviderFailed,
                }
            }
            Err(problem) => problem,
        };
        let stopped = db(self.store, move |store| {
            store.stop_model_turn(id, problem, now_ms())
        })
        .await;
        drop(permit);
        if !matches!(
            problem,
            ModelTurnStop::Disconnected | ModelTurnStop::SessionEnded
        ) {
            let (code, message) = if stopped.is_ok() {
                (problem.code(), inference::problem_message(problem))
            } else {
                ("storage", "Local inference outcome could not be recorded")
            };
            inference::notify(
                &tx,
                Event::Error {
                    message: message.into(),
                    code: Some(code.into()),
                },
            )
            .await;
        }
    }
}
