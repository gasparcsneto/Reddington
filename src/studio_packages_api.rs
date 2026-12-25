//! HTTP surface for shareable `.reddington.json` packages.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db, now_ms};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::studio_packages::{ExportRequest, ImportPackage, MAX_PACKAGE_BYTES};
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    let large = || DefaultBodyLimit::max(MAX_PACKAGE_BYTES + 64 * 1024);
    Router::new()
        .route("/api/packages", get(list))
        .route(
            "/api/packages/export",
            post(export).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route("/api/packages/inspect", post(inspect).layer(large()))
        .route("/api/packages/import", post(import).layer(large()))
        .route("/api/packages/{id}", get(read).delete(forget))
}

fn member(access: &Access, identity: &identity::Config) -> Result<String, Error> {
    if (identity.is_some() && !access.authenticated_operator())
        || !access.operator()
        || !reddington::model::valid_id(access.actor())
    {
        return Err(Error::Forbidden);
    }
    Ok(access.actor().to_owned())
}

fn workspace(query: Option<&str>) -> Option<String> {
    crate::studio_live_api::query_value(query, "workspace_id")
}

async fn list(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    member(&access, &identity)?;
    let workspace = workspace(query.as_deref());
    let packages = db(store, move |store| {
        store.list_installed_packages(workspace.as_deref())
    })
    .await?;
    Ok(Json(json!({ "packages": packages })))
}

async fn read(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    member(&access, &identity)?;
    let workspace = workspace(query.as_deref());
    let found = db(store, move |store| {
        store
            .list_installed_packages(workspace.as_deref())?
            .into_iter()
            .find(|package| package["id"] == json!(id))
            .ok_or(Error::NotFound)
    })
    .await?;
    Ok(Json(found))
}

async fn forget(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<StatusCode> {
    member(&access, &identity)?;
    let workspace = workspace(query.as_deref());
    db(store, move |store| {
        store.forget_installed_package(workspace.as_deref(), &id)
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn export(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    member(&access, &identity)?;
    let mut request: ExportRequest = serde_json::from_value(body)
        .map_err(|error| Error::Invalid(format!("invalid export request: {error}")))?;
    request.workspace_id = request.workspace_id.or_else(|| workspace(query.as_deref()));
    if !reddington::model::valid_id(&request.id) || request.name.trim().is_empty() {
        return Err(Error::Invalid("give the package an `id` and a `name`".into()).into());
    }
    Ok(Json(
        db(store, move |store| store.export_package(&request, now_ms())).await?,
    ))
}

fn package_of(body: &Value) -> Result<&Value, Error> {
    body.get("package")
        .filter(|package| package.is_object())
        .ok_or_else(|| Error::Invalid("send the package JSON as `package`".into()))
}

async fn inspect(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    member(&access, &identity)?;
    let package = package_of(&body)?.clone();
    let workspace = body
        .get("workspace_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| workspace(query.as_deref()));
    Ok(Json(
        db(store, move |store| {
            store.inspect_package(&package, workspace.as_deref())
        })
        .await?,
    ))
}

async fn import(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(body): Json<Value>,
) -> ApiResult<Json<Value>> {
    let actor = member(&access, &identity)?;
    package_of(&body)?;
    let mut request: ImportPackage = serde_json::from_value(body)
        .map_err(|error| Error::Invalid(format!("invalid import request: {error}")))?;
    request.workspace_id = request.workspace_id.or_else(|| workspace(query.as_deref()));
    Ok(Json(
        db(store, move |store| {
            store.import_package(request, &actor, now_ms())
        })
        .await?,
    ))
}
