//! Schema-14 deterministic JSON transform nodes; schema-27 adds list operations
//! (sort, limit, dedupe, summarize, split out) on an array inside the payload.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::ExecutionQueue;
use crate::sqlite::SqliteStore;
use crate::workspace_vars::{interpolate, interpolate_value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Removes what the expression scope added to a step's input, so that a
/// step's output holds its own data and not every earlier node's.
///
/// The scope adds each node's last output under the node's id. A key is the
/// scope's only while it still holds that value: when the transform wrote its
/// own result under a name that happens to be a node id (an `output_field`
/// named after the node, say), the result stays.
fn strip_expression_scope(output: &mut Payload, original: &Payload, scoped: &Payload) {
    output.remove("$node");
    if !original.contains_key("trigger") && output.get("trigger") == scoped.get("trigger") {
        output.remove("trigger");
    }
    if let Some(Value::Object(nodes)) = scoped.get("$node") {
        for key in nodes.keys() {
            if !original.contains_key(key) && output.get(key) == scoped.get(key) {
                output.remove(key);
            }
        }
    }
}

pub const IR_VERSION: u32 = 14;
/// The schema that introduced the list operations.
pub const LIST_VERSION: u32 = 27;
const MAX_KEYS: usize = 64;
const MAX_AGGREGATIONS: usize = 16;
const MAX_LIMIT: u32 = 10_000;
const MAX_TEMPLATE: usize = 8_192;
const MAX_PATH: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformOp {
    Pick,
    Rename,
    Template,
    FilterArray,
    Merge,
    Sort,
    Limit,
    Dedupe,
    Summarize,
    SplitOut,
}

impl TransformOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Rename => "rename",
            Self::Template => "template",
            Self::FilterArray => "filter_array",
            Self::Merge => "merge",
            Self::Sort => "sort",
            Self::Limit => "limit",
            Self::Dedupe => "dedupe",
            Self::Summarize => "summarize",
            Self::SplitOut => "split_out",
        }
    }

    /// The oldest workflow schema a document using this operation may declare.
    pub fn min_schema(self) -> u32 {
        match self {
            Self::Pick | Self::Rename | Self::Template | Self::FilterArray | Self::Merge => {
                IR_VERSION
            }
            Self::Sort | Self::Limit | Self::Dedupe | Self::Summarize | Self::SplitOut => {
                LIST_VERSION
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitFrom {
    #[default]
    First,
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregateFn {
    Count,
    CountUnique,
    Sum,
    Avg,
    Min,
    Max,
    Collect,
}

/// One column of a summary: `function` over `field`, written as `as`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aggregation {
    pub function: AggregateFn,
    /// Not needed for `count`, which counts items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(rename = "as")]
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterMatch {
    #[default]
    Equals,
    Contains,
    Exists,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransformBinding {
    pub operation: TransformOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub array_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<FilterMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub defaults: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<SortOrder>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<LimitFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aggregations: Option<Vec<Aggregation>>,
}

impl TransformBinding {
    pub fn validate(&self) -> Result<()> {
        if self.operation.min_schema() == LIST_VERSION
            && !self
                .array_path
                .as_deref()
                .is_some_and(crate::model::valid_payload_path)
        {
            return Err(Error::Invalid(format!(
                "{} requires an array_path of 1 to 16 keys",
                self.operation.as_str()
            )));
        }
        let optional_field = |what: &str| match self.field.as_deref() {
            Some(field) if !valid_id(field) => {
                Err(Error::Invalid(format!("{what} field name is invalid")))
            }
            _ => Ok(()),
        };
        match self.operation {
            TransformOp::Sort => optional_field("sort")?,
            TransformOp::Limit => {
                if !self
                    .count
                    .is_some_and(|count| (1..=MAX_LIMIT).contains(&count))
                {
                    return Err(Error::Invalid(format!(
                        "limit requires a count from 1 to {MAX_LIMIT}"
                    )));
                }
            }
            TransformOp::Dedupe => {
                if let Some(keys) = &self.keys
                    && (keys.is_empty()
                        || keys.len() > MAX_KEYS
                        || keys.iter().any(|key| !valid_id(key)))
                {
                    return Err(Error::Invalid(
                        "dedupe keys must be 1 to 64 valid field names".into(),
                    ));
                }
            }
            TransformOp::Summarize => {
                if self
                    .group_by
                    .as_deref()
                    .is_some_and(|field| !valid_id(field))
                {
                    return Err(Error::Invalid("summarize group_by is invalid".into()));
                }
                let columns = self.aggregations.as_deref().unwrap_or(&[]);
                if columns.is_empty() || columns.len() > MAX_AGGREGATIONS {
                    return Err(Error::Invalid(format!(
                        "summarize requires 1 to {MAX_AGGREGATIONS} aggregations"
                    )));
                }
                let mut names = std::collections::BTreeSet::new();
                for column in columns {
                    let field_ok = match (&column.field, column.function) {
                        (None, AggregateFn::Count) => true,
                        (None, _) => false,
                        (Some(field), _) => valid_id(field),
                    };
                    if !field_ok
                        || !valid_id(&column.name)
                        || self.group_by.as_deref() == Some(column.name.as_str())
                        || !names.insert(column.name.as_str())
                    {
                        return Err(Error::Invalid(
                            "summarize aggregations need a field (except count) and distinct output names".into(),
                        ));
                    }
                }
            }
            TransformOp::SplitOut => {
                if !self.field.as_deref().is_some_and(valid_id) {
                    return Err(Error::Invalid(
                        "split_out requires the name of the list field to split".into(),
                    ));
                }
            }
            _ => {}
        }
        match self.operation {
            TransformOp::Pick => {
                let keys = self.keys.as_deref().unwrap_or(&[]);
                if keys.is_empty() || keys.len() > MAX_KEYS || keys.iter().any(|key| !valid_id(key))
                {
                    return Err(Error::Invalid("pick requires 1 to 64 valid keys".into()));
                }
            }
            TransformOp::Rename => {
                let mapping = self
                    .mapping
                    .as_ref()
                    .ok_or_else(|| Error::Invalid("rename requires a key mapping".into()))?;
                if mapping.is_empty()
                    || mapping.len() > MAX_KEYS
                    || mapping
                        .iter()
                        .any(|(from, to)| !valid_id(from) || !valid_id(to))
                {
                    return Err(Error::Invalid("rename mapping is invalid".into()));
                }
            }
            TransformOp::Template => {
                let template = self
                    .template
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("template requires a format string".into()))?;
                if !valid_text(template, MAX_TEMPLATE, true) || contains_secret_material(template) {
                    return Err(Error::Invalid(
                        "template is empty, too large, or contains secret material".into(),
                    ));
                }
            }
            TransformOp::FilterArray => {
                if !self
                    .array_path
                    .as_deref()
                    .is_some_and(|path| (1..=MAX_PATH).contains(&path.len()))
                {
                    return Err(Error::Invalid(
                        "filter_array requires an array_path of 1 to 16 keys".into(),
                    ));
                }
                if !self.field.as_deref().is_some_and(valid_id) {
                    return Err(Error::Invalid("filter_array requires a field name".into()));
                }
            }
            TransformOp::Merge => {
                if !self.defaults.as_ref().is_some_and(Value::is_object) {
                    return Err(Error::Invalid(
                        "merge requires a JSON object of defaults".into(),
                    ));
                }
            }
            TransformOp::Sort
            | TransformOp::Limit
            | TransformOp::Dedupe
            | TransformOp::Summarize
            | TransformOp::SplitOut => {}
        }
        if let Some(field) = &self.output_field
            && !valid_id(field)
        {
            return Err(Error::Invalid("invalid transform output_field".into()));
        }
        Ok(())
    }
}

fn payload_at<'a>(input: &'a Payload, path: &[String]) -> Option<&'a Value> {
    crate::model::payload_at_path(input, path)
}

fn field_matches(
    item: &Value,
    field: &str,
    matcher: FilterMatch,
    expected: Option<&Value>,
) -> bool {
    let Some(object) = item.as_object() else {
        return false;
    };
    match matcher {
        FilterMatch::Exists => object.contains_key(field),
        FilterMatch::Equals => object.get(field) == expected,
        FilterMatch::Contains => {
            let Some(actual) = object.get(field) else {
                return false;
            };
            match (actual, expected) {
                (Value::String(text), Some(Value::String(needle))) => text.contains(needle),
                (Value::Array(items), Some(needle)) => items.iter().any(|item| item == needle),
                _ => false,
            }
        }
    }
}

/// Where a value sorts among values of other types: numbers, then text, then
/// booleans, then lists and objects; null and missing always come last.
fn type_rank(value: Option<&Value>) -> u8 {
    match value {
        Some(Value::Number(_)) => 0,
        Some(Value::String(_)) => 1,
        Some(Value::Bool(_)) => 2,
        Some(Value::Array(_) | Value::Object(_)) => 3,
        Some(Value::Null) | None => 4,
    }
}

fn compare_values(left: Option<&Value>, right: Option<&Value>) -> Ordering {
    match (left, right) {
        (Some(Value::Number(a)), Some(Value::Number(b))) => a
            .as_f64()
            .partial_cmp(&b.as_f64())
            .unwrap_or(Ordering::Equal),
        (Some(Value::String(a)), Some(Value::String(b))) => a.cmp(b),
        (Some(Value::Bool(a)), Some(Value::Bool(b))) => a.cmp(b),
        _ => type_rank(left).cmp(&type_rank(right)),
    }
}

fn is_blank(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null))
}

