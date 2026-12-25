//! Schema-14 deterministic JSON transform nodes.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::ExecutionQueue;
use crate::sqlite::SqliteStore;
use crate::workspace_vars::{interpolate, interpolate_value};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

fn strip_expression_scope(output: &mut Payload, original: &Payload, scoped: &Payload) {
    output.remove("$node");
    if !original.contains_key("trigger") {
        output.remove("trigger");
    }
    if let Some(Value::Object(nodes)) = scoped.get("$node") {
        for key in nodes.keys() {
            if !original.contains_key(key) {
                output.remove(key);
            }
        }
    }
}

pub const IR_VERSION: u32 = 14;
const MAX_KEYS: usize = 64;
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
}

impl TransformOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pick => "pick",
            Self::Rename => "rename",
            Self::Template => "template",
            Self::FilterArray => "filter_array",
            Self::Merge => "merge",
        }
    }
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
}

impl TransformBinding {
    pub fn validate(&self) -> Result<()> {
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
        };
        let filtered = apply_transform(&filter, &BTreeMap::new(), &input).unwrap();
        assert_eq!(filtered["items"].as_array().unwrap().len(), 1);
    }
}
