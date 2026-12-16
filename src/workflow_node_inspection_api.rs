use crate::Store;
use crate::profile_resource_api::{HttpResult, Operator, invalid_page};
use axum::extract::{Path, RawQuery, State};
use axum::routing::get;
use axum::{Json, Router};
use reddington::workflow_node_inspection::{Inspection, Selection};

const INVALID_QUERY: &str = "Select metadata, one input port or the output";

pub fn routes() -> Router<Store> {
    Router::new().route("/api/runs/{run}/steps/{node}/inspection", get(inspect))
}

fn selection(raw: Option<&str>) -> HttpResult<Selection> {
    let mut payload = None;
    let mut port = None;
    if let Some(text) = raw.filter(|text| !text.is_empty()) {
        for part in text.split('&') {
            match part.split_once('=') {
                Some(("payload", value)) if payload.is_none() => payload = Some(value),
                Some(("port", value)) if port.is_none() => port = Some(value),
                _ => return Err(invalid_page(INVALID_QUERY)),
            }
        }
    }
    match (payload, port) {
        (None, None) => Ok(Selection::Metadata),
        (Some("input"), Some(port)) => Ok(Selection::Input(port.to_owned())),
        (Some("output"), None) => Ok(Selection::Output),
        _ => Err(invalid_page(INVALID_QUERY)),
    }
}

async fn inspect(
    operator: Operator,
    State(store): State<Store>,
    Path((run, node)): Path<(i64, String)>,
    RawQuery(query): RawQuery,
) -> HttpResult<Json<Inspection>> {
    let selection = selection(query.as_deref())?;
    operator
        .run(store, move |store, scope, _| {
            store.inspect_workflow_node(scope, run, &node, selection)
        })
        .await
        .map(Json)
}