/// The value an item is sorted, grouped or compared by: its `field` when it is
/// an object and a field is named, the item itself otherwise.
fn keyed<'a>(item: &'a Value, field: Option<&str>) -> Option<&'a Value> {
    match field {
        Some(field) => item.as_object().and_then(|object| object.get(field)),
        None => Some(item),
    }
}

fn number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

fn aggregate(column: &Aggregation, items: &[&Value]) -> Value {
    let values: Vec<&Value> = items
        .iter()
        .filter_map(|item| keyed(item, column.field.as_deref()))
        .filter(|value| !value.is_null())
        .collect();
    let numbers: Vec<f64> = values.iter().filter_map(|value| value.as_f64()).collect();
    match column.function {
        AggregateFn::Count if column.field.is_none() => json!(items.len()),
        AggregateFn::Count => json!(values.len()),
        AggregateFn::CountUnique => {
            let mut seen: Vec<&Value> = Vec::new();
            for value in &values {
                if !seen.contains(value) {
                    seen.push(value);
                }
            }
            json!(seen.len())
        }
        AggregateFn::Sum => number(numbers.iter().sum()),
        AggregateFn::Avg if numbers.is_empty() => Value::Null,
        AggregateFn::Avg => number(numbers.iter().sum::<f64>() / numbers.len() as f64),
        AggregateFn::Min => values
            .iter()
            .min_by(|a, b| compare_values(Some(a), Some(b)))
            .map_or(Value::Null, |value| (*value).clone()),
        AggregateFn::Max => values
            .iter()
            .max_by(|a, b| compare_values(Some(a), Some(b)))
            .map_or(Value::Null, |value| (*value).clone()),
        AggregateFn::Collect => Value::Array(values.into_iter().cloned().collect()),
    }
}

