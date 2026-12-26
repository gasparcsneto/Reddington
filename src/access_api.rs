//! Who is signed in and what their role allows.
use crate::identity::{self, Access};
use crate::identity::{MemberChange, MemberError};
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

/// Member changes need sign-in to be on. Who may make them is decided by the
/// identity itself, under its edit lock, from the caller's live session.
fn members_of(identity: &identity::Config) -> Result<std::sync::Arc<identity::Identity>, Error> {
    identity
        .clone()
        .ok_or_else(|| Error::Invalid("sign-in is off: there are no members to manage".into()))
}

fn refused(error: &MemberError) -> Error {
    match error {
        MemberError::Missing => Error::NotFound,
        MemberError::Forbidden => Error::Forbidden,
        MemberError::Refused(message) => Error::Invalid(message.clone()),
        MemberError::Failed(message) => {
            Error::Storage(format!("the member change was not applied: {message}"))
        }
    }
}

fn describe(change: &MemberChange, outcome: &str) -> (String, &'static str, String, Value) {
    let member = change.member.clone().unwrap_or_else(|| "all".into());
    let (action, summary) = match change.action {
        "role" => (
            "update",
            format!(
                "Role of {member} set to {} (was {})",
                change.to_role.as_deref().unwrap_or("unknown"),
                change.from_role.as_deref().unwrap_or("unknown")
            ),
        ),
        "remove" => (
            "delete",
            format!(
                "Member {member} removed (was {})",
                change.from_role.as_deref().unwrap_or("unknown")
            ),
        ),
        _ => (
            "update",
            format!(
                "Reloaded members from the sign-in file: added {:?}, removed {:?}, changed {:?}",
                change.added, change.removed, change.changed
            ),
        ),
    };
    let metadata = json!({
        "member": member, "change": change.action, "outcome": outcome,
        "actor": change.actor, "actor_role": "owner",
        "from_role": change.from_role, "to_role": change.to_role,
        "added": change.added, "removed": change.removed, "changed": change.changed,
    });
    (member, action, summary, metadata)
}

/// Writes the audit entry of a member change. Called before the change is
/// applied: a change that cannot be recorded is not made.
fn record(
    store: &mut reddington::sqlite::SqliteStore,
    change: &MemberChange,
    outcome: &str,
    note: Option<&str>,
) -> Result<(), String> {
    let (member, action, mut summary, metadata) = describe(change, outcome);
    if let Some(note) = note {
        summary = format!("{summary} — {note}");
    }
    store
        .record_audit(
            AuditDraft {
                workspace_id: "default",
                entity_type: "workspace",
                entity_id: &format!("member:{member}"),
                entity_name: &format!("Member {member}"),
                action,
                summary: &summary,
                metadata,
            },
            now_ms(),
        )
        .map(|_| ())
        .map_err(|error| format!("the audit log could not be written: {error}"))
}

/// A refused or failed attempt is recorded too, without the change's effect.
fn record_attempt(
    store: &mut reddington::sqlite::SqliteStore,
    access: &Access,
    change: &'static str,
    member: Option<&str>,
    error: &MemberError,
) {
    let (outcome, reason) = match error {
        MemberError::Missing => ("refused", "no such member".to_owned()),
        MemberError::Forbidden => ("refused", "the caller is not a signed-in owner".to_owned()),
        MemberError::Refused(message) => ("refused", message.clone()),
        MemberError::Failed(message) => ("not_applied", message.clone()),
    };
    let attempt = MemberChange {
        actor: access.actor().to_owned(),
        action: change,
        member: member.map(str::to_owned),
        from_role: None,
        to_role: None,
        added: Vec::new(),
        removed: Vec::new(),
        changed: Vec::new(),
    };
    let target = member.unwrap_or("all");
    let entry = store.record_audit(
        AuditDraft {
            workspace_id: "default",
            entity_type: "workspace",
            entity_id: &format!("member:{target}"),
            entity_name: &format!("Member {target}"),
            action: if change == "remove" {
                "delete"
            } else {
                "update"
            },
            summary: &format!("Member change ({change}) {outcome}: {reason}"),
            metadata: json!({
                "member": target, "change": change, "outcome": outcome,
                "actor": attempt.actor, "actor_role": access.role_name(),
            }),
        },
        now_ms(),
    );
    if let Err(error) = entry {
        eprintln!(
            "audit: a {outcome} member change by {} was not recorded: {error}",
            attempt.actor
        );
    }
}

async fn reload(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Value>> {
    let identity = members_of(&identity)?;
    let members = identity.clone();
    let change = db(store, move |store| {
        let outcome =
            members.reload_members(&access, |change| record(store, change, "applied", None));
        outcome.map_err(|error| {
            record_attempt(store, &access, "reload", None, &error);
            refused(&error)
        })
    })
    .await?;
    Ok(Json(json!({
        "changes": {"added": change.added, "removed": change.removed, "changed": change.changed},
        "members": identity.members(),
    })))
}

async fn change_role(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let identity = members_of(&identity)?;
    let role = body
        .get("role")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid("send the new `role`: owner, editor or viewer".into()))?
        .to_owned();
    edit(store, identity.clone(), access, id, Some(role)).await?;
    Ok(Json(json!({ "members": identity.members() })))
}

async fn remove(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let identity = members_of(&identity)?;
    edit(store, identity.clone(), access, id, None).await?;
    Ok(Json(json!({ "members": identity.members() })))
}

/// One member edit: authorised, recorded and applied while the store is held,
/// so the audit entry and the change cannot be separated.
async fn edit(
    store: Store,
    identity: std::sync::Arc<identity::Identity>,
    access: Access,
    id: String,
    role: Option<String>,
) -> ApiResult<()> {
    db(store, move |store| {
        let kind = if role.is_some() { "role" } else { "remove" };
        let outcome = identity.edit_member(&access, &id, role.as_deref(), |change| {
            record(store, change, "applied", None)
        });
        match outcome {
            Ok(_) => Ok(()),
            Err(error) => {
                record_attempt(store, &access, kind, Some(&id), &error);
                Err(refused(&error))
            }
        }
    })
    .await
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
