//! HTTP admission for workspace structured data tables.
use crate::identity::{self, Access};
use crate::{ApiResult, Store, db};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch};
use axum::{Extension, Json, Router};
use reddington::model::Error;
use reddington::workspace_tables::{
    CreateTableRequest, InsertRowRequest, RowQuery, UpdateRowRequest, WorkspaceTable,
    WorkspaceTableRow, rows_to_csv,
};
use serde_json::{Value, json};

pub fn routes() -> Router<Store> {
    Router::new()
        .route("/api/tables", get(list_tables).post(create_table))
        .route("/api/tables/{id}", get(read_table).delete(delete_table))
        .route("/api/tables/{id}/rows", get(list_rows).post(insert_row))
        .route(
            "/api/tables/{id}/rows/{row_id}",
            patch(update_row).delete(delete_row),
        )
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
            return Some(percent_decode(&value.replace('+', " ")));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (from_hex(bytes[index + 1]), from_hex(bytes[index + 2]))
        {
            output.push((hi << 4) | lo);
            index += 3;
        } else {
            output.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn row_query(query: Option<&str>) -> RowQuery {
    RowQuery {
        q: query_value(query, "q"),
        filter_field: query_value(query, "filter_field"),
        filter_value: query_value(query, "filter_value"),
        limit: query_value(query, "limit").and_then(|value| value.parse().ok()),
    }
}

async fn list_tables(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    operator(&access, &identity)?;
    let workspace_id = query_value(query.as_deref(), "workspace_id");
    let tables = db(store, move |store| {
        store.list_workspace_tables(workspace_id.as_deref())
    })
    .await?;
    Ok(Json(json!({ "tables": tables })))
}

async fn create_table(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    RawQuery(query): RawQuery,
    Json(mut request): Json<CreateTableRequest>,
) -> ApiResult<(StatusCode, Json<WorkspaceTable>)> {
    operator(&access, &identity)?;
    // The Studio names the workspace in the address. Without this the request
    // acted on the default workspace, whichever one was open.
    if request.workspace_id.is_none() {
        request.workspace_id =
            crate::studio_live_api::query_value(query.as_deref(), "workspace_id");
    }
    let table = db(store, move |store| store.create_workspace_table(&request)).await?;
    Ok((StatusCode::CREATED, Json(table)))
}

async fn read_table(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceTable>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.get_workspace_table(&id)).await?,
    ))
}

async fn delete_table(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
) -> ApiResult<Json<WorkspaceTable>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| store.delete_workspace_table(&id)).await?,
    ))
}

async fn list_rows(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    RawQuery(query): RawQuery,
) -> Result<Response, crate::ApiError> {
    operator(&access, &identity)?;
    let format = query_value(query.as_deref(), "format").unwrap_or_else(|| "json".into());
    let parsed = row_query(query.as_deref());
    let (table, rows) = db(store, move |store| {
        store.list_workspace_table_rows(&id, &parsed)
    })
    .await?;
    if format == "csv" {
        let csv = rows_to_csv(&table, &rows);
        let mut response = csv.into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/csv; charset=utf-8"),
        );
        response.headers_mut().insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_str(&format!(
                "attachment; filename=\"{}.csv\"",
                table.name.replace('"', "")
            ))
            .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"table.csv\"")),
        );
        return Ok(response);
    }
    Ok(Json(json!({
        "table": table,
        "rows": rows,
        "count": rows.len(),
    }))
    .into_response())
}

async fn insert_row(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path(id): Path<String>,
    Json(request): Json<InsertRowRequest>,
) -> ApiResult<(StatusCode, Json<WorkspaceTableRow>)> {
    operator(&access, &identity)?;
    let row = db(store, move |store| {
        store.insert_workspace_table_row(&id, &request)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(row)))
}

async fn update_row(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, row_id)): Path<(String, String)>,
    Json(request): Json<UpdateRowRequest>,
) -> ApiResult<Json<WorkspaceTableRow>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.update_workspace_table_row(&id, &row_id, &request)
        })
        .await?,
    ))
}

async fn delete_row(
    State(store): State<Store>,
    Extension(identity): Extension<identity::Config>,
    Extension(access): Extension<Access>,
    Path((id, row_id)): Path<(String, String)>,
) -> ApiResult<Json<WorkspaceTableRow>> {
    operator(&access, &identity)?;
    Ok(Json(
        db(store, move |store| {
            store.delete_workspace_table_row(&id, &row_id)
        })
        .await?,
    ))
}