/// The list operations: each reads the array at `array_path` and returns the
/// value written back (a list, or one object for a summary without groups).
fn apply_list(binding: &TransformBinding, items: Vec<Value>) -> Value {
    let field = binding.field.as_deref();
    match binding.operation {
        TransformOp::Sort => {
            let mut items = items;
            let descending = binding.order == Some(SortOrder::Desc);
            // Stable, and blanks stay last in both directions.
            items.sort_by(|a, b| {
                let (a, b) = (keyed(a, field), keyed(b, field));
                match (is_blank(a), is_blank(b)) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) if descending => compare_values(b, a),
                    (false, false) => compare_values(a, b),
                }
            });
            Value::Array(items)
        }
        TransformOp::Limit => {
            let count = binding.count.unwrap_or(1) as usize;
            let skip = match binding.from.unwrap_or_default() {
                LimitFrom::First => 0,
                LimitFrom::Last => items.len().saturating_sub(count),
            };
            Value::Array(items.into_iter().skip(skip).take(count).collect())
        }
        TransformOp::Dedupe => {
            let keys = binding.keys.as_deref();
            let identity = |item: &Value| match keys {
                Some(keys) => Value::Array(
                    keys.iter()
                        .map(|key| keyed(item, Some(key)).cloned().unwrap_or(Value::Null))
                        .collect(),
                ),
                None => item.clone(),
            };
            let mut seen: Vec<Value> = Vec::new();
            let mut kept = Vec::new();
            for item in items {
                let id = identity(&item);
                if !seen.contains(&id) {
                    seen.push(id);
                    kept.push(item);
                }
            }
            Value::Array(kept)
        }
        TransformOp::Summarize => {
            let columns = binding.aggregations.as_deref().unwrap_or(&[]);
            let summary = |group: Option<(&str, &Value)>, members: &[&Value]| {
                let mut row = Map::new();
                if let Some((name, value)) = group {
                    row.insert(name.to_owned(), value.clone());
                }
                for column in columns {
                    row.insert(column.name.clone(), aggregate(column, members));
                }
                Value::Object(row)
            };
            let Some(group_by) = binding.group_by.as_deref() else {
                return summary(None, &items.iter().collect::<Vec<_>>());
            };
            // Groups keep the order in which their first item appears.
            let mut groups: Vec<(Value, Vec<&Value>)> = Vec::new();
            for item in &items {
                let key = keyed(item, Some(group_by)).cloned().unwrap_or(Value::Null);
                match groups.iter_mut().find(|(existing, _)| *existing == key) {
                    Some((_, members)) => members.push(item),
                    None => groups.push((key, vec![item])),
                }
            }
            Value::Array(
                groups
                    .iter()
                    .map(|(key, members)| summary(Some((group_by, key)), members))
                    .collect(),
            )
        }
        TransformOp::SplitOut => {
            let field = field.unwrap_or_default();
            let mut rows = Vec::new();
            for item in items {
                let Some(object) = item.as_object() else {
                    rows.push(item);
                    continue;
                };
                match object.get(field) {
                    // One row per element, the other fields repeated.
                    Some(Value::Array(elements)) => {
                        for element in elements {
                            let mut row = object.clone();
                            row.insert(field.to_owned(), element.clone());
                            rows.push(Value::Object(row));
                        }
                    }
                    _ => rows.push(item),
                }
            }
            Value::Array(rows)
        }
        _ => Value::Array(items),
    }
}

