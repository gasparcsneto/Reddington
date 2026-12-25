//! HTTP admission for workspace credential profiles.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::credential_profiles::{
    CredentialDraft, CredentialProfile, CredentialTestReport, CredentialUpdate,
    reject_raw_secret_fields,
};
use reddington::model::Error;
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route(
            "/api/credentials",
            get(list_credentials)
                .post(create_credential)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/credentials/env-template", get(env_template))
        .route(
            "/api/credentials/{id}",
            get(read_credential)
                .patch(update_credential)
                .delete(delete_credential)
                .layer(DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/credentials/{id}/test", post(test_credential))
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

async fn list_credentials(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let profiles = db(store, move |store| {
        store.list_credential_profiles(workspace_id.as_deref())
    })
    .await?;
    Ok(Json(json!({ "profiles": profiles })))
}

async fn create_credential(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Value>,
) -> ApiResult<(StatusCode, Json<CredentialProfile>)> {
    operator(&access, &identity)?;
    reject_raw_secret_fields(&body)?;
    let mut draft: CredentialDraft = serde_json::from_value(body)
        .map_err(|_| Error::Invalid("invalid credential profile payload".into()))?;
    if draft.workspace_id.is_none() {
        draft.workspace_id = query_value(query.as_deref(), "workspace_id");
    }
    let created = db(store, move |store| store.create_credential_profile(draft)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn read_credential(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<CredentialProfile>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.credential_profile(&id)).await?,
    ))
}

async fn update_credential(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> ApiResult<Json<CredentialProfile>> {
    operator(&access, &identity)?;
    reject_raw_secret_fields(&body)?;
    let update: CredentialUpdate = serde_json::from_value(body)
        .map_err(|_| Error::Invalid("invalid credential profile payload".into()))?;
    Ok(Json(
        db(store, move |store| {
            store.update_credential_profile(&id, update)
        })
        .await?,
    ))
}

async fn delete_credential(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    operator(&access, &identity)?;
    db(store, move |store| store.delete_credential_profile(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn test_credential(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<CredentialTestReport>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.test_credential_profile(&id)).await?,
    ))
}

async fn env_template(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Response> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let snippet = db(store, move |store| {
        store.credential_env_template(workspace_id.as_deref())
    })
    .await?;
    let mut response = snippet.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    Ok(response)
}
