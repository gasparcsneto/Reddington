//! Structured JSON Schema output validation for llm, agent, and router nodes.
use crate::model::{Error, Node, NodeKind, Payload, Result};
use crate::model_providers::contains_secret_material;
use crate::workflow_resilience::redact_summary;
use serde_json::{Map, Value, json};

const ALLOWED_TYPES: &[&str] = &["string", "number", "boolean", "array", "object", "integer"];
const MAX_SCHEMA_BYTES: usize = 16_384;
const MAX_FIELDS: usize = 64;

pub fn supports_schema(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Llm | NodeKind::Agent | NodeKind::Router)
}

pub fn validate_node(node: &Node, schema_version: u32) -> Result<()> {
    if node.output_schema.is_none() && !node.repair_on_invalid {
        return Ok(());
    }
    if !supports_schema(node.kind) {
        return Err(Error::Invalid(
            "output_schema is only valid on llm, agent, and router nodes".into(),
        ));
    }
    if schema_version < 20 {
        return Err(Error::Invalid(
            "output_schema requires workflow schema_version 20".into(),
        ));
    }
    if let Some(schema) = &node.output_schema {
        validate_schema_syntax(schema)?;
    }
    Ok(())
}

pub fn validate_schema_syntax(schema: &Value) -> Result<()> {
    let encoded = serde_json::to_vec(schema).map_err(|_| Error::Invalid("invalid JSON".into()))?;
    if encoded.len() > MAX_SCHEMA_BYTES {
        return Err(Error::Invalid("output_schema exceeds 16 KiB".into()));
    }
    if contains_secret_material(&encoded_text(schema)) {
        return Err(Error::Invalid(
            "output_schema cannot include raw secret material".into(),
        ));
    }
    let object = schema
        .as_object()
        .ok_or_else(|| Error::Invalid("output_schema must be a JSON object".into()))?;
    if object.is_empty() {
        return Err(Error::Invalid("output_schema cannot be empty".into()));
    }
    if is_json_schema(object) {
        validate_json_schema_object(object)?;
    } else {
        validate_simple_map(object)?;
    }
    Ok(())
}

pub fn attach(node: &Node, output: &mut Payload) -> Result<()> {
    let Some(schema) = node.output_schema.as_ref() else {
        return Ok(());
    };
    if !supports_schema(node.kind) {
        return Ok(());
    }
    let raw = extract_source_text(node, output);
    let report = validate_output(schema, &raw);
    output.insert("schema_valid".into(), Value::Bool(report.valid));
    output.insert(
        "parsed_json".into(),
        report.parsed.clone().unwrap_or(Value::Null),
    );
    output.insert(
        "validation_errors".into(),
        Value::Array(
            report
                .errors
                .iter()
                .map(|error| Value::String(redact_summary(error)))
                .collect(),
        ),
    );
    crate::model::validate_payload(output)
}

pub fn needs_repair(node: &Node, output: &Payload) -> bool {
    node.repair_on_invalid
        && node.output_schema.is_some()
        && supports_schema(node.kind)
        && output.get("schema_valid").and_then(Value::as_bool) == Some(false)
        && output.get("planned").and_then(Value::as_bool) != Some(true)
        && output.get("pinned").and_then(Value::as_bool) != Some(true)
}

pub fn repair_prompt(node: &Node, output: &Payload) -> String {
    let schema = node
        .output_schema
        .as_ref()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "{}".into());
    let errors = output
        .get("validation_errors")
        .cloned()
        .unwrap_or_else(|| json!([]));
    let previous = extract_source_text(node, output);
    format!(
        "Repair the following model output so it is valid JSON matching this schema.\n\
         Return JSON only.\nSchema:\n{schema}\nValidation errors:\n{errors}\nPrevious output:\n{previous}"
    )
}

pub fn replace_reply(node: &Node, output: &mut Payload, reply: &str) {
    let field = reply_field(node);
    output.insert(field, Value::String(reply.to_owned()));
    if node.kind == NodeKind::Router {
        output.insert("output".into(), Value::String(reply.to_owned()));
        output.insert("reply".into(), Value::String(reply.to_owned()));
    }
}

