//! Studio HTTP admission for the persistent skills registry.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::skill_registry::{SkillDraft, SkillQuery, SkillUpdate, StudioSkill};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/studio-skills",
            get(list)
                .post(create)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/studio-skills/{id}",
            get(read)
                .put(update)
                .delete(remove)
                .layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(
            "/api/studio-skills/markdown/import",
            post(import_markdown).layer(DefaultBodyLimit::max(80 * 1024)),
        )
        .route("/api/studio-skills/{id}/markdown", get(export_markdown))
        .route(
            "/api/studio-skills/{id}/content",
            axum::routing::put(edit_content).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route("/api/studio-skills/{id}/enable", post(enable))
        .route("/api/studio-skills/{id}/disable", post(disable))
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

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<StudioSkill>>> {
    operator(&access, &identity)?;
    let query = parse_skill_query(query.as_deref());
    Ok(Json(
        db(store, move |store| store.list_studio_skills(&query)).await?,
    ))
}

fn parse_skill_query(raw: Option<&str>) -> SkillQuery {
    let mut query = SkillQuery::default();
    let Some(raw) = raw else {
        return query;
    };
    for pair in raw.split('&') {
        let mut parts = pair.splitn(2, '=');
        match (parts.next(), parts.next()) {
            (Some("q"), Some(value)) => query.q = Some(value.replace('+', " ")),
            (Some("enabled"), Some("true" | "1")) => query.enabled = Some(true),
            (Some("enabled"), Some("false" | "0")) => query.enabled = Some(false),
            _ => {}
        }
    }
    query
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<StudioSkill>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.studio_skill(&id)).await?))
}

async fn create(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(draft): Json<SkillDraft>,
) -> ApiResult<(StatusCode, Json<StudioSkill>)> {
    let actor = operator(&access, &identity)?;
    draft.validate()?;
    let skill = db(store, move |store| {
        let skill = store.create_studio_skill(draft, now_ms())?;
        store.snapshot_skill_version(&skill.id, &actor, None, now_ms())?;
        Ok(skill)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(skill)))
}

async fn update(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<SkillUpdate>,
) -> ApiResult<Json<StudioSkill>> {
    let actor = operator(&access, &identity)?;
    update.validate()?;
    Ok(Json(
        db(store, move |store| {
            let skill = store.update_studio_skill(&id, update, now_ms())?;
            store.snapshot_skill_version(&id, &actor, None, now_ms())?;
            Ok(skill)
        })
        .await?,
    ))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_studio_skill(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn enable(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<StudioSkill>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.set_studio_skill_enabled_recorded(&id, true, &actor, now_ms())
        })
        .await?,
    ))
}

async fn disable(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<StudioSkill>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.set_studio_skill_enabled_recorded(&id, false, &actor, now_ms())
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MarkdownImport {
    markdown: String,
    #[serde(default)]
    commit: bool,
}

async fn import_markdown(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<MarkdownImport>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let actor = operator(&access, &identity)?;
    let draft = reddington::skill_markdown::parse(&request.markdown)?;
    if !request.commit {
        return Ok((
            StatusCode::OK,
            Json(json!({"draft": draft, "committed": false})),
        ));
    }
    let skill = db(store, move |store| {
        store.import_skill_markdown(&request.markdown, &actor, now_ms())
    })
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({"skill": skill, "committed": true})),
    ))
}

async fn export_markdown(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let markdown = db(store, move |store| {
        reddington::skill_markdown::export(&store.studio_skill(&id)?)
    })
    .await?;
    Ok(Json(json!({"filename": "SKILL.md", "markdown": markdown})))
}

async fn edit_content(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(update): Json<SkillUpdate>,
) -> ApiResult<Json<StudioSkill>> {
    let actor = operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.edit_studio_skill_recorded(&id, update, &actor, now_ms())
        })
        .await?,
    ))
}