pub fn apply_transform(
    binding: &TransformBinding,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Payload> {
    binding.validate()?;
    let mut output = input.clone();
    match binding.operation {
        TransformOp::Pick => {
            let keys = binding.keys.as_deref().unwrap_or(&[]);
            let mut picked = Map::new();
            for key in keys {
                if let Some(value) = input.get(key) {
                    picked.insert(key.clone(), value.clone());
                }
            }
            output = picked;
        }
        TransformOp::Rename => {
            if let Some(mapping) = &binding.mapping {
                for (from, to) in mapping {
                    if let Some(value) = output.remove(from) {
                        output.insert(to.clone(), value);
                    }
                }
            }
        }
        TransformOp::Template => {
            let template = binding.template.as_deref().unwrap_or("");
            let rendered = interpolate(template, vars, input)?;
            let field = binding.output_field.as_deref().unwrap_or("transformed");
            if let Ok(parsed) = serde_json::from_str::<Value>(&rendered)
                && parsed.is_object()
            {
                if let Some(object) = parsed.as_object() {
                    output.extend(object.clone());
                }
            } else {
                output.insert(field.to_owned(), Value::String(rendered));
            }
        }
        TransformOp::FilterArray => {
            let path = binding.array_path.as_deref().unwrap_or(&[]);
            let field = binding.field.as_deref().unwrap_or("");
            let matcher = binding.matcher.unwrap_or_default();
            let items = payload_at(input, path)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let filtered: Vec<Value> = items
                .into_iter()
                .filter(|item| field_matches(item, field, matcher, binding.value.as_ref()))
                .collect();
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| path.last().cloned().unwrap_or_else(|| "items".into()));
            output.insert(target, Value::Array(filtered));
        }
        TransformOp::Merge => {
            if let Some(Value::Object(defaults)) = &binding.defaults {
                let interpolated =
                    interpolate_value(&Value::Object(defaults.clone()), vars, input)?;
                if let Value::Object(map) = interpolated {
                    for (key, value) in map {
                        output.entry(key).or_insert(value);
                    }
                }
            }
        }
        TransformOp::Sort
        | TransformOp::Limit
        | TransformOp::Dedupe
        | TransformOp::Summarize
        | TransformOp::SplitOut => {
            let path = binding.array_path.as_deref().unwrap_or(&[]);
            // A list operation on something that is not a list is a mistake in
            // the workflow, not an empty result.
            let items = match payload_at(input, path) {
                Some(Value::Array(items)) => items.clone(),
                _ => {
                    return Err(Error::Invalid(format!(
                        "{} found no list at {}",
                        binding.operation.as_str(),
                        path.join(".")
                    )));
                }
            };
            let before = items.len();
            let result = apply_list(binding, items);
            let after = result.as_array().map_or(1, Vec::len);
            let target = binding
                .output_field
                .clone()
                .unwrap_or_else(|| path.last().cloned().unwrap_or_else(|| "items".into()));
            output.insert(target, result);
            output.insert(
                "transform_count".into(),
                json!({ "in": before, "out": after }),
            );
        }
    }
    output.insert("kind".into(), json!("transform"));
    output.insert(
        "transform_operation".into(),
        json!(binding.operation.as_str()),
    );
    let encoded = serde_json::to_string(&output).unwrap_or_default();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "transform output cannot include secret material".into(),
        ));
    }
    crate::model::validate_payload(&output)?;
    Ok(output)
}