struct Report {
    valid: bool,
    parsed: Option<Value>,
    errors: Vec<String>,
}

fn validate_output(schema: &Value, raw: &str) -> Report {
    match extract_json(raw) {
        Some(parsed) => {
            let errors = match_schema(schema, &parsed);
            Report {
                valid: errors.is_empty(),
                parsed: Some(parsed),
                errors,
            }
        }
        None => Report {
            valid: false,
            parsed: None,
            errors: vec!["output is not valid JSON".into()],
        },
    }
}

pub fn extract_json(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        return Some(value);
    }
    if let Some(fenced) = fenced_block(trimmed)
        && let Ok(value) = serde_json::from_str::<Value>(fenced.trim())
    {
        return Some(value);
    }
    let start = trimmed.find(['{', '['])?;
    let end = trimmed.rfind(['}', ']'])?;
    if end < start {
        return None;
    }
    serde_json::from_str(&trimmed[start..=end]).ok()
}

fn fenced_block(raw: &str) -> Option<&str> {
    let lower = raw.to_ascii_lowercase();
    let marker = if let Some(index) = lower.find("```json") {
        index + 7
    } else {
        lower.find("```")? + 3
    };
    let rest = raw.get(marker..)?;
    let rest = rest.strip_prefix('\n').unwrap_or(rest);
    let end = rest.find("```")?;
    Some(&rest[..end])
}

fn match_schema(schema: &Value, parsed: &Value) -> Vec<String> {
    let Some(object) = schema.as_object() else {
        return vec!["output_schema must be a JSON object".into()];
    };
    if is_json_schema(object) {
        match_json_schema(object, parsed)
    } else {
        match_simple_map(object, parsed)
    }
}

fn match_simple_map(schema: &Map<String, Value>, parsed: &Value) -> Vec<String> {
    let Some(object) = parsed.as_object() else {
        return vec!["parsed JSON must be an object".into()];
    };
    let mut errors = Vec::new();
    for (key, expected) in schema {
        let Some(type_name) = expected.as_str() else {
            errors.push(format!("schema field {key} must be a type name"));
            continue;
        };
        match object.get(key) {
            None => errors.push(format!("missing required key {key}")),
            Some(value) if !type_matches(type_name, value) => {
                errors.push(format!("key {key} expected {type_name}"));
            }
            Some(_) => {}
        }
    }
    errors
}

fn match_json_schema(schema: &Map<String, Value>, parsed: &Value) -> Vec<String> {
    let mut errors = Vec::new();
    if let Some(expected) = schema.get("type").and_then(Value::as_str)
        && !type_matches(expected, parsed)
    {
        errors.push(format!("root expected {expected}"));
        return errors;
    }
    let Some(object) = parsed.as_object() else {
        if schema.get("type").and_then(Value::as_str) == Some("object") {
            errors.push("parsed JSON must be an object".into());
        }
        return errors;
    };
    let required = required_keys(schema);
    for key in &required {
        if !object.contains_key(key) {
            errors.push(format!("missing required key {key}"));
        }
    }
    if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
        for (key, spec) in properties {
            let Some(value) = object.get(key) else {
                continue;
            };
            if let Some(type_name) = spec.get("type").and_then(Value::as_str)
                && !type_matches(type_name, value)
            {
                errors.push(format!("key {key} expected {type_name}"));
            }
        }
    }
    errors
}

fn required_keys(schema: &Map<String, Value>) -> Vec<String> {
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        return required
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
    }
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.keys().cloned().collect())
        .unwrap_or_default()
}

fn type_matches(expected: &str, value: &Value) -> bool {
    match expected {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => false,
    }
}

fn is_json_schema(object: &Map<String, Value>) -> bool {
    object.contains_key("type")
        || object.contains_key("properties")
        || object.contains_key("required")
}

