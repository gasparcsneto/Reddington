//! HTTP admission for the authenticated local skill registry.
use crate::identity::{self, Access, Identity};
use crate::{ApiResult, Store, db, now_ms, query_integer};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Extension, Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::routing::{get, post};
use axum::{Json, Router};
use reddington::model::{Error, Result, valid_id};
use reddington::skills::{
    GrantChange, MAX_SKILL_PACKAGE_BYTES, SkillAccess, SkillAttachment, SkillCatalogEntry,
    SkillEvent, SkillGrant, SkillReference, SkillRevision,
};
use reddington::sqlite::SqliteStore;
use serde::Deserialize;

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/skills/revisions",
            post(draft).layer(DefaultBodyLimit::max(MAX_SKILL_PACKAGE_BYTES)),
        )
        .route("/api/skills/revisions/{id}/{revision}", get(inspect))
        .route("/api/skills/publications", post(publish))
        .route(
            "/api/skills/grants/{profile}/{id}",
            get(grant).put(change_grant),
        )
        .route("/api/skills/events", get(events))
        .route("/api/agents/{profile}/skills", get(catalog))
        .route("/api/agents/{profile}/skills/read", post(read))
}

async fn authorized<T: Send + 'static>(
    store: Store,
    config: identity::Config,
    access: Access,
    operation: impl FnOnce(&mut SqliteStore, SkillAccess<'_>, &Identity) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    let identity = config.ok_or(Error::Forbidden)?;
    db(store, move |store| {
        identity.with_live_skill_access(&access, |scope| operation(store, scope, &identity))
    })
    .await
}

fn validate_reference(reference: &SkillReference) -> Result<()> {
    let digest = &reference.package_sha256;
    if !valid_id(&reference.skill_id)
        || reference.revision < 1
        || digest.len() != 64
        || !digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(Error::Invalid("invalid skill revision or digest".into()));
    }
    Ok(())
}

async fn draft(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<SkillReference>)> {
    let expected_head = query_integer(query, "expected_head")?
        .ok_or_else(|| Error::Invalid("expected_head is required".into()))?;
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if !media_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json")) {
        return Err(Error::Invalid("expected application/json skill package".into()).into());
    }
    let reference = authorized(store, config, access, move |s, scope, _| {
        s.draft_skill(scope, &body, expected_head, now_ms())
    })
    .await?;
    Ok((StatusCode::CREATED, Json(reference)))
}

async fn inspect(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((skill_id, revision)): Path<(String, i64)>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<SkillRevision>> {
    let package_sha256 = query
        .as_deref()
        .and_then(|value| value.strip_prefix("package_sha256="))
        .ok_or_else(|| Error::Invalid("package_sha256 is required".into()))?;
    let reference = SkillReference {
        skill_id,
        revision,
        package_sha256: package_sha256.into(),
    };
    validate_reference(&reference)?;
    Ok(Json(
        authorized(store, config, access, move |s, scope, _| {
            s.inspect_skill(scope, &reference)
        })
        .await?,
    ))
}

async fn publish(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(reference): Json<SkillReference>,
) -> ApiResult<(StatusCode, Json<SkillReference>)> {
    validate_reference(&reference)?;
    authorized(store, config, access, move |s, scope, _| {
        s.publish_skill(scope, &reference, now_ms())?;
        Ok((StatusCode::CREATED, Json(reference)))
    })
    .await
}

async fn grant(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, skill_id)): Path<(String, String)>,
) -> ApiResult<Json<SkillGrant>> {
    Ok(Json(
        authorized(store, config, access, move |s, scope, identity| {
            if !identity.configured_profiles().contains(&profile.as_str()) {
                return Err(Error::Forbidden);
            }
            s.profile_skill_grant(scope, &profile, &skill_id)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum GrantUpdate {
    Grant {
        expected_generation: i64,
        revision: i64,
        package_sha256: String,
    },
    Revoke {
        expected_generation: i64,
    },
}

async fn change_grant(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((profile, skill_id)): Path<(String, String)>,
    Json(update): Json<GrantUpdate>,
) -> ApiResult<Json<SkillGrant>> {
    let (expected_generation, reference) = match update {
        GrantUpdate::Grant {
            expected_generation,
            revision,
            package_sha256,
        } => {
            let reference = SkillReference {
                skill_id: skill_id.clone(),
                revision,
                package_sha256,
            };
            validate_reference(&reference)?;
            (expected_generation, Some(reference))
        }
        GrantUpdate::Revoke {
            expected_generation,
        } => (expected_generation, None),
    };
    if expected_generation < 0 {
        return Err(Error::Invalid("expected_generation must be nonnegative".into()).into());
    }
    Ok(Json(
        authorized(store, config, access, move |s, scope, identity| {
            s.change_skill_grant(
                scope,
                &identity.configured_profiles(),
                GrantChange {
                    profile: &profile,
                    skill_id: &skill_id,
                    reference: reference.as_ref(),
                    expected_generation,
                },
                now_ms(),
            )
        })
        .await?,
    ))
}

async fn events(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Vec<SkillEvent>>> {
    let after = query_integer(query, "after")?.unwrap_or(0);
    Ok(Json(
        authorized(store, config, access, move |s, scope, _| {
            s.skill_events(scope, after, 100)
        })
        .await?,
    ))
}

async fn catalog(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
) -> ApiResult<Json<Vec<SkillCatalogEntry>>> {
    Ok(Json(
        authorized(store, config, access, move |s, scope, _| {
            s.list_profile_skills(scope, &profile)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadRequest {
    reference: SkillReference,
    generation: i64,
}

async fn read(
    State(store): State<Store>,
    Extension(config): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(profile): Path<String>,
    Json(request): Json<ReadRequest>,
) -> ApiResult<Json<SkillAttachment>> {
    validate_reference(&request.reference)?;
    if request.generation < 1 {
        return Err(Error::Invalid("generation must be positive".into()).into());
    }
    Ok(Json(
        authorized(store, config, access, move |s, scope, _| {
            let admission = s.resolve_skill(scope, &profile, &request.reference)?;
            if admission.generation() != request.generation {
                return Err(Error::Forbidden);
            }
            s.attach_skill(scope, &admission)
        })
        .await?,
    ))
}
