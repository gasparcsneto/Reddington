//! Validation of the optional pages of a published form before it admits a workflow.
use crate::model::{Error, Payload, Result, valid_id};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeSet;

const MAX_PAGES: usize = 8;
const MAX_FIELDS: usize = 32;
const MAX_PRECISE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    title: String,
    fields: Vec<String>,
}

fn clock_part(pair: &[u8], limit: u8) -> bool {
    pair.iter().all(u8::is_ascii_digit) && (pair[0] - b'0') * 10 + pair[1] - b'0' < limit
}

pub(crate) fn valid_time_of_day(value: &str) -> bool {
    let bytes = value.as_bytes();
    matches!(bytes.len(), 5 | 8)
        && bytes[2] == b':'
        && clock_part(&bytes[..2], 24)
        && clock_part(&bytes[3..5], 60)
        && (bytes.len() == 5 || (bytes[5] == b':' && clock_part(&bytes[6..8], 60)))
}

fn properties(schema: &Value) -> Result<&Map<String, Value>> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .filter(|fields| !fields.is_empty() && fields.len() <= MAX_FIELDS)
        .ok_or_else(|| Error::Invalid("paged forms require 1 to 32 schema properties".into()))
}

fn required(schema: &Value, fields: &Map<String, Value>) -> Result<BTreeSet<String>> {
    let Some(raw) = schema.get("required") else {
        return Ok(BTreeSet::new());
    };
    let raw: Vec<String> = serde_json::from_value(raw.clone())
        .map_err(|_| Error::Invalid("required form fields must be names".into()))?;
    let count = raw.len();
    let names = raw.into_iter().collect::<BTreeSet<_>>();
    if names.len() != count || names.iter().any(|name| !fields.contains_key(name)) {
        return Err(Error::Invalid(
            "invalid required field in published form".into(),
        ));
    }
    Ok(names)
}

pub fn uses_pages(mode: &str, schema: &Value) -> bool {
    mode == "form" && schema.get("x-reddington-pages").is_some()
}

pub(crate) fn validate_schema(mode: &str, schema: &Value) -> Result<()> {
    let Some(raw) = schema.get("x-reddington-pages") else {
        return Ok(());
    };
    let json_object_schema = schema.get("type").is_none_or(|value| value == "object");
    if mode != "form" || !json_object_schema || schema.get("fields").is_some() {
        return Err(Error::Invalid(
            "pages require a published form with a properties schema".into(),
        ));
    }
    let pages: Vec<Page> = serde_json::from_value(raw.clone())
        .map_err(|_| Error::Invalid("invalid published form pages".into()))?;
    let fields = properties(schema)?;
    required(schema, fields)?;
    if pages.len() < 2 || pages.len() > MAX_PAGES {
        return Err(Error::Invalid(
            "published forms can have 2 to 8 pages".into(),
        ));
    }
    let mut visited = BTreeSet::new();
    for page in &pages {
        if !crate::model::valid_text(&page.title, 100, false) || page.fields.is_empty() {
            return Err(Error::Invalid(
                "each form page needs a short title and fields".into(),
            ));
        }
        for name in &page.fields {
            if !valid_id(name) || !visited.insert(name.as_str()) || !fields.contains_key(name) {
                return Err(Error::Invalid(
                    "each form field belongs to exactly one page".into(),
                ));
            }
        }
    }
    if visited.len() != fields.len() {
        return Err(Error::Invalid(
            "all form fields must be assigned to a page".into(),
        ));
    }
    for spec in fields.values() {
        if !spec.as_object().is_some_and(|keys| {
            keys.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "type" | "title" | "description" | "format" | "enum"
                )
            })
        }) {
            return Err(Error::Invalid(
                "unsupported constraint in a paged form".into(),
            ));
        }
        let kind = spec.get("type").and_then(Value::as_str);
        let format = spec.get("format").and_then(Value::as_str);
        if !matches!(kind, Some("string" | "boolean" | "number" | "integer"))
            || spec.get("format").is_some_and(|value| !value.is_string())
            || !matches!(format, None | Some("time" | "date" | "email"))
            || (format.is_some() && kind != Some("string"))
        {
            return Err(Error::Invalid("unsupported field in a paged form".into()));
        }
        if let Some(choices) = spec.get("enum")
            && (kind != Some("string")
                || !choices.as_array().is_some_and(|values| {
                    !values.is_empty()
                        && values.len() <= 32
                        && values.iter().all(|choice| {
                            choice.as_str().is_some_and(|text| {
                                crate::model::valid_text(text, 80, false)
                                    && valid_format(spec, choice)
                            })
                        })
                }))
        {
            return Err(Error::Invalid("invalid choices in a paged form".into()));
        }
    }
    Ok(())
}

