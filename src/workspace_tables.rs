//! Workspace structured data tables stored as JSON rows in SQLite.
use crate::model::{Error, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA_VERSION: i64 = 46;
const _: () = assert!(SCHEMA_VERSION > crate::workflow_cache::SCHEMA_VERSION);

pub(crate) const MAX_TABLES: i64 = 64;
const MAX_ROWS: i64 = 5_000;
const MAX_COLUMNS: usize = 32;
const MAX_NAME: usize = 64;
const MAX_DESCRIPTION: usize = 240;
const MAX_COLUMN: usize = 32;
const MAX_ROW_KEY: usize = 240;
const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 500;
static ID_SEQ: AtomicU64 = AtomicU64::new(1);

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspace_tables (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    columns_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE(workspace_id, name)
);
CREATE INDEX IF NOT EXISTS workspace_tables_workspace
    ON workspace_tables(workspace_id, updated_at DESC, id);
CREATE TABLE IF NOT EXISTS workspace_table_rows (
    id TEXT PRIMARY KEY,
    table_id TEXT NOT NULL,
    workspace_id TEXT NOT NULL,
    row_key TEXT,
    row_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS workspace_table_rows_table
    ON workspace_table_rows(table_id, updated_at DESC, id);
CREATE INDEX IF NOT EXISTS workspace_table_rows_key
    ON workspace_table_rows(table_id, row_key);
PRAGMA user_version=46;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableColumn {
    pub name: String,
    #[serde(default = "default_column_type")]
    pub r#type: String,
}

fn default_column_type() -> String {
    "string".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceTable {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub description: String,
    pub columns: Vec<TableColumn>,
    pub row_count: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceTableRow {
    pub id: String,
    pub table_id: String,
    pub workspace_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub row_key: Option<String>,
    pub row: Map<String, Value>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateTableRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub columns: Vec<TableColumn>,
}

impl CreateTableRequest {
    pub(crate) fn validate_definition(&self) -> Result<()> {
        if !valid_table_name(&self.name) {
            return Err(Error::Invalid(
                "table name must be 1 to 64 letters, digits, hyphen, or underscore".into(),
            ));
        }
        validate_description(&self.description)?;
        validate_columns(&self.columns)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InsertRowRequest {
    #[serde(default)]
    pub row: Map<String, Value>,
    #[serde(default)]
    pub row_key: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRowRequest {
    #[serde(default)]
    pub row: Map<String, Value>,
    #[serde(default)]
    pub row_key: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct RowQuery {
    pub q: Option<String>,
    pub filter_field: Option<String>,
    pub filter_value: Option<String>,
    pub limit: Option<u32>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn next_id(prefix: &str) -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{}-{seq}", now_ms())
}

pub fn valid_table_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn valid_column_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_COLUMN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        && value
            .as_bytes()
            .first()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
}

fn valid_column_type(value: &str) -> bool {
    matches!(value, "string" | "number" | "boolean" | "json")
}

pub fn validate_columns(columns: &[TableColumn]) -> Result<()> {
    if columns.len() > MAX_COLUMNS {
        return Err(Error::Invalid("tables support at most 32 columns".into()));
    }
    let mut seen = std::collections::BTreeSet::new();
    for column in columns {
        if !valid_column_name(&column.name) {
            return Err(Error::Invalid(
                "column names must be 1 to 32 letters, digits, or underscore".into(),
            ));
        }
        if !valid_column_type(&column.r#type) {
            return Err(Error::Invalid(
                "column type must be string, number, boolean, or json".into(),
            ));
        }
        if !seen.insert(column.name.as_str()) {
            return Err(Error::Invalid("duplicate column name".into()));
        }
    }
    Ok(())
}

fn validate_description(description: &str) -> Result<()> {
    if description.len() > MAX_DESCRIPTION
        || description
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        || contains_secret_material(description)
    {
        return Err(Error::Invalid(
            "table description is too large or contains secret material".into(),
        ));
    }
    Ok(())
}

pub fn validate_row_map(row: &Map<String, Value>) -> Result<()> {
    if row.len() > MAX_COLUMNS {
        return Err(Error::Invalid("a row can contain at most 32 fields".into()));
    }
    for (key, value) in row {
        if !valid_column_name(key) {
            return Err(Error::Invalid(
                "row field names must be 1 to 32 letters, digits, or underscore".into(),
            ));
        }
        let encoded =
            serde_json::to_string(value).map_err(|_| Error::Invalid("invalid row field".into()))?;
        if contains_secret_material(&encoded) {
            return Err(Error::Invalid(
                "table rows cannot include secret material".into(),
            ));
        }
    }
    let encoded = serde_json::to_vec(row).map_err(|_| Error::Invalid("invalid row JSON".into()))?;
    if encoded.len() > crate::model::MAX_PAYLOAD_BYTES {
        return Err(Error::Invalid("row JSON exceeds 64 KiB".into()));
    }
    Ok(())
}

fn infer_type(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "number",
        Value::Bool(_) => "boolean",
        Value::Array(_) | Value::Object(_) => "json",
        _ => "string",
    }
}

pub fn columns_from_row(row: &Map<String, Value>) -> Vec<TableColumn> {
    row.iter()
        .filter(|(name, _)| valid_column_name(name))
        .take(MAX_COLUMNS)
        .map(|(name, value)| TableColumn {
            name: name.clone(),
            r#type: infer_type(value).into(),
        })
        .collect()
}

fn stringify(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_columns(text: &str) -> Vec<TableColumn> {
    serde_json::from_str(text).unwrap_or_default()
}

fn parse_row(text: &str) -> Map<String, Value> {
    serde_json::from_str(text).unwrap_or_default()
}

fn table_from_row(row: &Row<'_>) -> rusqlite::Result<WorkspaceTable> {
    let columns_json: String = row.get(4)?;
    Ok(WorkspaceTable {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        name: row.get(2)?,
        description: row.get(3)?,
        columns: parse_columns(&columns_json),
        row_count: row.get(7)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn stored_row(row: &Row<'_>) -> rusqlite::Result<WorkspaceTableRow> {
    let row_json: String = row.get(4)?;
    Ok(WorkspaceTableRow {
        id: row.get(0)?,
        table_id: row.get(1)?,
        workspace_id: row.get(2)?,
        row_key: row.get(3)?,
        row: parse_row(&row_json),
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

const TABLE_SELECT: &str = "SELECT t.id, t.workspace_id, t.name, t.description, t.columns_json, t.created_at, t.updated_at,
        (SELECT COUNT(*) FROM workspace_table_rows r WHERE r.table_id = t.id) AS row_count
     FROM workspace_tables t";

const ROW_SELECT: &str = "SELECT id, table_id, workspace_id, row_key, row_json, created_at, updated_at FROM workspace_table_rows";

/// One CSV cell. A cell a spreadsheet would run as a formula (it starts
/// with `=`, `+`, `-`, `@`, a tab or a carriage return and is not a plain
/// number) gets a leading apostrophe, which spreadsheets show as text: rows
/// come from webhooks and models, and the file is opened by a person.
pub fn csv_escape(value: &str) -> String {
    let formula =
        value.starts_with(['=', '+', '-', '@', '\t', '\r']) && value.trim().parse::<f64>().is_err();
    let value = if formula {
        format!("'{value}")
    } else {
        value.to_owned()
    };
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value
    }
}

pub fn rows_to_csv(table: &WorkspaceTable, rows: &[WorkspaceTableRow]) -> String {
    // The first two columns are the row's own id and key. A table column
    // that is itself called `id` or `row_key` used to be left out, its
    // values replaced by those: it is exported under `<name> (column)`.
    const OWN: [&str; 2] = ["id", "row_key"];
    let mut fields: Vec<String> = Vec::new();
    for column in &table.columns {
        if !fields.contains(&column.name) {
            fields.push(column.name.clone());
        }
    }
    for row in rows {
        for key in row.row.keys() {
            if !fields.contains(key) {
                fields.push(key.clone());
            }
        }
    }
    let label = |field: &String| {
        if OWN.contains(&field.as_str()) {
            format!("{field} (column)")
        } else {
            field.clone()
        }
    };
    let mut output = OWN
        .iter()
        .map(|name| (*name).to_owned())
        .chain(fields.iter().map(label))
        .map(|name| csv_escape(&name))
        .collect::<Vec<_>>()
        .join(",");
    output.push('\n');
    for row in rows {
        let mut values = Vec::with_capacity(fields.len() + OWN.len());
        values.push(csv_escape(&row.id));
        values.push(csv_escape(row.row_key.as_deref().unwrap_or_default()));
        for field in &fields {
            values.push(csv_escape(
                &row.row.get(field).map(stringify).unwrap_or_default(),
            ));
        }
        output.push_str(&values.join(","));
        output.push('\n');
    }
    output
}

pub fn clamp_limit(limit: Option<u32>) -> u32 {
    limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

fn row_matches(row: &WorkspaceTableRow, query: &RowQuery) -> bool {
    if let Some(field) = query
        .filter_field
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        let expected = query.filter_value.as_deref().unwrap_or("");
        let actual = if field == "row_key" {
            row.row_key.clone().unwrap_or_default()
        } else if field == "id" {
            row.id.clone()
        } else {
            row.row.get(field).map(stringify).unwrap_or_default()
        };
        if actual != expected {
            return false;
        }
    }
    if let Some(search) = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let needle = search.to_ascii_lowercase();
        let blob = serde_json::to_string(&row.row)
            .unwrap_or_default()
            .to_ascii_lowercase();
        let key = row.row_key.as_deref().unwrap_or("").to_ascii_lowercase();
        if !blob.contains(&needle)
            && !key.contains(&needle)
            && !row.id.to_ascii_lowercase().contains(&needle)
        {
            return false;
        }
    }
    true
}

impl SqliteStore {
    pub fn list_workspace_tables(&self, workspace_id: Option<&str>) -> Result<Vec<WorkspaceTable>> {
        let workspace_id = resolve_workspace_id(workspace_id)?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self.connection.prepare(&format!(
            "{TABLE_SELECT} WHERE t.workspace_id=?1 ORDER BY t.updated_at DESC, t.id"
        ))?;
        let rows = statement.query_map([&workspace_id], table_from_row)?;
        let mut tables = Vec::new();
        for row in rows {
            tables.push(row?);
        }
        Ok(tables)
    }

    pub fn get_workspace_table(&self, id: &str) -> Result<WorkspaceTable> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid table id".into()));
        }
        self.connection
            .query_row(
                &format!("{TABLE_SELECT} WHERE t.id=?1"),
                [id],
                table_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn find_workspace_table_by_name(
        &self,
        workspace_id: &str,
        name: &str,
    ) -> Result<Option<WorkspaceTable>> {
        Ok(self
            .connection
            .query_row(
                &format!("{TABLE_SELECT} WHERE t.workspace_id=?1 AND t.name=?2"),
                params![workspace_id, name],
                table_from_row,
            )
            .optional()?)
    }

    pub fn create_workspace_table(
        &mut self,
        request: &CreateTableRequest,
    ) -> Result<WorkspaceTable> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        request.validate_definition()?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workspace_tables WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_TABLES {
            return Err(Error::Invalid(
                "workspaces support at most 64 data tables".into(),
            ));
        }
        if self
            .find_workspace_table_by_name(&workspace_id, &request.name)?
            .is_some()
        {
            return Err(Error::Conflict(
                "a table with that name already exists in this workspace".into(),
            ));
        }
        let now = now_ms();
        let id = next_id("tbl");
        let columns_json = serde_json::to_string(&request.columns)
            .map_err(|_| Error::Invalid("invalid column definitions".into()))?;
        self.connection.execute(
            "INSERT INTO workspace_tables(id, workspace_id, name, description, columns_json, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                workspace_id,
                request.name,
                request.description,
                columns_json,
                now,
                now
            ],
        )?;
        self.get_workspace_table(&id)
    }

    pub fn ensure_workspace_table(
        &mut self,
        workspace_id: &str,
        name: &str,
        seed_row: Option<&Map<String, Value>>,
    ) -> Result<WorkspaceTable> {
        if let Some(table) = self.find_workspace_table_by_name(workspace_id, name)? {
            return Ok(table);
        }
        let columns = seed_row.map(columns_from_row).unwrap_or_default();
        self.create_workspace_table(&CreateTableRequest {
            workspace_id: Some(workspace_id.to_owned()),
            name: name.to_owned(),
            description: "Created by a data_table node".into(),
            columns,
        })
    }

    pub fn delete_workspace_table(&mut self, id: &str) -> Result<WorkspaceTable> {
        let table = self.get_workspace_table(id)?;
        self.connection
            .execute("DELETE FROM workspace_table_rows WHERE table_id=?1", [id])?;
        self.connection
            .execute("DELETE FROM workspace_tables WHERE id=?1", [id])?;
        Ok(table)
    }

    pub fn list_workspace_table_rows(
        &self,
        table_id: &str,
        query: &RowQuery,
    ) -> Result<(WorkspaceTable, Vec<WorkspaceTableRow>)> {
        self.rows_matching(table_id, query, clamp_limit(query.limit) as usize)
    }

    /// The rows a query matches, up to `limit`. Listing is paged; counting
    /// and deleting pass the size of a full table, so they see every row.
    fn rows_matching(
        &self,
        table_id: &str,
        query: &RowQuery,
        limit: usize,
    ) -> Result<(WorkspaceTable, Vec<WorkspaceTableRow>)> {
        let table = self.get_workspace_table(table_id)?;
        if let Some(field) = query
            .filter_field
            .as_deref()
            .filter(|value| !value.is_empty())
            && field != "id"
            && field != "row_key"
            && !valid_column_name(field)
        {
            return Err(Error::Invalid("invalid filter_field".into()));
        }
        let mut statement = self.connection.prepare(&format!(
            "{ROW_SELECT} WHERE table_id=?1 ORDER BY updated_at DESC, id"
        ))?;
        let mapped = statement.query_map([table_id], stored_row)?;
        let mut rows = Vec::new();
        for item in mapped {
            let row = item?;
            if row_matches(&row, query) {
                rows.push(row);
                if rows.len() >= limit {
                    break;
                }
            }
        }
        Ok((table, rows))
    }

    pub fn insert_workspace_table_row(
        &mut self,
        table_id: &str,
        request: &InsertRowRequest,
    ) -> Result<WorkspaceTableRow> {
        let table = self.get_workspace_table(table_id)?;
        validate_row_map(&request.row)?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workspace_table_rows WHERE table_id=?1",
            [table_id],
            |row| row.get(0),
        )?;
        if count >= MAX_ROWS {
            return Err(Error::Invalid("tables support at most 5000 rows".into()));
        }
        let row_key = normalize_row_key(request.row_key.as_deref(), &request.row)?;
        let now = now_ms();
        let id = next_id("row");
        let row_json = serde_json::to_string(&request.row)
            .map_err(|_| Error::Invalid("invalid row JSON".into()))?;
        self.connection.execute(
            "INSERT INTO workspace_table_rows(id, table_id, workspace_id, row_key, row_json, created_at, updated_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                table.id,
                table.workspace_id,
                row_key,
                row_json,
                now,
                now
            ],
        )?;
        self.touch_table(&table.id, now)?;
        self.get_workspace_table_row(&id)
    }

    pub fn upsert_workspace_table_row(
        &mut self,
        table_id: &str,
        key_field: &str,
        row: &Map<String, Value>,
    ) -> Result<WorkspaceTableRow> {
        if key_field != "id" && key_field != "row_key" && !valid_column_name(key_field) {
            return Err(Error::Invalid("invalid key_field".into()));
        }
        let key = row
            .get(key_field)
            .map(stringify)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| Error::Invalid("upsert requires a non-empty key_field value".into()))?;
        if let Some(existing) = self.find_row_by_key(table_id, key_field, &key)? {
            return self.update_workspace_table_row(
                table_id,
                &existing.id,
                &UpdateRowRequest {
                    row: row.clone(),
                    row_key: Some(key),
                },
            );
        }
        self.insert_workspace_table_row(
            table_id,
            &InsertRowRequest {
                row: row.clone(),
                row_key: Some(key),
            },
        )
    }

    pub fn update_workspace_table_row(
        &mut self,
        table_id: &str,
        row_id: &str,
        request: &UpdateRowRequest,
    ) -> Result<WorkspaceTableRow> {
        let existing = self.get_workspace_table_row(row_id)?;
        if existing.table_id != table_id {
            return Err(Error::NotFound);
        }
        validate_row_map(&request.row)?;
        let mut merged = existing.row.clone();
        for (key, value) in &request.row {
            merged.insert(key.clone(), value.clone());
        }
        validate_row_map(&merged)?;
        let row_key = match request.row_key.as_deref() {
            Some(value) => normalize_row_key(Some(value), &merged)?,
            None => existing.row_key.clone(),
        };
        let now = now_ms();
        let row_json = serde_json::to_string(&merged)
            .map_err(|_| Error::Invalid("invalid row JSON".into()))?;
        self.connection.execute(
            "UPDATE workspace_table_rows SET row_key=?2, row_json=?3, updated_at=?4 WHERE id=?1",
            params![row_id, row_key, row_json, now],
        )?;
        self.touch_table(table_id, now)?;
        self.get_workspace_table_row(row_id)
    }

    pub fn delete_workspace_table_row(
        &mut self,
        table_id: &str,
        row_id: &str,
    ) -> Result<WorkspaceTableRow> {
        let existing = self.get_workspace_table_row(row_id)?;
        if existing.table_id != table_id {
            return Err(Error::NotFound);
        }
        self.connection
            .execute("DELETE FROM workspace_table_rows WHERE id=?1", [row_id])?;
        self.touch_table(table_id, now_ms())?;
        Ok(existing)
    }

    pub fn delete_workspace_table_rows_matching(
        &mut self,
        table_id: &str,
        query: &RowQuery,
    ) -> Result<Vec<WorkspaceTableRow>> {
        // Every matching row, not the first page of them.
        let (_, rows) = self.rows_matching(table_id, query, MAX_ROWS as usize)?;
        for row in &rows {
            self.connection
                .execute("DELETE FROM workspace_table_rows WHERE id=?1", [&row.id])?;
        }
        if !rows.is_empty() {
            self.touch_table(table_id, now_ms())?;
        }
        Ok(rows)
    }

    pub fn count_workspace_table_rows(&self, table_id: &str, query: &RowQuery) -> Result<i64> {
        // Every matching row, not the first page of them.
        let (_, rows) = self.rows_matching(table_id, query, MAX_ROWS as usize)?;
        Ok(rows.len() as i64)
    }

    fn get_workspace_table_row(&self, id: &str) -> Result<WorkspaceTableRow> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid row id".into()));
        }
        self.connection
            .query_row(&format!("{ROW_SELECT} WHERE id=?1"), [id], stored_row)
            .optional()?
            .ok_or(Error::NotFound)
    }

    fn find_row_by_key(
        &self,
        table_id: &str,
        key_field: &str,
        key: &str,
    ) -> Result<Option<WorkspaceTableRow>> {
        let mut statement = self.connection.prepare(&format!(
            "{ROW_SELECT} WHERE table_id=?1 ORDER BY updated_at DESC, id"
        ))?;
        let mapped = statement.query_map([table_id], stored_row)?;
        for item in mapped {
            let row = item?;
            let actual = if key_field == "id" {
                row.id.clone()
            } else if key_field == "row_key" {
                row.row_key.clone().unwrap_or_default()
            } else {
                row.row.get(key_field).map(stringify).unwrap_or_default()
            };
            if actual == key {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    fn touch_table(&mut self, table_id: &str, now: i64) -> Result<()> {
        self.connection.execute(
            "UPDATE workspace_tables SET updated_at=?2 WHERE id=?1",
            params![table_id, now],
        )?;
        Ok(())
    }
}

fn normalize_row_key(explicit: Option<&str>, row: &Map<String, Value>) -> Result<Option<String>> {
    let value = explicit
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            row.get("id")
                .or_else(|| row.get("email"))
                .or_else(|| row.get("url"))
                .map(stringify)
                .filter(|value| !value.is_empty())
        });
    if let Some(key) = &value
        && (key.len() > MAX_ROW_KEY
            || contains_secret_material(key)
            || !valid_text(key, MAX_ROW_KEY, false))
    {
        return Err(Error::Invalid("invalid row_key".into()));
    }
    Ok(value)
}

pub fn row_payload(row: &WorkspaceTableRow) -> Value {
    let mut object = row.row.clone();
    object.insert("id".into(), json!(row.id));
    if let Some(key) = &row.row_key {
        object.entry("row_key".to_string()).or_insert(json!(key));
    }
    object.insert("created_at".into(), json!(row.created_at));
    object.insert("updated_at".into(), json!(row.updated_at));
    Value::Object(object)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_keeps_columns_named_like_the_rows_own_and_disarms_formulas() {
        let table = WorkspaceTable {
            id: "t".into(),
            workspace_id: "w".into(),
            name: "T".into(),
            description: String::new(),
            columns: vec![
                TableColumn {
                    name: "id".into(),
                    r#type: "string".into(),
                },
                TableColumn {
                    name: "note".into(),
                    r#type: "string".into(),
                },
            ],
            row_count: 1,
            created_at: 0,
            updated_at: 0,
        };
        let row = |fields: Value| WorkspaceTableRow {
            id: "row-1".into(),
            table_id: "t".into(),
            workspace_id: "w".into(),
            row_key: None,
            row: fields.as_object().cloned().unwrap(),
            created_at: 0,
            updated_at: 0,
        };
        let csv = rows_to_csv(
            &table,
            &[row(
                serde_json::json!({"id": "customer-7", "note": "=HYPERLINK(\"http://x\")", "delta": -5}),
            )],
        );
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some("id,row_key,id (column),note,delta"));
        // The column called `id` is there, the formula is text, the number is a number.
        assert_eq!(
            lines.next(),
            Some("row-1,,customer-7,\"'=HYPERLINK(\"\"http://x\"\")\",-5")
        );
        assert_eq!(csv_escape("+1 555 0100"), "'+1 555 0100");
        assert_eq!(csv_escape("@handle"), "'@handle");
        assert_eq!(csv_escape("-12.5"), "-12.5");
        assert_eq!(csv_escape("plain"), "plain");
    }
}
