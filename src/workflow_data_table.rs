//! Schema-26 visual `data_table` nodes for workspace SQLite tables.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow};
use crate::model_providers::contains_secret_material;
use crate::ports::{ExecutionQueue, Failure, WorkflowStore};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::workspace_tables::{
    InsertRowRequest, RowQuery, clamp_limit, row_payload, valid_column_name, valid_table_name,
    validate_row_map,
};
use crate::workspace_vars::{interpolate, interpolate_value};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub const IR_VERSION: u32 = 26;
const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 500;
const MAX_TEMPLATE: usize = 16_384;

fn default_operation() -> TableOperation {
    TableOperation::Insert
}

fn default_auto_create() -> bool {
    true
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT
}

fn default_record_template() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("title".into(), json!("{{input.title}}"));
    map.insert("url".into(), json!("{{input.url}}"));
    map
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TableOperation {
    #[default]
    Insert,
    Upsert,
    Query,
    Count,
    Delete,
}

impl TableOperation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Insert => "insert",
            Self::Upsert => "upsert",
            Self::Query => "query",
            Self::Count => "count",
            Self::Delete => "delete",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Insert => "INSERT",
            Self::Upsert => "UPSERT",
            Self::Query => "QUERY",
            Self::Count => "COUNT",
            Self::Delete => "DELETE",
        }
    }

    pub fn mutating(self) -> bool {
        matches!(self, Self::Insert | Self::Upsert | Self::Delete)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DataTableBinding {
    #[serde(default)]
    pub table_name: String,
    #[serde(default = "default_operation")]
    pub operation: TableOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_field: Option<String>,
    #[serde(default = "default_record_template")]
    pub record_template: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_value: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default = "default_auto_create")]
    pub auto_create: bool,
}

impl Default for DataTableBinding {
    fn default() -> Self {
        Self {
            table_name: "research_crm".into(),
            operation: TableOperation::Insert,
            key_field: Some("url".into()),
            record_template: default_record_template(),
            filter_field: None,
            filter_value: None,
            limit: DEFAULT_LIMIT,
            auto_create: true,
        }
    }
}