impl SqliteStore {
    pub fn execute_transform_claim(&mut self, claim: &crate::model::Claim, now: i64) -> Result<()> {
        if crate::workflow_pin::is_pinned(&claim.node) {
            let output = crate::workflow_pin::pinned_payload(&claim.node)?;
            return self.finish(claim, &output, now);
        }
        let view = crate::ports::ExecutionQueue::run(self, claim.run_id)?;
        let workflow =
            crate::ports::WorkflowStore::revision(self, &view.workflow_id, Some(view.revision))?
                .workflow;
        let dry_run =
            crate::permission::is_plan(crate::permission::effective_mode(&workflow, &claim.node));
        let binding =
            claim.node.transform.as_ref().ok_or_else(|| {
                Error::Invalid("transform nodes require a transform binding".into())
            })?;
        let vars = self.vars_for_workflow(&view.workflow_id)?;
        let scoped = self.scoped_input_for_run(claim.run_id, &claim.input);
        match apply_transform(binding, &vars, &scoped) {
            Ok(mut output) => {
                strip_expression_scope(&mut output, &claim.input, &scoped);
                if dry_run {
                    output.insert("planned".into(), Value::Bool(true));
                }
                self.finish(claim, &output, now)
            }
            Err(_) => self.fail(claim, crate::ports::Failure::InvalidOutput, now),
        }
    }
}

pub fn planned_transform(
    store: &SqliteStore,
    workflow_id: &str,
    node: &Node,
    input: Payload,
) -> Result<Payload> {
    if node.kind != NodeKind::Transform {
        return Err(Error::Invalid("expected a transform node".into()));
    }
    let binding = node
        .transform
        .as_ref()
        .ok_or_else(|| Error::Invalid("transform nodes require a transform binding".into()))?;
    let vars = store.vars_for_workflow(workflow_id)?;
    let scoped = store.scoped_input_for_workflow(workflow_id, &input);
    let mut output = apply_transform(binding, &vars, &scoped)?;
    strip_expression_scope(&mut output, &input, &scoped);
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), Value::String(node.id.clone()));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

