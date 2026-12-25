//! HTTP admission for human-in-the-loop tasks.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_human_input::{HumanTaskQuery, HumanTaskResponse, HumanTaskView};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/human-tasks", get(list_human_tasks))
        .route("/api/human-tasks/{id}", get(get_human_task))
        .route(
            "/api/human-tasks/{id}/respond",
            post(respond_human_task).layer(DefaultBodyLimit::max(64 * 1024)),
        )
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

async fn list_human_tasks(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(raw): RawQuery,
) -> ApiResult<Json<Vec<HumanTaskView>>> {
    operator(&access, &identity)?;
    let query = HumanTaskQuery {
        workspace_id: crate::studio_live_api::query_value(raw.as_deref(), "workspace_id"),
        status: crate::studio_live_api::query_value(raw.as_deref(), "status"),
        run_id: crate::studio_live_api::query_value(raw.as_deref(), "run_id")
            .and_then(|value| value.parse().ok()),
        limit: crate::studio_live_api::query_value(raw.as_deref(), "limit")
            .and_then(|value| value.parse().ok()),
    };
    Ok(Json(
        db(store, move |store| store.list_human_tasks(&query)).await?,
    ))
}

async fn get_human_task(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<HumanTaskView>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.human_task(&id)).await?))
}

async fn respond_human_task(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(response): Json<HumanTaskResponse>,
) -> ApiResult<(StatusCode, Json<HumanTaskView>)> {
    operator(&access, &identity)?;
    let now = now_ms();
    Ok((
        StatusCode::OK,
        Json(
            db(store, move |store| {
                store.respond_human_task(&id, response, now)
            })
            .await?,
        ),
    ))
}
