//! Who is signed in and what their role allows.
use crate::identity::{self, Access};
use crate::{ApiResult, Store};
use axum::routing::get;
use axum::{Extension, Json, Router};
use reddington::access_roles::{self, StudioRole};
use reddington::model::Error;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/access", get(current))
        .route("/api/access/members", get(members))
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
