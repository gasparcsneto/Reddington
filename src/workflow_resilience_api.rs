//! Studio HTTP admission for run telemetry, workflow templates, and secret-safe export.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{DefaultBodyLimit, Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_resilience::{
    ImportRequest, InstantiatedTemplate, RunTelemetry, WorkflowBundle, WorkflowTemplate,
};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/runs/{id}/telemetry", get(run_telemetry))
        .route("/api/workflow-templates", get(list_templates))
        .route("/api/workflow-templates/{id}", get(read_template))
        .route(
            "/api/workflow-templates/{id}/instantiate",
            post(instantiate_template),
        )
        .route("/api/workflows/{id}/export", get(export_workflow))
        .route(
            "/api/workflows/import",
            post(import_workflow).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/workflows/fetch-url",
            post(fetch_workflow_url).layer(DefaultBodyLimit::max(8 * 1024)),
        )
}

/// What `import` takes, so that what is fetched can be imported.
const MAX_FETCHED_WORKFLOW_BYTES: usize = 256 * 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FetchUrl {
    url: String,
}

#[derive(serde::Serialize)]
struct FetchedWorkflow {
    bundle: WorkflowBundle,
}

/// Fetches a workflow document from an address its user names and hands it
/// back as a bundle. Nothing is written: importing it is the caller's next
/// call, after reading it. The download goes through the HTTP helper and its
/// host policy, with no credential.
async fn fetch_workflow_url(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Json(request): Json<FetchUrl>,
) -> ApiResult<Json<FetchedWorkflow>> {
    operator(&access, &identity)?;
    let answer = reddington::integrations_hub::fetch_document(
        request.url.trim(),
        "workflow",
        MAX_FETCHED_WORKFLOW_BYTES,
    )
    .await?;
    let bundle = reddington::workflow_resilience::bundle_from_fetched(answer)?;
    Ok(Json(FetchedWorkflow { bundle }))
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

async fn run_telemetry(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<i64>,
) -> ApiResult<Json<RunTelemetry>> {
    operator(&access, &identity)?;
    Ok(Json(db(store, move |store| store.run_telemetry(id)).await?))
}

async fn list_templates(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
) -> ApiResult<Json<Vec<WorkflowTemplate>>> {
    operator(&access, &identity)?;
    Ok(Json(reddington::workflow_resilience::templates()))
}

async fn read_template(
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkflowTemplate>> {
    operator(&access, &identity)?;
    Ok(Json(reddington::workflow_resilience::template(&id)?))
}

async fn instantiate_template(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<(StatusCode, Json<InstantiatedTemplate>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let created = db(store, move |store| {
        let created = store.instantiate_template(&id)?;
        store.assign_workflow_workspace(&created.workflow.workflow.id, &workspace_id)?;
        Ok(created)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

async fn export_workflow(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<WorkflowBundle>> {
    operator(&access, &identity)?;
    let revision = crate::query_integer(query, "revision")?;
    Ok(Json(
        db(store, move |store| store.export_workflow(&id, revision)).await?,
    ))
}

async fn import_workflow(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(request): Json<ImportRequest>,
) -> ApiResult<(StatusCode, Json<reddington::model::Revision>)> {
    operator(&access, &identity)?;
    let workspace_id = crate::studio_live_api::query_workspace(query.as_deref())?;
    let revision = db(store, move |store| {
        let revision = store.import_workflow(request)?;
        if revision.revision == 1 {
            store.assign_workflow_workspace(&revision.workflow.id, &workspace_id)?;
        }
        Ok(revision)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(revision)))
}