pub fn planned_transform_tx(
    tx: &rusqlite::Transaction<'_>,
    node: &Node,
    input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .transform
        .as_ref()
        .ok_or_else(|| Error::Invalid("transform nodes require a transform binding".into()))?;
    let vars = crate::workspace_vars::vars_for_run_tx(tx, run)?;
    let mut output = apply_transform(binding, &vars, &input)?;
    output.insert("planned".into(), Value::Bool(true));
    output.insert("node_id".into(), Value::String(node.id.clone()));
    crate::model::validate_payload(&output)?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn binding(operation: &str, rest: Value) -> TransformBinding {
        let mut document = rest.as_object().cloned().unwrap_or_default();
        document.insert("operation".into(), json!(operation));
        serde_json::from_value(Value::Object(document)).unwrap()
    }

    fn run(operation: &str, rest: Value, input: Value) -> Result<Payload> {
        let binding: TransformBinding = {
            let mut document = rest.as_object().cloned().unwrap_or_default();
            document.insert("operation".into(), json!(operation));
            serde_json::from_value(Value::Object(document))
                .map_err(|_| Error::Invalid("shape".into()))?
        };
        apply_transform(&binding, &BTreeMap::new(), input.as_object().unwrap())
    }

    #[test]
    fn a_result_named_like_a_node_outlives_the_scope_that_is_stripped() {
        let original = json!({"orders": [3, 1, 2]}).as_object().unwrap().clone();
        // What a second run of the same workflow sees: every node's last output, by id.
        let mut scoped = original.clone();
        let earlier = json!({"kind": "transform", "top": [9]});
        scoped.insert("top".into(), earlier.clone());
        scoped.insert("other".into(), json!({"note": "from another node"}));
        scoped.insert("trigger".into(), json!({"orders": [3, 1, 2]}));
        scoped.insert(
            "$node".into(),
            json!({"top": earlier, "other": {"note": "from another node"}}),
        );

        let limit = binding(
            "limit",
            json!({"array_path": ["orders"], "count": 1, "output_field": "top"}),
        );
        let mut output = apply_transform(&limit, &BTreeMap::new(), &scoped).unwrap();
        strip_expression_scope(&mut output, &original, &scoped);
        assert_eq!(output["top"], json!([3]), "the step's own result stays");
        assert!(
            !output.contains_key("other")
                && !output.contains_key("$node")
                && !output.contains_key("trigger")
        );

        // A key the scope added and the step did not write is still removed.
        let sort = binding("sort", json!({"array_path": ["orders"]}));
        let mut output = apply_transform(&sort, &BTreeMap::new(), &scoped).unwrap();
        strip_expression_scope(&mut output, &original, &scoped);
        assert!(!output.contains_key("top") && !output.contains_key("other"));
        assert_eq!(output["orders"], json!([1, 2, 3]));
    }

    #[test]
    fn list_operations_need_schema_27_and_the_older_ones_do_not() {
        for (operation, schema) in [
            (TransformOp::Pick, 14),
            (TransformOp::FilterArray, 14),
            (TransformOp::Sort, 27),
            (TransformOp::Limit, 27),
            (TransformOp::Dedupe, 27),
            (TransformOp::Summarize, 27),
            (TransformOp::SplitOut, 27),
        ] {
            assert_eq!(operation.min_schema(), schema, "{}", operation.as_str());
        }
        assert_eq!(LIST_VERSION, crate::model::MAX_SCHEMA);
    }

    #[test]
    fn sort_is_stable_typed_and_keeps_blanks_last() {
        let input = json!({"rows": [
            {"n": 10, "tag": "b"}, {"n": 2, "tag": "a"}, {"tag": "none"}, {"n": null, "tag": "null"},
            {"n": 2, "tag": "c"}, {"n": "text", "tag": "s"}, {"n": 2.5, "tag": "d"}
        ]});
        let tags = |output: &Payload| -> Vec<String> {
            output["rows"]
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row["tag"].as_str().unwrap().to_owned())
                .collect()
        };
        let asc = run(
            "sort",
            json!({"array_path": ["rows"], "field": "n"}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(tags(&asc), ["a", "c", "d", "b", "s", "none", "null"]);
        let desc = run(
            "sort",
            json!({"array_path": ["rows"], "field": "n", "order": "desc"}),
            input,
        )
        .unwrap();
        assert_eq!(tags(&desc), ["s", "b", "d", "a", "c", "none", "null"]);
        assert_eq!(asc["transform_count"], json!({"in": 7, "out": 7}));

        let scalars = run(
            "sort",
            json!({"array_path": ["v"], "output_field": "sorted"}),
            json!({"v": [3, 1, 20, 2]}),
        )
        .unwrap();
        assert_eq!(scalars["sorted"], json!([1, 2, 3, 20]));
        assert_eq!(scalars["v"], json!([3, 1, 20, 2]));
    }

    #[test]
    fn limit_and_dedupe_keep_the_first_of_each() {
        let input = json!({"data": {"rows": [1, 2, 2, 3, 1, 4]}});
        let first = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 2}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(first["rows"], json!([1, 2]));
        let last = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 2, "from": "last"}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(last["rows"], json!([1, 4]));
        let all = run(
            "limit",
            json!({"array_path": ["data", "rows"], "count": 50}),
            input.clone(),
        )
        .unwrap();
        assert_eq!(all["rows"].as_array().unwrap().len(), 6);
        let unique = run("dedupe", json!({"array_path": ["data", "rows"]}), input).unwrap();
        assert_eq!(unique["rows"], json!([1, 2, 3, 4]));

        let people = json!({"people": [
            {"email": "a@x.io", "name": "A", "n": 1}, {"email": "b@x.io", "name": "B", "n": 2},
            {"email": "a@x.io", "name": "A again", "n": 3}, {"name": "no email", "n": 4}, {"name": "no email 2", "n": 5}
        ]});
        let by_email = run(
            "dedupe",
            json!({"array_path": ["people"], "keys": ["email"]}),
            people,
        )
        .unwrap();
        let kept: Vec<i64> = by_email["people"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["n"].as_i64().unwrap())
            .collect();
        assert_eq!(kept, [1, 2, 4]);
    }

    #[test]
    fn summarize_groups_in_order_of_appearance() {
        let input = json!({"orders": [
            {"city": "Recife", "total": 10, "sku": "a"}, {"city": "Lisboa", "total": 5.5, "sku": "b"},
            {"city": "Recife", "total": 30, "sku": "a"}, {"city": "Recife", "total": null, "sku": "c"},
            {"total": 1, "sku": "d"}
        ]});
        let grouped = run("summarize", json!({"array_path": ["orders"], "group_by": "city", "output_field": "by_city", "aggregations": [
            {"function": "count", "as": "orders"}, {"function": "count", "field": "total", "as": "priced"},
            {"function": "sum", "field": "total", "as": "revenue"}, {"function": "avg", "field": "total", "as": "average"},
            {"function": "min", "field": "total", "as": "smallest"}, {"function": "max", "field": "total", "as": "largest"},
            {"function": "count_unique", "field": "sku", "as": "skus"}, {"function": "collect", "field": "sku", "as": "list"}
        ]}), input.clone()).unwrap();
        assert_eq!(
            grouped["by_city"],
            json!([
                {"city": "Recife", "orders": 3, "priced": 2, "revenue": 40, "average": 20, "smallest": 10, "largest": 30, "skus": 2, "list": ["a", "a", "c"]},
                {"city": "Lisboa", "orders": 1, "priced": 1, "revenue": 5.5, "average": 5.5, "smallest": 5.5, "largest": 5.5, "skus": 1, "list": ["b"]},
                {"city": null, "orders": 1, "priced": 1, "revenue": 1, "average": 1, "smallest": 1, "largest": 1, "skus": 1, "list": ["d"]}
            ])
        );
        assert_eq!(grouped["transform_count"], json!({"in": 5, "out": 3}));

        let whole = run("summarize", json!({"array_path": ["orders"], "output_field": "totals", "aggregations": [
            {"function": "sum", "field": "total", "as": "revenue"}, {"function": "avg", "field": "missing", "as": "nothing"}
        ]}), input).unwrap();
        assert_eq!(whole["totals"], json!({"revenue": 46.5, "nothing": null}));
    }

    #[test]
    fn split_out_makes_one_row_per_element() {
        let input = json!({"orders": [
            {"id": 1, "lines": ["a", "b"]}, {"id": 2, "lines": []}, {"id": 3, "lines": "one"}, {"id": 4}, 7
        ]});
        let rows = run(
            "split_out",
            json!({"array_path": ["orders"], "field": "lines"}),
            input,
        )
        .unwrap();
        assert_eq!(
            rows["orders"],
            json!([
                {"id": 1, "lines": "a"}, {"id": 1, "lines": "b"}, {"id": 3, "lines": "one"}, {"id": 4}, 7
            ])
        );
        assert_eq!(rows["transform_count"], json!({"in": 5, "out": 5}));
    }

    #[test]
    fn a_list_operation_refuses_what_is_not_a_list_and_a_bad_binding() {
        assert!(
            run(
                "sort",
                json!({"array_path": ["rows"]}),
                json!({"rows": {"a": 1}})
            )
            .is_err()
        );
        assert!(
            run(
                "limit",
                json!({"array_path": ["missing"], "count": 1}),
                json!({"rows": []})
            )
            .is_err()
        );
        for (operation, rest) in [
            ("sort", json!({})),
            ("sort", json!({"array_path": ["rows"], "field": "no good"})),
            ("limit", json!({"array_path": ["rows"]})),
            ("limit", json!({"array_path": ["rows"], "count": 0})),
            ("limit", json!({"array_path": ["rows"], "count": 10_001})),
            ("dedupe", json!({"array_path": ["rows"], "keys": []})),
            ("summarize", json!({"array_path": ["rows"]})),
            (
                "summarize",
                json!({"array_path": ["rows"], "aggregations": [{"function": "sum", "as": "x"}]}),
            ),
            (
                "summarize",
                json!({"array_path": ["rows"], "group_by": "x", "aggregations": [{"function": "count", "as": "x"}]}),
            ),
            (
                "summarize",
                json!({"array_path": ["rows"], "aggregations": [{"function": "count", "as": "n"}, {"function": "count", "as": "n"}]}),
            ),
            ("split_out", json!({"array_path": ["rows"]})),
        ] {
            assert!(
                run(operation, rest.clone(), json!({"rows": []})).is_err(),
                "{operation} {rest}"
            );
        }
        // Unknown options are refused, as before.
        assert!(
            serde_json::from_value::<TransformBinding>(
                json!({"operation": "sort", "array_path": ["rows"], "direction": "up"})
            )
            .is_err()
        );
        // A result that would carry secret material is refused like any transform output.
        let leaked = run(
            "limit",
            json!({"array_path": ["rows"], "count": 1}),
            json!({"rows": ["authorization: yes"]}),
        );
        assert!(leaked.is_err());
    }

    #[test]
    fn pick_rename_and_filter_are_deterministic() {
        let input = json!({
            "keep": 1,
            "drop": 2,
            "items": [
                {"name": "alpha", "ok": true},
                {"name": "beta", "ok": false}
            ]
        })
        .as_object()
        .unwrap()
        .clone();
        let pick = TransformBinding {
            operation: TransformOp::Pick,
            keys: Some(vec!["keep".into()]),
            mapping: None,
            template: None,
            array_path: None,
            field: None,
            matcher: None,
            value: None,
            defaults: None,
            output_field: None,
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let picked = apply_transform(&pick, &BTreeMap::new(), &input).unwrap();
        assert_eq!(picked.get("keep"), Some(&json!(1)));
        assert!(picked.get("drop").is_none());

        let rename = TransformBinding {
            operation: TransformOp::Rename,
            keys: None,
            mapping: Some(BTreeMap::from([("keep".into(), "kept".into())])),
            template: None,
            array_path: None,
            field: None,
            matcher: None,
            value: None,
            defaults: None,
            output_field: None,
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let renamed = apply_transform(&rename, &BTreeMap::new(), &input).unwrap();
        assert_eq!(renamed.get("kept"), Some(&json!(1)));

        let filter = TransformBinding {
            operation: TransformOp::FilterArray,
            keys: None,
            mapping: None,
            template: None,
            array_path: Some(vec!["items".into()]),
            field: Some("ok".into()),
            matcher: Some(FilterMatch::Equals),
            value: Some(json!(true)),
            defaults: None,
            output_field: Some("items".into()),
            ..binding("pick", json!({"keys": ["keep"]}))
        };
        let filtered = apply_transform(&filter, &BTreeMap::new(), &input).unwrap();
        assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    }
}