fn validate_simple_map(object: &Map<String, Value>) -> Result<()> {
    if object.len() > MAX_FIELDS {
        return Err(Error::Invalid(
            "output_schema supports at most 64 fields".into(),
        ));
    }
    for (key, value) in object {
        if key.is_empty() || key.len() > 64 {
            return Err(Error::Invalid("invalid output_schema field name".into()));
        }
        let Some(type_name) = value.as_str() else {
            return Err(Error::Invalid(
                "simple output_schema maps field names to type strings".into(),
            ));
        };
        if !ALLOWED_TYPES.contains(&type_name) {
            return Err(Error::Invalid(format!(
                "unsupported output_schema type {type_name}"
            )));
        }
    }
    Ok(())
}

fn validate_json_schema_object(object: &Map<String, Value>) -> Result<()> {
    if let Some(kind) = object.get("type") {
        let Some(type_name) = kind.as_str() else {
            return Err(Error::Invalid("JSON Schema type must be a string".into()));
        };
        if type_name != "object" {
            return Err(Error::Invalid(
                "output_schema JSON Schema type must be object".into(),
            ));
        }
    }
    if let Some(required) = object.get("required") {
        let Some(items) = required.as_array() else {
            return Err(Error::Invalid(
                "JSON Schema required must be an array".into(),
            ));
        };
        if items.iter().any(|item| item.as_str().is_none()) {
            return Err(Error::Invalid(
                "JSON Schema required entries must be strings".into(),
            ));
        }
    }
    if let Some(properties) = object.get("properties") {
        let Some(map) = properties.as_object() else {
            return Err(Error::Invalid(
                "JSON Schema properties must be an object".into(),
            ));
        };
        if map.len() > MAX_FIELDS {
            return Err(Error::Invalid(
                "output_schema supports at most 64 fields".into(),
            ));
        }
        for (key, spec) in map {
            if key.is_empty() || key.len() > 64 {
                return Err(Error::Invalid("invalid output_schema field name".into()));
            }
            let Some(spec) = spec.as_object() else {
                return Err(Error::Invalid(
                    "JSON Schema properties must map to objects".into(),
                ));
            };
            if let Some(type_name) = spec.get("type").and_then(Value::as_str)
                && !ALLOWED_TYPES.contains(&type_name)
            {
                return Err(Error::Invalid(format!(
                    "unsupported output_schema type {type_name}"
                )));
            }
        }
    } else if object.get("type").and_then(Value::as_str) == Some("object")
        && object.get("required").is_none()
    {
        return Err(Error::Invalid(
            "JSON Schema object requires properties or required".into(),
        ));
    }
    Ok(())
}

fn extract_source_text(node: &Node, output: &Payload) -> String {
    let field = reply_field(node);
    if let Some(text) = output.get(&field).and_then(Value::as_str) {
        return text.to_owned();
    }
    if let Some(text) = output.get("reply").and_then(Value::as_str) {
        return text.to_owned();
    }
    if let Some(text) = output.get("output").and_then(Value::as_str) {
        return text.to_owned();
    }
    serde_json::to_string(output).unwrap_or_default()
}

fn reply_field(node: &Node) -> String {
    if let Some(binding) = &node.model {
        return binding.output_key().to_owned();
    }
    if let Some(binding) = &node.agent {
        return binding.output_key().to_owned();
    }
    "reply".into()
}

fn encoded_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub fn validate_workflow(workflow: &crate::model::Workflow) -> Result<()> {
    for node in &workflow.nodes {
        validate_node(node, workflow.schema_version)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_fenced_json_and_validates_types() {
        let raw = "```json\n{\"label\":\"ok\",\"score\":2}\n```";
        let parsed = extract_json(raw).unwrap();
        assert_eq!(parsed["label"], json!("ok"));
        let schema = json!({"label": "string", "score": "number"});
        assert!(match_schema(&schema, &parsed).is_empty());
        let bad = json!({"label": 1});
        let errors = match_schema(&schema, &bad);
        assert!(errors.iter().any(|error| error.contains("missing")));
        assert!(errors.iter().any(|error| error.contains("expected string")));
    }

    #[test]
    fn rejects_malformed_schema() {
        assert!(validate_schema_syntax(&json!("nope")).is_err());
        assert!(validate_schema_syntax(&json!({"label": "uuid"})).is_err());
        assert!(validate_schema_syntax(&json!({"type": "object"})).is_err());
    }
}
