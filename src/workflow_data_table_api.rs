//! HTTP admission for data_table node dry-runs.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{RawQuery, State};
use axum::routing::post;
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workflow_data_table::DataTableTestRequest;
use serde_json::json;
use std::time::Instant;

pub fn routes() -> Router<Store> {
    Router::new().route("/api/nodes/data_table/test", post(test_data_table))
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

async fn test_data_table(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<DataTableTestRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    operator(&access, &identity)?;
    // The Studio names the workspace in the address. Without this the request
    // acted on the default workspace, whichever one was open.
    if request.workspace_id.is_none() {
        request.workspace_id =
            crate::studio_live_api::query_value(query.as_deref(), "workspace_id");
    }
    let test_mode = if request.apply { "apply" } else { "preview" };
    let started = Instant::now();
    match db(store, move |store| store.test_data_table_node(&request)).await {
        Ok(output) => {
            let mut body = json!({
                "ok": true,
                "test_mode": test_mode,
                "table_id": output.get("table_id").cloned().unwrap_or(json!(null)),
                "table_name": output.get("table_name").cloned().unwrap_or(json!(null)),
                "operation": output.get("operation").cloned().unwrap_or(json!(null)),
                "row": output.get("row").cloned().unwrap_or(json!(null)),
                "rows": output.get("rows").cloned().unwrap_or(json!([])),
                "count": output.get("count").cloned().unwrap_or(json!(0)),
                "output": output,
                "duration_ms": started.elapsed().as_millis() as u64,
            });
            if let Some(object) = body.as_object_mut() {
                object.insert("ok".into(), json!(true));
            }
            Ok(Json(body))
        }
        Err(error) => Ok(Json(json!({
            "ok": false,
            "test_mode": test_mode,
            "error": error.0.to_string(),
            "duration_ms": started.elapsed().as_millis() as u64,
        }))),
    }
}