impl DataTableBinding {
    pub fn validate(&self) -> Result<()> {
        if !self.table_name.is_empty() && !valid_table_name(&self.table_name) {
            return Err(Error::Invalid(
                "data_table table_name must be 1 to 64 letters, digits, hyphen, or underscore"
                    .into(),
            ));
        }
        if contains_secret_material(&self.table_name) {
            return Err(Error::Invalid(
                "data_table table_name cannot include secret material".into(),
            ));
        }
        if let Some(key) = self.key_field.as_deref().filter(|value| !value.is_empty())
            && !valid_column_name(key)
        {
            return Err(Error::Invalid("invalid data_table key_field".into()));
        }
        if matches!(self.operation, TableOperation::Upsert)
            && self
                .key_field
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_none()
        {
            return Err(Error::Invalid(
                "data_table upsert requires key_field".into(),
            ));
        }
        if let Some(field) = self
            .filter_field
            .as_deref()
            .filter(|value| !value.is_empty())
            && !valid_column_name(field)
        {
            return Err(Error::Invalid("invalid data_table filter_field".into()));
        }
        if let Some(value) = &self.filter_value
            && (value.len() > 2_048 || contains_secret_material(value))
        {
            return Err(Error::Invalid(
                "data_table filter_value is too large or contains secret material".into(),
            ));
        }
        if !(1..=MAX_LIMIT).contains(&self.limit) {
            return Err(Error::Invalid(
                "data_table limit must be from 1 to 500".into(),
            ));
        }
        validate_row_map(&self.record_template)?;
        let encoded = serde_json::to_vec(&self.record_template)
            .map_err(|_| Error::Invalid("invalid record_template".into()))?;
        if encoded.len() > MAX_TEMPLATE {
            return Err(Error::Invalid(
                "data_table record_template exceeds 16 KiB".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct DataTableTestRequest {
    /// Explicitly apply the action instead of rolling back the preview.
    #[serde(default)]
    pub apply: bool,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub table_name: String,
    #[serde(default = "default_operation")]
    pub operation: TableOperation,
    #[serde(default)]
    pub key_field: Option<String>,
    #[serde(default = "default_record_template")]
    pub record_template: Map<String, Value>,
    #[serde(default)]
    pub filter_field: Option<String>,
    #[serde(default)]
    pub filter_value: Option<String>,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default = "default_auto_create")]
    pub auto_create: bool,
    #[serde(default)]
    pub input: Payload,
}

impl DataTableTestRequest {
    fn binding(&self) -> DataTableBinding {
        DataTableBinding {
            table_name: self.table_name.clone(),
            operation: self.operation,
            key_field: self.key_field.clone(),
            record_template: self.record_template.clone(),
            filter_field: self.filter_field.clone(),
            filter_value: self.filter_value.clone(),
            limit: self.limit,
            auto_create: self.auto_create,
        }
    }
}

fn merge_output(input: &Payload, extra: Payload) -> Result<Payload> {
    let mut output = input.clone();
    output.extend(extra);
    crate::model::validate_payload(&output)?;
    Ok(output)
}

fn interpolate_optional(
    value: Option<&str>,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Option<String>> {
    match value.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => Ok(Some(interpolate(text, vars, input)?)),
        None => Ok(None),
    }
}

fn resolve_record(
    template: &Map<String, Value>,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Map<String, Value>> {
    let interpolated = interpolate_value(&Value::Object(template.clone()), vars, input)?;
    match interpolated {
        Value::Object(map) => {
            validate_row_map(&map)?;
            Ok(map)
        }
        _ => Err(Error::Invalid(
            "data_table record_template must resolve to an object".into(),
        )),
    }
}

/// How many deleted rows a delete step lists in its output; `count` has the total.
const DELETED_ROWS_LISTED: usize = 50;

fn resolved_query(
    binding: &DataTableBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<RowQuery> {
    Ok(RowQuery {
        q: None,
        filter_field: interpolate_optional(binding.filter_field.as_deref(), vars, input)?,
        filter_value: interpolate_optional(binding.filter_value.as_deref(), vars, input)?,
        limit: Some(clamp_limit(Some(binding.limit))),
    })
}

fn extra_output(
    table_id: &str,
    table_name: &str,
    operation: TableOperation,
    row: Option<Value>,
    rows: Vec<Value>,
    count: i64,
) -> Payload {
    let mut extra = Payload::new();
    extra.insert("ok".into(), Value::Bool(true));
    extra.insert("kind".into(), json!("data_table"));
    extra.insert("table_id".into(), json!(table_id));
    extra.insert("table_name".into(), json!(table_name));
    extra.insert("operation".into(), json!(operation.as_str()));
    extra.insert("row".into(), row.unwrap_or(Value::Null));
    extra.insert("rows".into(), Value::Array(rows));
    extra.insert("count".into(), json!(count));
    extra.insert("cost_usd".into(), json!(0.0));
    extra
}

pub fn apply_data_table(
    store: &mut SqliteStore,
    binding: &DataTableBinding,
    input: &Payload,
    workspace_id: &str,
    workflow_id: Option<&str>,
    plan: bool,
) -> Result<Payload> {
    let vars = workflow_id
        .map(|id| store.vars_for_workflow(id).unwrap_or_default())
        .unwrap_or_default();
    let scoped_owned = workflow_id.map(|id| store.scoped_input_for_workflow(id, input));
    let scoped = scoped_owned.as_ref().unwrap_or(input);
    apply_data_table_scoped(store, binding, input, workspace_id, &vars, scoped, plan)
}

fn apply_data_table_scoped(
    store: &mut SqliteStore,
    binding: &DataTableBinding,
    input: &Payload,
    workspace_id: &str,
    vars: &BTreeMap<String, String>,
    scoped: &Payload,
    plan: bool,
) -> Result<Payload> {
    binding.validate()?;
    if binding.table_name.trim().is_empty() {
        return Err(Error::Invalid(
            "data_table nodes require a table_name".into(),
        ));
    }
    if plan {
        let extra = extra_output(
            "planned",
            &binding.table_name,
            binding.operation,
            None,
            Vec::new(),
            0,
        );
        let mut extra = extra;
        extra.insert("planned".into(), Value::Bool(true));
        return merge_output(input, extra);
    }
    store.require_workspace(workspace_id)?;
    let table = match store.find_workspace_table_by_name(workspace_id, &binding.table_name)? {
        Some(table) => table,
        None if binding.auto_create
            && matches!(
                binding.operation,
                TableOperation::Insert | TableOperation::Upsert
            ) =>
        {
            let seed = resolve_record(&binding.record_template, vars, scoped)?;
            store.ensure_workspace_table(workspace_id, &binding.table_name, Some(&seed))?
        }
        None => {
            return Err(Error::Invalid(format!(
                "workspace table {} was not found",
                binding.table_name
            )));
        }
    };
    match binding.operation {
        TableOperation::Insert => {
            let record = resolve_record(&binding.record_template, vars, scoped)?;
            let row_key = binding
                .key_field
                .as_deref()
                .and_then(|field| record.get(field))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let stored = store.insert_workspace_table_row(
                &table.id,
                &InsertRowRequest {
                    row: record,
                    row_key,
                },
            )?;
            let payload = row_payload(&stored);
            merge_output(
                input,
                extra_output(
                    &table.id,
                    &table.name,
                    binding.operation,
                    Some(payload.clone()),
                    vec![payload],
                    1,
                ),
            )
        }
        TableOperation::Upsert => {
            let record = resolve_record(&binding.record_template, vars, scoped)?;
            let key_field = binding
                .key_field
                .as_deref()
                .ok_or_else(|| Error::Invalid("data_table upsert requires key_field".into()))?;
            let stored = store.upsert_workspace_table_row(&table.id, key_field, &record)?;
            let payload = row_payload(&stored);
            merge_output(
                input,
                extra_output(
                    &table.id,
                    &table.name,
                    binding.operation,
                    Some(payload.clone()),
                    vec![payload],
                    1,
                ),
            )
        }
        TableOperation::Query => {
            let query = resolved_query(binding, vars, scoped)?;
            let (_, rows) = store.list_workspace_table_rows(&table.id, &query)?;
            let payloads: Vec<Value> = rows.iter().map(row_payload).collect();
            let count = payloads.len() as i64;
            merge_output(
                input,
                extra_output(
                    &table.id,
                    &table.name,
                    binding.operation,
                    payloads.first().cloned(),
                    payloads,
                    count,
                ),
            )
        }
        TableOperation::Count => {
            let query = resolved_query(binding, vars, scoped)?;
            let count = store.count_workspace_table_rows(&table.id, &query)?;
            merge_output(
                input,
                extra_output(
                    &table.id,
                    &table.name,
                    binding.operation,
                    None,
                    Vec::new(),
                    count,
                ),
            )
        }
        TableOperation::Delete => {
            let mut query = resolved_query(binding, vars, scoped)?;
            if query.filter_field.is_none()
                && let Some(key_field) = binding.key_field.as_deref()
            {
                let record = resolve_record(&binding.record_template, vars, scoped)?;
                if let Some(value) = record.get(key_field) {
                    query.filter_field = Some(key_field.to_owned());
                    query.filter_value = Some(match value {
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    });
                }
            }
            if query.filter_field.is_none() {
                return Err(Error::Invalid(
                    "data_table delete requires filter_field or key_field".into(),
                ));
            }
            // A filter value that resolved to nothing (a field the input does
            // not have) would match every row that lacks the column.
            if query
                .filter_value
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
            {
                return Err(Error::Invalid(
                    "data_table delete needs a filter value: it resolved to nothing".into(),
                ));
            }
            let deleted = store.delete_workspace_table_rows_matching(&table.id, &query)?;
            let count = deleted.len() as i64;
            // The rows are gone once this returns: the output must fit, so it
            // lists the first of them and counts them all.
            let payloads: Vec<Value> = deleted
                .iter()
                .take(DELETED_ROWS_LISTED)
                .map(row_payload)
                .collect();
            merge_output(
                input,
                extra_output(
                    &table.id,
                    &table.name,
                    binding.operation,
                    payloads.first().cloned(),
                    payloads,
                    count,
                ),
            )
        }
    }
}

pub fn planned_data_table_tx(
    tx: &Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let _ = (tx, run);
    let binding = node
        .data_table
        .as_ref()
        .ok_or_else(|| Error::Invalid("data_table nodes require a binding".into()))?;
    binding.validate()?;
    let mut extra = extra_output(
        "planned",
        &binding.table_name,
        binding.operation,
        None,
        Vec::new(),
        0,
    );
    extra.insert("planned".into(), Value::Bool(true));
    merge_output(&input, extra)
}

impl SqliteStore {
    pub(crate) fn validate_workflow_data_table(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::DataTable || node.data_table.is_some())
            {
                return Err(Error::Invalid(
                    "data_table nodes require workflow schema_version 26".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::DataTable {
                continue;
            }
            let binding = node
                .data_table
                .as_ref()
                .ok_or_else(|| Error::Invalid("data_table nodes require a binding".into()))?;
            binding.validate()?;
        }
        Ok(())
    }

    pub fn test_data_table_node(&mut self, request: &DataTableTestRequest) -> Result<Payload> {
        let workspace_id = resolve_workspace_id(request.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        crate::model::validate_payload(&request.input)?;
        let action = |store: &mut Self| {
            let mut output = apply_data_table(
                store,
                &request.binding(),
                &request.input,
                &workspace_id,
                None,
                false,
            )?;
            output.insert(
                "test_mode".into(),
                json!(if request.apply { "apply" } else { "preview" }),
            );
            crate::model::validate_payload(&output)?;
            Ok(output)
        };
        if request.apply {
            action(self)
        } else {
            self.preview_node(action)
        }
    }

    pub fn execute_data_table_claim(
        &mut self,
        claim: &crate::model::Claim,
        now: i64,
    ) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?.workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding = claim
            .node
            .data_table
            .clone()
            .ok_or_else(|| Error::Invalid("data_table nodes require a binding".into()))?;
        let workspace_id = self
            .workflow_workspace_id(&view.workflow_id)
            .unwrap_or_else(|_| crate::studio_workspaces::DEFAULT_WORKSPACE.to_owned());
        let vars = self
            .vars_for_workflow(&view.workflow_id)
            .unwrap_or_default();
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        match apply_data_table_scoped(
            self,
            &binding,
            &claim.input,
            &workspace_id,
            &vars,
            &scoped,
            dry_run,
        ) {
            Ok(output) => self.finish(claim, &output, now),
            Err(_) => self.fail(claim, Failure::InvalidOutput, now),
        }
    }
}

pub fn web_research_crm_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 26,
        "id": "web-research-data-table-crm",
        "name": "Web Research → Data Table CRM",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":48,"y":168}},
            {"id":"reader","kind":"web_extract","web_extract":{
                "url":"{{input.url}}",
                "mode":"markdown",
                "max_chars":12000,
                "timeout_s":12
            },"position":{"x":268,"y":156}},
            {"id":"classify","kind":"router","router":{
                "strategy":"fallback_chain",
                "fallback_on_refusal": true,
                "provider_chain":["llama-local"],
                "prompt":"Classify this research lead as standard or abliterated follow-up: {{markdown}}"
            },
            "position":{"x":508,"y":156}},
            {"id":"crm","kind":"data_table","data_table":{
                "table_name":"research_crm",
                "operation":"upsert",
                "key_field":"url",
                "record_template":{
                    "title":"{{input.title}}",
                    "url":"{{input.url}}",
                    "summary":"{{input.reply}}",
                    "source":"web-research"
                },
                "limit":50,
                "auto_create": true
            },"position":{"x":788,"y":156}},
            {"id":"alert","kind":"notify","notify":{
                "channel":"in_app",
                "title":"CRM row saved",
                "message":"Stored {{table_name}} · {{count}} row",
                "severity":"success",
                "dry_run": true
            },"position":{"x":1028,"y":156}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"reader","to_port":"main"},
            {"from":"reader","from_port":"main","to":"classify","to_port":"main"},
            {"from":"classify","from_port":"main","to":"crm","to_port":"main"},
            {"from":"crm","from_port":"main","to":"alert","to_port":"main"}
        ],
        "groups": [
            {"id":"group-ingest","title":"1. Web Ingestion & AI","color":"indigo","x":24,"y":88,"width":700,"height":220},
            {"id":"group-store","title":"2. Storage & Alerts","color":"emerald","x":748,"y":88,"width":500,"height":220}
        ]
    }))
    .expect("web research data table CRM template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "web-research-data-table-crm".into(),
        name: "Web Research → Data Table CRM".into(),
        summary: "Fetch the supplied input.url, classify the page with a configured model router, upsert the actual CRM row, and preview an in-app alert, organized in two canvas group frames.".into(),
        schema_version: 26,
        workflow,
        supporting: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_claims_scope_records_and_filters_to_the_current_run() {
        let mut db = SqliteStore::open(":memory:").unwrap();
        let workflow: Workflow = serde_json::from_value(json!({
            "schema_version": 26, "id": "table-scope", "name": "Table scope",
            "permission_mode": "full_access",
            "nodes": [
                {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"}},
                {"id":"insert","kind":"data_table","data_table":{
                    "table_name":"scope_table","operation":"insert",
                    "record_template":{"seen":"{{later.marker}}","actual":"{{start.prompt}}"}}},
                {"id":"query","kind":"data_table","data_table":{
                    "table_name":"scope_table","operation":"query",
                    "filter_field":"seen","filter_value":"{{later.marker}}"}},
                {"id":"later","kind":"set","fields":{"marker":"previous-run-only"}}
            ],
            "edges": [
                {"from":"start","from_port":"main","to":"insert","to_port":"main"},
                {"from":"insert","from_port":"main","to":"query","to_port":"main"},
                {"from":"query","from_port":"main","to":"later","to_port":"main"}
            ]
        }))
        .unwrap();
        db.publish(crate::model::Publication {
            workflow,
            expected_revision: None,
            version_note: None,
        })
        .unwrap();
        for (start, prompt, count) in [(10, "first", 1), (100, "second", 2)] {
            let run = db
                .submit(
                    crate::model::StartRun {
                        workflow_id: "table-scope".into(),
                        input: Payload::from_iter([("prompt".into(), json!(prompt))]),
                        idempotency_key: None,
                        revision: None,
                        stop_after: None,
                    },
                    start,
                )
                .unwrap();
            for now in start + 1..start + 20 {
                let Some(claim) = db.claim("scope-worker", now).unwrap() else {
                    break;
                };
                if claim.node.kind == NodeKind::DataTable {
                    db.execute_data_table_claim(&claim, now).unwrap();
                } else {
                    let mut output = claim.input.clone();
                    if claim.node.id == "later" {
                        output.insert("marker".into(), json!("previous-run-only"));
                    }
                    db.finish(&claim, &output, now).unwrap();
                }
            }
            let view = db.run(run.run_id).unwrap();
            assert_eq!(view.state, "succeeded");
            let inserted = view
                .steps
                .iter()
                .find(|step| step.node_id == "insert")
                .unwrap();
            let output = inserted.output.as_ref().unwrap();
            let row = output["row"].to_string();
            assert!(row.contains("{{later.marker}}"), "{row}");
            assert!(row.contains(prompt), "{row}");
            assert!(!row.contains("previous-run-only"), "{row}");
            let queried = view
                .steps
                .iter()
                .find(|step| step.node_id == "query")
                .unwrap();
            assert_eq!(queried.output.as_ref().unwrap()["count"], count);
        }
    }

    #[test]
    fn default_binding_validates() {
        DataTableBinding::default().validate().unwrap();
    }

    #[test]
    fn upsert_requires_key_field() {
        let binding = DataTableBinding {
            operation: TableOperation::Upsert,
            key_field: None,
            ..DataTableBinding::default()
        };
        assert!(binding.validate().is_err());
    }
}
