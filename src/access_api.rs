//! Who is signed in and what their role allows.
use crate::identity::MemberError;
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use axum::{Extension, Json, Router};
use reddington::access_roles::{self, StudioRole};
use reddington::model::Error;
use reddington::studio_audit::AuditDraft;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/access", get(current))
        .route("/api/access/members", get(members))
        .route("/api/access/members/reload", post(reload))
        .route(
            "/api/access/members/{id}",
            patch(change_role).delete(remove),
        )
}

/// The signed-in owner and the live identity; member changes need both.
fn owner(
    identity: &identity::Config,
    access: &Access,
) -> Result<(std::sync::Arc<identity::Identity>, String), Error> {
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden);
    }
    let identity = identity
        .clone()
        .ok_or_else(|| Error::Invalid("sign-in is off: there are no members to manage".into()))?;
    Ok((identity, access.actor().to_owned()))
}

fn refused(error: MemberError) -> Error {
    match error {
        MemberError::Missing => Error::NotFound,
        MemberError::Refused(message) => Error::Invalid(message),
    }
}

/// Member changes are recorded in the audit log, with who made them.
async fn record(store: Store, member: String, action: &'static str, summary: String) {
    let _ = db(store, move |store| {
        store.record_audit(
            AuditDraft {
                workspace_id: "default",
                entity_type: "workspace",
                entity_id: &format!("member:{member}"),
                entity_name: &format!("Member {member}"),
                action,
                summary: &summary,
                metadata: json!({ "member": member }),
            },
            now_ms(),
        )
    })
    .await;
}

async fn reload(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    let (identity, actor) = owner(&identity, &access)?;
    let changes = identity.reload_members(&actor).map_err(refused)?;
    let total = ["added", "removed", "changed"]
        .iter()
        .map(|key| changes[key].as_array().map_or(0, Vec::len))
        .sum::<usize>();
    if total > 0 {
        record(
            store,
            "all".into(),
            "update",
            format!("Reloaded members from the sign-in file: {changes}"),
        )
        .await;
    }
    Ok(Json(
        json!({ "changes": changes, "members": identity.members() }),
    ))
}

async fn change_role(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let (identity, actor) = owner(&identity, &access)?;
    let role = body
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid("send the new `role`: owner, editor or viewer".into()))?
        .to_owned();
    identity
        .edit_member(&actor, &id, Some(&role))
        .map_err(refused)?;
    record(
        store,
        id.clone(),
        "update",
        format!("Role of {id} set to {role}"),
    )
    .await;
    Ok(Json(json!({ "members": identity.members() })))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let (identity, actor) = owner(&identity, &access)?;
    identity.edit_member(&actor, &id, None).map_err(refused)?;
    record(store, id.clone(), "delete", format!("Member {id} removed")).await;
    Ok(Json(json!({ "members": identity.members() })))
}

async fn current(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    let role = access.studio_role().ok_or(Error::Forbidden)?;
    Ok(Json(json!({
        "auth_required": identity.is_some(),
        "actor": access.actor(),
        "role": role.as_str(),
        "can": {
            "read": true,
            "edit": role >= StudioRole::Editor,
            "admin": role >= StudioRole::Owner,
        },
        "roles": access_roles::describe(),
    })))
}

async fn members(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    if access.studio_role() != Some(StudioRole::Owner) {
        return Err(Error::Forbidden.into());
    }
    Ok(Json(json!({
        "auth_required": identity.is_some(),
        "members": identity.as_ref().map(|identity| identity.members()).unwrap_or_default(),
    })))
}