fn missing(value: &Value) -> bool {
    value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty())
}

fn valid_format(spec: &Value, value: &Value) -> bool {
    match spec.get("format").and_then(Value::as_str) {
        Some("time") => value.as_str().is_some_and(valid_time_of_day),
        Some("date") => value
            .as_str()
            .is_some_and(crate::workflow_human_input::is_calendar_day),
        Some("email") => value
            .as_str()
            .is_some_and(crate::notify_email::valid_address),
        _ => true,
    }
}

fn valid_value(spec: &Value, value: &Value) -> bool {
    let valid_kind = match spec.get("type").and_then(Value::as_str) {
        Some("boolean") => value.is_boolean(),
        Some("number") => value.is_number(),
        Some("integer") => value
            .as_i64()
            .is_some_and(|number| number.unsigned_abs() <= MAX_PRECISE_INTEGER),
        Some("string") => value.as_str().is_some_and(|text| text.len() <= 4096),
        _ => false,
    };
    valid_kind
        && spec
            .get("enum")
            .and_then(Value::as_array)
            .is_none_or(|list| list.contains(value))
        && valid_format(spec, value)
}

pub(crate) fn validate_input(mode: &str, schema: &Value, input: &Payload) -> Result<()> {
    if mode != "form" {
        return Ok(());
    }
    if uses_pages(mode, schema) {
        let fields = properties(schema)?;
        let required = required(schema, fields)?;
        if input.keys().any(|name| !fields.contains_key(name)) {
            return Err(Error::Invalid(
                "published form contains an unknown field".into(),
            ));
        }
        for (name, spec) in fields {
            match input.get(name).filter(|value| !missing(value)) {
                Some(value) if valid_value(spec, value) => {}
                Some(_) => {
                    return Err(Error::Invalid(format!(
                        "invalid value for form field {name}"
                    )));
                }
                None if required.contains(name) => {
                    return Err(Error::Invalid(format!(
                        "missing required form field {name}"
                    )));
                }
                None => {}
            }
        }
        return crate::workflow_nodes::reject_secret_value(&Value::Object(input.clone())).map_err(
            |_| Error::Invalid("published forms cannot include raw secret material".into()),
        );
    }

    // Existing forms keep their input contract. Only newly supported clock
    // fields get typed validation when they are declared in those forms.
    if let Some(fields) = schema
        .get("fields")
        .and_then(Value::as_array)
        .or_else(|| schema.as_array())
    {
        for field in fields {
            if let (Some("time"), Some(name)) = (
                field.get("type").and_then(Value::as_str),
                field.get("name").and_then(Value::as_str),
            ) {
                validate_flat_time(
                    input,
                    name,
                    field.get("required").and_then(Value::as_bool) == Some(true),
                )?;
            }
        }
    } else if let Some(fields) = schema.get("properties").and_then(Value::as_object) {
        for (name, spec) in fields {
            if spec.get("format").and_then(Value::as_str) == Some("time") {
                let needed = schema
                    .get("required")
                    .and_then(Value::as_array)
                    .is_some_and(|list| list.iter().any(|entry| entry.as_str() == Some(name)));
                validate_flat_time(input, name, needed)?;
            }
        }
    }
    Ok(())
}

fn validate_flat_time(input: &Payload, name: &str, required: bool) -> Result<()> {
    match input.get(name).filter(|value| !missing(value)) {
        Some(value) if value.as_str().is_some_and(valid_time_of_day) => Ok(()),
        None if !required => Ok(()),
        _ => Err(Error::Invalid(
            "expected a valid time for the published form".into(),
        )),
    }
}
