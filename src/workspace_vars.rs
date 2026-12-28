//! Workspace-scoped non-secret variables and `{{vars.KEY}}` / `{{input.*}}` interpolation.
use crate::model::{Error, Payload, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, secret_configured, valid_env_name};
use crate::sqlite::SqliteStore;
use crate::studio_workspaces::resolve_workspace_id;
use crate::{datetime, expression_filters};
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const SCHEMA_VERSION: i64 = 37;
const _: () = assert!(SCHEMA_VERSION > crate::prompt_library::SCHEMA_VERSION);
pub const MAX_VARIABLES: i64 = 128;
const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 4_096;
const MAX_DESCRIPTION: usize = 512;
pub(crate) const MAX_TEMPLATE: usize = 16_384;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS workspace_variables (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    description TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL CHECK(updated_at >= created_at),
    UNIQUE(workspace_id, key)
);
CREATE INDEX IF NOT EXISTS workspace_variables_workspace
    ON workspace_variables(workspace_id, key);
PRAGMA user_version=37;
";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableDraft {
    pub id: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableUpdate {
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceVariable {
    pub id: String,
    pub workspace_id: String,
    pub key: String,
    pub value: String,
    pub description: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// A response-only view; never use masked text as a variable binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WorkspaceVariableView {
    #[serde(flatten)]
    pub variable: WorkspaceVariable,
    pub redacted: bool,
}

fn known_sensitive_values(rows: &[WorkspaceVariable]) -> Vec<&str> {
    rows.iter()
        .filter(|row| {
            !row.value.is_empty()
                && (looks_like_secret_key(&row.key) || looks_like_secret_value(&row.value))
        })
        .map(|row| row.value.as_str())
        .collect()
}

fn contains_known_value(text: &str, known: &[&str]) -> bool {
    known.iter().any(|value| text.contains(*value))
}

fn public_variable(mut variable: WorkspaceVariable, known: &[&str]) -> WorkspaceVariableView {
    let key_hidden =
        looks_like_secret_value(&variable.key) || contains_known_value(&variable.key, known);
    let value_hidden = looks_like_secret_key(&variable.key)
        || looks_like_secret_value(&variable.value)
        || contains_known_value(&variable.value, known)
        || key_hidden;
    let description_hidden = value_hidden
        || looks_like_secret_value(&variable.description)
        || contains_known_value(&variable.description, known);
    if key_hidden {
        variable.key = "***".into();
    }
    if value_hidden {
        variable.value = "***".into();
    }
    if description_hidden {
        variable.description = "***".into();
    }
    WorkspaceVariableView {
        variable,
        redacted: key_hidden || value_hidden || description_hidden,
    }
}

fn safe_variable_identity(variable: &WorkspaceVariable, known: &[&str]) -> bool {
    [&variable.id, &variable.workspace_id]
        .into_iter()
        .all(|id| !contains_secret_material(id) && !contains_known_value(id, known))
}

pub(crate) fn require_exportable_variable_rows(
    rows: &[WorkspaceVariable],
    selected: impl Fn(&WorkspaceVariable) -> bool,
) -> Result<()> {
    let known = known_sensitive_values(rows);
    if rows.iter().filter(|row| selected(row)).any(|row| {
        !safe_variable_identity(row, &known) || public_variable(row.clone(), &known).redacted
    }) {
        return Err(Error::Invalid(
            "export contains a sensitive workspace variable; remove it or use an environment reference"
                .into(),
        ));
    }
    Ok(())
}

pub(crate) fn assert_known_variable_export_text(
    rows: &[WorkspaceVariable],
    exported: &str,
) -> Result<()> {
    let known = known_sensitive_values(rows);
    if contains_known_value(exported, &known) {
        return Err(Error::Invalid(
            "export contains a known sensitive workspace value".into(),
        ));
    }
    Ok(())
}

pub(crate) fn assert_known_variable_export_hygiene(
    rows: &[WorkspaceVariable],
    exported: &Value,
) -> Result<()> {
    fn contains_known(value: &Value, known: &[&str]) -> bool {
        match value {
            Value::String(text) => contains_known_value(text, known),
            Value::Array(items) => items.iter().any(|item| contains_known(item, known)),
            Value::Object(fields) => fields.iter().any(|(key, value)| {
                contains_known_value(key, known) || contains_known(value, known)
            }),
            _ => false,
        }
    }
    let known = known_sensitive_values(rows);
    if !known.is_empty() && contains_known(exported, &known) {
        return Err(Error::Invalid(
            "export contains a known sensitive workspace value".into(),
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnvStatusItem {
    pub name: String,
    pub is_set: bool,
    pub used_by: Vec<EnvUsage>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EnvUsage {
    pub kind: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
}

const SELECT: &str =
    "SELECT id,workspace_id,key,value,description,created_at,updated_at FROM workspace_variables";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    Ok(())
}

pub fn valid_variable_key(key: &str) -> bool {
    let mut bytes = key.bytes();
    matches!(bytes.next(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'_'))
        && key.len() <= MAX_KEY
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

pub fn looks_like_secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("password")
        || lowered.contains("passwd")
        || lowered.contains("api_key")
        || lowered.contains("apikey")
        || lowered.contains("authorization")
        || lowered.ends_with("_key")
}

pub fn looks_like_secret_value(value: &str) -> bool {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return false;
    }
    if contains_secret_material(trimmed) {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    if lowered.starts_with("sk-")
        || lowered.starts_with("ghp_")
        || lowered.starts_with("xox")
        || lowered.contains("bearer ")
    {
        return true;
    }
    trimmed.len() >= 32
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'='))
        && trimmed.bytes().any(|byte| byte.is_ascii_digit())
        && trimmed.bytes().any(|byte| byte.is_ascii_alphabetic())
}

fn reject_secret_binding(key: &str, value: &str) -> Result<()> {
    if looks_like_secret_key(key) || looks_like_secret_value(value) {
        return Err(Error::Invalid(
            "workspace variables cannot store raw secrets; use env_refs / auth_env_var instead"
                .into(),
        ));
    }
    Ok(())
}

fn validate_draft(id: &str, key: &str, value: &str, description: &str) -> Result<()> {
    if !valid_id(id) {
        return Err(Error::Invalid("invalid variable id".into()));
    }
    if !valid_variable_key(key) {
        return Err(Error::Invalid(
            "variable keys must be 1 to 64 letters, digits, or underscores".into(),
        ));
    }
    if value.len() > MAX_VALUE || contains_secret_material(value) {
        return Err(Error::Invalid(
            "variable value is too large or contains secret material".into(),
        ));
    }
    if !description.is_empty()
        && (!valid_text(description, MAX_DESCRIPTION, true) || looks_like_secret_value(description))
    {
        return Err(Error::Invalid("invalid variable description".into()));
    }
    reject_secret_binding(key, value)?;
    Ok(())
}

fn row_variable(row: &Row<'_>) -> rusqlite::Result<WorkspaceVariable> {
    Ok(WorkspaceVariable {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        key: row.get(2)?,
        value: row.get(3)?,
        description: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

/// One step into a value: a field of an object, or an item of a list by its
/// position counted from 0 (`input.items.0.name`).
fn step<'a>(current: &'a Value, part: &str) -> Option<&'a Value> {
    match current {
        Value::Object(fields) => fields.get(part),
        Value::Array(items) if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => {
            items.get(part.parse::<usize>().ok()?)
        }
        _ => None,
    }
}

fn payload_lookup<'a>(input: &'a Payload, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut current = input.get(first)?;
    for part in parts {
        current = step(current, part)?;
    }
    Some(current)
}

fn stringify(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

pub fn interpolate(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<String> {
    interpolate_with(template, vars, input, |_| None)
}

/// Renders a template in which the caller answers some tokens itself: `own`
/// gets each token first, and what it returns goes into the text as it is.
/// One pass: text that came out of a token is never read as a template again,
/// so data cannot ask for a variable or a field by containing `{{...}}`.
pub fn interpolate_with(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
    own: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    if template.len() > MAX_TEMPLATE {
        return Err(Error::Invalid("template exceeds 16 KiB".into()));
    }
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let raw = after[..end].trim();
            match own(raw) {
                Some(text) => output.push_str(&text),
                None => output.push_str(&resolve_token(raw, vars, input)),
            }
            rest = &after[end + 2..];
        } else {
            output.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    output.push_str(rest);
    if output.len() > MAX_TEMPLATE {
        return Err(Error::Invalid("interpolated text exceeds 16 KiB".into()));
    }
    Ok(output)
}

/// The moment a token reads the clock: `$now` (ISO 8601) and `$today`, on
/// the clock of the workflow's time zone where it has one and in UTC
/// otherwise.
fn clock(raw: &str, vars: &BTreeMap<String, String>) -> Option<String> {
    let now = || match crate::workflow_zone::zone_in(vars) {
        Some(zone) => datetime::now().in_zone(&zone),
        None => datetime::now(),
    };
    match raw {
        "$now" => Some(datetime::to_iso(now())),
        "$today" => Some(datetime::format(now(), "yyyy-MM-dd")),
        _ => None,
    }
}

/// A variable by the key a token gives. Only a variable's key is looked up:
/// what else travels with the variables is not one of them.
fn variable<'a>(vars: &'a BTreeMap<String, String>, key: &str) -> Option<&'a String> {
    vars.get(key).filter(|_| valid_variable_key(key))
}

/// Whether the start of a token with functions names a value at all: a path
/// of names, not free text.
fn names_a_value(head: &str) -> bool {
    !head.is_empty()
        && head.len() <= 256
        && head.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'$'))
        })
}

/// The value a token with functions starts from; a missing one is `null`, so
/// that `default` can stand in for it.
fn head_value(head: &str, vars: &BTreeMap<String, String>, input: &Payload) -> Value {
    if let Some(now) = clock(head, vars) {
        return Value::String(now);
    }
    let text =
        |value: Option<&String>| value.map_or(Value::Null, |text| Value::String(text.clone()));
    let found = |value: Option<&Value>| value.cloned().unwrap_or(Value::Null);
    if let Some(key) = head.strip_prefix("vars.") {
        return text(variable(vars, key));
    }
    if let Some(path) = head.strip_prefix("input.") {
        return found(payload_lookup(input, path));
    }
    if let Some(path) = head.strip_prefix("trigger.") {
        return found(
            payload_lookup(input, &format!("trigger.{path}"))
                .or_else(|| payload_lookup(input, path))
                .or_else(|| {
                    path.strip_prefix("body.")
                        .and_then(|body| payload_lookup(input, body).or_else(|| input.get(body)))
                }),
        );
    }
    if let Some(path) = head.strip_prefix("$node.") {
        return found(lookup_node_token(input, path));
    }
    if valid_variable_key(head) {
        return match vars.get(head) {
            Some(value) => Value::String(value.clone()),
            None => found(input.get(head)),
        };
    }
    found(payload_lookup(input, head).or_else(|| lookup_node_token(input, head)))
}

/// A token with functions (`input.name | trim | upper`): the text it becomes,
/// or `None` when it cannot be worked out and stays in the text as written.
fn with_functions(raw: &str, vars: &BTreeMap<String, String>, input: &Payload) -> Option<String> {
    let (head, calls) = expression_filters::split(raw)?.ok()?;
    if contains_secret_material(raw)
        || !names_a_value(head)
        || head
            .strip_prefix("vars.")
            .is_some_and(looks_like_secret_key)
    {
        return None;
    }
    Some(
        match expression_filters::apply_with(head_value(head, vars, input), &calls, |path| {
            payload_lookup(input, path).cloned()
        })? {
            Value::Null => String::new(),
            value => stringify(&value),
        },
    )
}

pub fn resolve_token(raw: &str, vars: &BTreeMap<String, String>, input: &Payload) -> String {
    if expression_filters::split(raw).is_some() {
        if contains_secret_material(raw) {
            return "***".into();
        }
        return with_functions(raw, vars, input).unwrap_or_else(|| format!("{{{{{raw}}}}}"));
    }
    if let Some(now) = clock(raw, vars) {
        return now;
    }
    if let Some(key) = raw.strip_prefix("vars.") {
        return variable(vars, key).cloned().unwrap_or_default();
    }
    if let Some(path) = raw.strip_prefix("input.") {
        return payload_lookup(input, path)
            .map(stringify)
            .unwrap_or_default();
    }
    if let Some(path) = raw.strip_prefix("trigger.") {
        return payload_lookup(input, &format!("trigger.{path}"))
            .or_else(|| payload_lookup(input, path))
            .or_else(|| {
                path.strip_prefix("body.")
                    .and_then(|body| payload_lookup(input, body).or_else(|| input.get(body)))
            })
            .map(stringify)
            .unwrap_or_default();
    }
    if let Some(path) = raw.strip_prefix("$node.") {
        return lookup_node_token(input, path)
            .map(stringify)
            .unwrap_or_else(|| format!("{{{{{raw}}}}}"));
    }
    if valid_variable_key(raw) {
        return vars
            .get(raw)
            .cloned()
            .or_else(|| input.get(raw).map(stringify))
            .unwrap_or_default();
    }
    if raw.contains('.')
        && let Some(value) = payload_lookup(input, raw).or_else(|| lookup_node_token(input, raw))
    {
        return stringify(value);
    }
    format!("{{{{{raw}}}}}")
}

fn lookup_node_token<'a>(input: &'a Payload, path: &str) -> Option<&'a Value> {
    if let Some(nodes) = input.get("$node").and_then(Value::as_object) {
        // Once a real node scope is present, an absent node/field cannot
        // be supplied by a same-named field in the incoming payload.
        return lookup_object_path(nodes, path);
    }
    // Standalone callers without a node scope retain their historical lookup.
    payload_lookup(input, path)
}

fn lookup_object_path<'a>(map: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let first = parts.next()?;
    let mut current = map.get(first)?;
    for part in parts {
        current = step(current, part)?;
    }
    Some(current)
}

pub fn token_is_resolved(raw: &str, vars: &BTreeMap<String, String>, input: &Payload) -> bool {
    if expression_filters::split(raw).is_some() {
        return with_functions(raw, vars, input).is_some();
    }
    if clock(raw, vars).is_some() {
        return true;
    }
    if let Some(key) = raw.strip_prefix("vars.") {
        return variable(vars, key).is_some();
    }
    if let Some(path) = raw.strip_prefix("input.") {
        return payload_lookup(input, path).is_some();
    }
    if let Some(path) = raw.strip_prefix("trigger.") {
        return payload_lookup(input, &format!("trigger.{path}"))
            .or_else(|| payload_lookup(input, path))
            .is_some();
    }
    if let Some(path) = raw.strip_prefix("$node.") {
        return lookup_node_token(input, path).is_some();
    }
    if valid_variable_key(raw) {
        return vars.contains_key(raw) || input.contains_key(raw);
    }
    raw.contains('.')
        && (payload_lookup(input, raw).is_some() || lookup_node_token(input, raw).is_some())
}

/// New revisions must not store an expression containing credential-shaped
/// literal text. This is the same conservative shape fence used by the
/// renderer, not a generic ban on all text that discusses authorization.
fn value_has_secret_expression(value: &Value) -> bool {
    fn text_has_secret_expression(text: &str) -> bool {
        contains_secret_material(text)
            && collect_tokens(text).iter().any(|token| {
                contains_secret_material(token) && expression_filters::split(token).is_some()
            })
    }
    match value {
        Value::String(text) => text_has_secret_expression(text),
        Value::Array(items) => items.iter().any(value_has_secret_expression),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            text_has_secret_expression(key) || value_has_secret_expression(value)
        }),
        _ => false,
    }
}

/// A narrow admission fence for a long, token-shaped provider key.
/// Short examples, ordinary words and text about authorization are not keys.
/// This is deliberately not a general-purpose detector for arbitrary input.
pub(crate) fn has_long_provider_key(text: &str) -> bool {
    const MIN_BODY_ALPHANUMERIC: usize = 20;
    let bytes = text.as_bytes();
    text.match_indices("sk-").any(|(at, prefix)| {
        if at
            .checked_sub(1)
            .and_then(|previous| bytes.get(previous))
            .is_some_and(u8::is_ascii_alphanumeric)
        {
            return false;
        }
        bytes[at + prefix.len()..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'-' || **byte == b'_')
            .filter(|byte| byte.is_ascii_alphanumeric())
            .take(MIN_BODY_ALPHANUMERIC)
            .count()
            == MIN_BODY_ALPHANUMERIC
    })
}

fn value_has_long_provider_key(value: &Value) -> bool {
    match value {
        Value::String(text) => has_long_provider_key(text),
        Value::Array(items) => items.iter().any(value_has_long_provider_key),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| has_long_provider_key(key) || value_has_long_provider_key(value)),
        _ => false,
    }
}

/// Reject long provider-key-shaped literals before a run is admitted.
pub(crate) fn validate_run_literals(request: &crate::model::StartRun) -> Result<()> {
    if request
        .input
        .iter()
        .any(|(key, value)| has_long_provider_key(key) || value_has_long_provider_key(value))
        || request
            .idempotency_key
            .as_deref()
            .is_some_and(has_long_provider_key)
    {
        return Err(Error::Invalid(
            "run input or idempotency key cannot contain credential-shaped provider keys".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_workflow_expression_literals(
    workflow: &crate::model::Workflow,
) -> Result<()> {
    let document = serde_json::to_value(workflow)
        .map_err(|_| Error::Storage("workflow document could not be inspected".into()))?;
    if value_has_secret_expression(&document) {
        return Err(Error::Invalid(
            "workflow expressions cannot contain credential-shaped literal text; use an approved credential binding".into(),
        ));
    }
    if value_has_long_provider_key(&document) {
        return Err(Error::Invalid(
            "workflow documents cannot contain credential-shaped provider keys; use an approved credential binding".into(),
        ));
    }
    Ok(())
}

pub fn collect_tokens(template: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let raw = after[..end].trim();
            if !raw.is_empty() && !tokens.iter().any(|item| item == raw) {
                tokens.push(raw.to_owned());
            }
            rest = &after[end + 2..];
        } else {
            break;
        }
    }
    tokens
}

pub fn interpolate_value(
    value: &Value,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<Value> {
    match value {
        Value::String(text) => Ok(Value::String(interpolate(text, vars, input)?)),
        Value::Array(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| interpolate_value(item, vars, input))
                .collect::<Result<Vec<_>>>()?,
        )),
        Value::Object(map) => {
            let mut next = Map::new();
            for (key, item) in map {
                next.insert(key.clone(), interpolate_value(item, vars, input)?);
            }
            Ok(Value::Object(next))
        }
        other => Ok(other.clone()),
    }
}

impl SqliteStore {
    pub fn list_workspace_variables(&self, workspace_id: &str) -> Result<Vec<WorkspaceVariable>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut statement = self
            .connection
            .prepare(&format!("{SELECT} WHERE workspace_id=?1 ORDER BY key, id"))?;
        let rows = statement.query_map([&workspace_id], row_variable)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn workspace_variable(&self, id: &str, workspace_id: &str) -> Result<WorkspaceVariable> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid variable id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                row_variable,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn public_workspace_variables(
        &self,
        workspace_id: &str,
    ) -> Result<Vec<WorkspaceVariableView>> {
        let rows = self.list_workspace_variables(workspace_id)?;
        let known = known_sensitive_values(&rows);
        Ok(rows
            .iter()
            .filter(|row| safe_variable_identity(row, &known))
            .cloned()
            .map(|row| public_variable(row, &known))
            .collect())
    }

    pub fn public_workspace_variable(
        &self,
        id: &str,
        workspace_id: &str,
    ) -> Result<WorkspaceVariableView> {
        let variable = self.workspace_variable(id, workspace_id)?;
        let rows = self.list_workspace_variables(workspace_id)?;
        let known = known_sensitive_values(&rows);
        if !safe_variable_identity(&variable, &known) {
            return Err(Error::Invalid(
                "variable identity cannot be displayed".into(),
            ));
        }
        Ok(public_variable(variable, &known))
    }

    fn reject_known_variable_values(&self, workspace_id: &str, fields: &[&str]) -> Result<()> {
        let rows = self.list_workspace_variables(workspace_id)?;
        let known = known_sensitive_values(&rows);
        if fields
            .iter()
            .any(|field| contains_known_value(field, &known) || contains_secret_material(field))
        {
            return Err(Error::Invalid(
                "variable cannot contain known sensitive material".into(),
            ));
        }
        Ok(())
    }

    pub fn variable_map(&self, workspace_id: &str) -> Result<BTreeMap<String, String>> {
        Ok(self
            .list_workspace_variables(workspace_id)?
            .into_iter()
            .map(|item| (item.key, item.value))
            .collect())
    }

    /// The variables of a workflow's workspace and, with them, the workflow's
    /// time zone (`crate::workflow_zone`). Inside a step of a run of this
    /// workflow the zone is the one of the revision the run was started
    /// with, as `vars_for_run` gives it: the step in progress is the one the
    /// store was handed with `set_step_spend`, which every step run by a
    /// worker of this program is. With no step in progress, or for another
    /// workflow than the step's (a child workflow, which is read at its
    /// newest revision), it is the zone of the newest revision.
    pub fn vars_for_workflow(&self, workflow_id: &str) -> Result<BTreeMap<String, String>> {
        let workspace_id = self.workspace_for_workflow(workflow_id)?;
        let mut vars = self.variable_map(&workspace_id)?;
        let in_step = match &self.step_spend {
            Some(spend) => crate::workflow_zone::of_run(&self.connection, spend.run_id)?,
            None => None,
        };
        let zone = match in_step {
            Some((owner, zone)) if owner == workflow_id => zone,
            _ => crate::workflow_zone::newest(&self.connection, workflow_id)?,
        };
        crate::workflow_zone::carry(&mut vars, zone)?;
        Ok(vars)
    }

    /// The variables a step of this run reads and, with them, the time zone
    /// of the revision the run was started with. A revision saved after the
    /// run began does not change what this gives.
    pub fn vars_for_run(&self, run_id: i64) -> Result<BTreeMap<String, String>> {
        let (workflow_id, zone) =
            crate::workflow_zone::of_run(&self.connection, run_id)?.ok_or(Error::NotFound)?;
        let workspace_id = self.workspace_for_workflow(&workflow_id)?;
        let mut vars = self.variable_map(&workspace_id)?;
        crate::workflow_zone::carry(&mut vars, zone)?;
        Ok(vars)
    }

    pub fn interpolate_workflow_text(
        &self,
        workflow_id: &str,
        text: &str,
        input: &Payload,
    ) -> Result<String> {
        let vars = self.vars_for_workflow(workflow_id)?;
        let scoped = self.scoped_input_for_workflow(workflow_id, input);
        interpolate(text, &vars, &scoped)
    }

    /// Render a running node's text without the editor's historical fallback.
    pub fn interpolate_run_text(&self, run_id: i64, text: &str, input: &Payload) -> Result<String> {
        let view = crate::ports::ExecutionQueue::run(self, run_id)?;
        let vars = self.vars_for_workflow(&view.workflow_id)?;
        let scoped = self.scoped_input_for_run(run_id, input);
        interpolate(text, &vars, &scoped)
    }

    pub fn create_workspace_variable(
        &mut self,
        draft: VariableDraft,
        now: i64,
    ) -> Result<WorkspaceVariable> {
        let workspace_id = resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        validate_draft(&draft.id, &draft.key, &draft.value, &draft.description)?;
        self.reject_known_variable_values(
            &workspace_id,
            &[
                &workspace_id,
                &draft.id,
                &draft.key,
                &draft.value,
                &draft.description,
            ],
        )?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workspace_variables WHERE workspace_id=?1",
            [&workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_VARIABLES {
            return Err(Error::Capacity);
        }
        let tx = self.write()?;
        let inserted = tx.execute(
            "INSERT INTO workspace_variables(id,workspace_id,key,value,description,created_at,updated_at)
             VALUES(?1,?2,?3,?4,?5,?6,?6)",
            params![
                draft.id,
                workspace_id,
                draft.key,
                draft.value,
                draft.description,
                now
            ],
        );
        match inserted {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                return Err(Error::Conflict(
                    "variable id or key already exists in this workspace".into(),
                ));
            }
            Err(error) => return Err(error.into()),
        }
        tx.commit()?;
        let variable = self.workspace_variable(&draft.id, &workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &variable.workspace_id,
                entity_type: "variable",
                entity_id: &variable.id,
                entity_name: &variable.key,
                action: "create",
                summary: "Created workspace variable",
                metadata: serde_json::json!({ "key": variable.key }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(variable)
    }

    pub fn update_workspace_variable(
        &mut self,
        id: &str,
        update: VariableUpdate,
        now: i64,
    ) -> Result<WorkspaceVariable> {
        let workspace_id = resolve_workspace_id(update.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        validate_draft(id, &update.key, &update.value, &update.description)?;
        self.reject_known_variable_values(
            &workspace_id,
            &[
                &workspace_id,
                id,
                &update.key,
                &update.value,
                &update.description,
            ],
        )?;
        let current = self.workspace_variable(id, &workspace_id)?;
        let tx = self.write()?;
        let updated = tx.execute(
            "UPDATE workspace_variables SET key=?3,value=?4,description=?5,updated_at=?6
             WHERE id=?1 AND workspace_id=?2",
            params![
                id,
                workspace_id,
                update.key,
                update.value,
                update.description,
                now.max(current.created_at)
            ],
        );
        match updated {
            Ok(0) => return Err(Error::NotFound),
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                return Err(Error::Conflict(
                    "variable key already exists in this workspace".into(),
                ));
            }
            Err(error) => return Err(error.into()),
        }
        tx.commit()?;
        let variable = self.workspace_variable(id, &workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &variable.workspace_id,
                entity_type: "variable",
                entity_id: &variable.id,
                entity_name: &variable.key,
                action: "update",
                summary: "Updated workspace variable",
                metadata: serde_json::json!({ "key": variable.key }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(variable)
    }

    pub fn delete_workspace_variable(&mut self, id: &str, workspace_id: &str) -> Result<()> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        let variable = self.workspace_variable(id, &workspace_id)?;
        let rows = self.list_workspace_variables(&workspace_id)?;
        let known = known_sensitive_values(&rows);
        let audit_id = if contains_secret_material(&variable.id)
            || contains_known_value(&variable.id, &known)
        {
            "redacted-variable"
        } else {
            &variable.id
        };
        let audit_key = public_variable(variable.clone(), &known).variable.key;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM workspace_variables WHERE id=?1 AND workspace_id=?2",
            params![id, workspace_id],
        )?;
        tx.commit()?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &variable.workspace_id,
                entity_type: "variable",
                entity_id: audit_id,
                entity_name: &audit_key,
                action: "delete",
                summary: "Deleted workspace variable",
                metadata: serde_json::json!({ "key": audit_key }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(())
    }

    pub fn env_status(&self, workspace_id: &str) -> Result<Vec<EnvStatusItem>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workspace(&workspace_id)?;
        let mut usage: BTreeMap<String, Vec<EnvUsage>> = BTreeMap::new();
        for provider in self.list_model_providers()? {
            if let Some(name) = provider.api_key_env.filter(|name| valid_env_name(name)) {
                usage.entry(name).or_default().push(EnvUsage {
                    kind: "provider".into(),
                    id: provider.id,
                    workflow_id: None,
                    node_id: None,
                });
            }
        }
        for connector in
            self.list_mcp_connectors(&crate::mcp_connectors::ConnectorQuery::default())?
        {
            if let Some(name) = connector.api_key_env.filter(|name| valid_env_name(name)) {
                usage.entry(name).or_default().push(EnvUsage {
                    kind: "mcp_connector".into(),
                    id: connector.id,
                    workflow_id: None,
                    node_id: None,
                });
            }
        }
        for summary in self.workflows_in_workspace(&workspace_id)? {
            let revision = crate::ports::WorkflowStore::revision(self, &summary.id, None)?;
            for node in revision.workflow.nodes {
                if let Some(name) = node
                    .http
                    .as_ref()
                    .and_then(|binding| binding.auth_env_var.clone())
                    .filter(|name| valid_env_name(name))
                {
                    usage.entry(name).or_default().push(EnvUsage {
                        kind: "http_node".into(),
                        id: format!("{}:{}", summary.id, node.id),
                        workflow_id: Some(summary.id.clone()),
                        node_id: Some(node.id),
                    });
                }
            }
        }
        let mut items = Vec::new();
        for (name, used_by) in usage {
            items.push(EnvStatusItem {
                is_set: secret_configured(Some(&name)),
                name,
                used_by,
            });
        }
        Ok(items)
    }
}

pub fn referenced_env_names(workflow: &crate::model::Workflow) -> BTreeSet<String> {
    workflow
        .nodes
        .iter()
        .filter_map(|node| node.http.as_ref()?.auth_env_var.clone())
        .collect()
}

/// The variables a step of a run reads and, with them, the time zone of the
/// revision the run was started with (`crate::workflow_zone::of_run`): the
/// same as `vars_for_run` gives, so two steps of one run never read two
/// clocks, whatever was saved between them.
pub fn vars_for_run_tx(tx: &Transaction<'_>, run: i64) -> Result<BTreeMap<String, String>> {
    let workspace_id: String = tx.query_row(
        "SELECT COALESCE(w.workspace_id, 'default')
         FROM runs r JOIN workflows w ON w.id=r.workflow_id
         WHERE r.id=?1",
        [run],
        |row| row.get(0),
    )?;
    let mut statement =
        tx.prepare("SELECT key, value FROM workspace_variables WHERE workspace_id=?1")?;
    let rows = statement.query_map([&workspace_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut vars = rows.collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let zone = crate::workflow_zone::of_run(tx, run)?.and_then(|(_, zone)| zone);
    crate::workflow_zone::carry(&mut vars, zone)?;
    Ok(vars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_shaped_expression_literals_are_refused_in_nested_document_values() {
        let secret = format!("{}{}", "sk-", "example".repeat(4));
        let template = format!("{{{{input.x | default: '{secret}'}}}}");
        assert!(value_has_secret_expression(&serde_json::json!({
            "nodes": [{"template": template}]
        })));
        assert!(!value_has_secret_expression(&serde_json::json!({
            "template": "{{input.x | default: 'task-1'}}",
            "description": "Authorization: documented separately"
        })));
    }

    #[test]
    fn revision_provider_key_fence_is_narrow_and_recursive() {
        let fixture = format!("{}{}", "sk-", "a7B2".repeat(5));
        assert!(has_long_provider_key(&fixture));
        assert!(has_long_provider_key(&format!("key: {fixture}")));
        assert!(value_has_long_provider_key(&serde_json::json!({
            "nodes": [{"fields": {"nested": [{(fixture.clone()): "value"}]}}]
        })));
        assert!(value_has_long_provider_key(&serde_json::json!({
            "nodes": [{"model": {"prompt": format!("literal {fixture}")}}]
        })));
        for plain in [
            "short sk-example",
            "a risk-free task-management note",
            "Authorization: Bearer $TOKEN",
            "sk-",
            "sk-____________________",
        ] {
            assert!(!has_long_provider_key(plain));
        }
        assert!(!has_long_provider_key(&format!("prefix{fixture}")));
    }

    use serde_json::json;

    #[test]
    fn interpolates_vars_and_input_paths() {
        let mut vars = BTreeMap::new();
        vars.insert("API_BASE".into(), "https://example.test".into());
        let input = json!({"user":{"id":"42"},"q":"hello"})
            .as_object()
            .unwrap()
            .clone();
        let rendered = interpolate(
            "{{vars.API_BASE}}/users/{{input.user.id}}?q={{input.q}}",
            &vars,
            &input,
        )
        .unwrap();
        assert_eq!(rendered, "https://example.test/users/42?q=hello");
        let mut scoped = input.clone();
        scoped.insert("$node".into(), json!({"start":{"prompt":"Hello mapper"}}));
        scoped.insert("start".into(), json!({"prompt":"Hello mapper"}));
        let mapped = interpolate(
            "{{start.prompt}} / {{$node.start.prompt}} / {{trigger.prompt}}",
            &vars,
            &scoped,
        )
        .unwrap();
        assert_eq!(mapped, "Hello mapper / Hello mapper / ");
    }

    #[test]
    fn scoped_node_tokens_do_not_fall_back_to_payload_fields() {
        let mut input = json!({
            "prior": {"marker": "payload"},
            "later": {"marker": "spoof"},
            "$node": {"prior": {"marker": "actual"}}
        })
        .as_object()
        .unwrap()
        .clone();
        let vars = BTreeMap::new();
        assert_eq!(
            interpolate("{{$node.prior.marker}}", &vars, &input).unwrap(),
            "actual"
        );
        assert_eq!(
            interpolate("{{$node.later.marker}}", &vars, &input).unwrap(),
            "{{$node.later.marker}}"
        );
        assert_eq!(
            interpolate("{{$node.later.marker | default: 'absent'}}", &vars, &input).unwrap(),
            "absent"
        );
        assert!(!token_is_resolved("$node.later.marker", &vars, &input));
        assert_eq!(
            interpolate("{{input.later.marker}}", &vars, &input).unwrap(),
            "spoof"
        );
        input.remove("$node");
        assert_eq!(
            interpolate("{{$node.later.marker}}", &vars, &input).unwrap(),
            "spoof"
        );
    }

    #[test]
    fn tokens_take_functions_list_positions_and_the_clock() {
        let mut vars = BTreeMap::new();
        vars.insert("REGION".into(), "eu-west".into());
        vars.insert("SESSION_TOKEN".into(), "plain".into());
        let key = format!("sk-{}", "aB3d".repeat(8));
        let input = json!({
            "customer": {"name": "  ana souza ", "email": ""},
            "items": [{"sku": "a", "price": 5}, {"sku": "b", "price": 20.5}],
            "total": 25.5,
            "created": "2026-03-09T14:05:00Z",
            "key": key,
            "$node": {"fetch": {"rows": [1, 2, 3]}},
        })
        .as_object()
        .unwrap()
        .clone();
        let render = |template: &str| interpolate(template, &vars, &input).unwrap();
        assert_eq!(
            render("{{input.customer.name | trim | capitalize}}"),
            "Ana souza"
        );
        assert_eq!(
            render("{{ input.customer.email | default: \"none\" }}"),
            "none"
        );
        assert_eq!(
            render("{{input.customer.phone | default: \"none\"}}"),
            "none"
        );
        assert_eq!(
            render(
                "{{input.items | length}} items, {{input.items | pluck: \"sku\" | join: \"+\"}}"
            ),
            "2 items, a+b"
        );
        assert_eq!(render("{{input.total | times: 1.2 | round: 2}}"), "30.6");
        assert_eq!(
            render("{{input.created | date: \"dd/MM/yyyy\"}}"),
            "09/03/2026"
        );
        assert_eq!(
            render("{{vars.REGION | upper}} {{REGION | upper}} {{total | plus: 1}}"),
            "EU-WEST EU-WEST 26.5"
        );
        assert_eq!(
            render("{{$node.fetch.rows | sum}} {{fetch.rows | last}}"),
            "6 3"
        );
        assert_eq!(
            render("{{input.items | first}}"),
            "{\"price\":5,\"sku\":\"a\"}"
        );
        assert_eq!(
            render("{{input.none | first}}{{input.items | slice: 5 | first}}"),
            "{{input.none | first}}"
        );
        // A position in a list, counted from 0.
        assert_eq!(
            render(
                "{{input.items.1.sku}}/{{input.items.0.price}}/{{input.items.2.sku}}/{{input.items.-1.sku}}"
            ),
            "b/5//"
        );
        assert_eq!(render("{{$node.fetch.rows.2}}"), "3");
        // What cannot be worked out stays as written.
        for kept in [
            "{{input.customer.name | shout}}",
            "{{input.customer | upper}}",
            "{{input.total | divided_by: 0}}",
            "{{input.customer.name | upper: 1}}",
            "{{input.customer.name | replace: \"a\"}}",
            "{{input.customer.name |}}",
            "{{| upper}}",
            "{{some text | upper}}",
            "{{\"text\" | upper}}",
            "{{input..name | upper}}",
            "{{input.key | slice: 3}}",
            "{{input.key | upper}}",
            "{{vars.SESSION_TOKEN | upper}}",
        ] {
            assert_eq!(render(kept), kept);
            let token = kept.trim_start_matches("{{").trim_end_matches("}}").trim();
            assert!(!token_is_resolved(token, &vars, &input), "{kept}");
        }
        for token in [
            "input.customer.phone | default: 1",
            "input.items | length",
            "$now",
            "$today | date: \"yyyy\"",
        ] {
            assert!(token_is_resolved(token, &vars, &input), "{token}");
        }
        // The clock: an instant in UTC, and the day.
        let now = render("{{$now}}");
        assert!(
            matches!(now.len(), 20 | 24) && now.ends_with('Z') && now.as_bytes()[10] == b'T',
            "{now}"
        );
        let today = render("{{$today}}");
        assert_eq!(today, now[..10]);
        assert_eq!(render("{{$now | date: \"yyyy-MM-dd\"}}"), today);
        assert_eq!(
            render("{{$today | date_add: 1, \"day\" | date: \"yyyy\" | length}}"),
            "4"
        );
        assert_eq!(
            collect_tokens("{{ input.a | default: \"x\" }} {{$now}}"),
            vec!["input.a | default: \"x\"", "$now"]
        );
    }

    #[test]
    fn run_admission_refuses_long_provider_keys_in_nested_data_and_ids() {
        let key = format!("sk-{}", "p6Q7".repeat(6));
        let mut request = crate::model::StartRun {
            workflow_id: "example".into(),
            revision: None,
            input: Default::default(),
            idempotency_key: None,
            stop_after: None,
        };
        for value in [
            serde_json::json!([{"nested": format!("literal {key}")}]),
            serde_json::json!({(key.clone()): "value"}),
        ] {
            request.input.insert("data".into(), value);
            let error = validate_run_literals(&request).unwrap_err().to_string();
            assert!(!error.contains(&key));
        }
        request.input.insert(
            "data".into(),
            serde_json::json!({"note": "Authorization: Bearer $TOKEN", "example": "sk-example"}),
        );
        assert!(validate_run_literals(&request).is_ok());
        request.idempotency_key = Some(key);
        assert!(validate_run_literals(&request).is_err());
    }

    #[test]
    fn public_variables_mask_legacy_values_without_changing_internal_bindings() {
        let db = SqliteStore::open(":memory:").unwrap();
        db.connection
            .execute_batch(
                "INSERT INTO workspace_variables VALUES
                ('old','default','LEGACY_SECRET','buried-value','legacy',1,1),
                ('copy','default','OTHER','prefix buried-value','copy',1,1),
                ('safe','default','NORMAL','Alice','ordinary',1,1);",
            )
            .unwrap();
        let rows = db.public_workspace_variables("default").unwrap();
        assert_eq!(rows.len(), 3);
        let encoded = serde_json::to_string(&rows).unwrap();
        assert!(!encoded.contains("buried-value"));
        let safe = db.public_workspace_variable("safe", "default").unwrap();
        assert_eq!(safe.variable.value, "Alice");
        assert!(!safe.redacted);
        let legacy = db.public_workspace_variable("old", "default").unwrap();
        assert_eq!(legacy.variable.value, "***");
        assert!(legacy.redacted);
        assert_eq!(
            db.variable_map("default").unwrap()["LEGACY_SECRET"],
            "buried-value"
        );
    }

    #[test]
    fn export_refuses_selected_legacy_rows_and_known_copies() {
        let db = SqliteStore::open(":memory:").unwrap();
        db.connection
            .execute_batch(
                "INSERT INTO workspace_variables VALUES
                ('old','default','LEGACY_SECRET','buried-value','legacy',1,1),
                ('copy','default','OTHER','prefix buried-value','copy',1,1),
                ('safe','default','NORMAL','Alice','ordinary',1,1);",
            )
            .unwrap();
        let rows = db.list_workspace_variables("default").unwrap();
        assert!(require_exportable_variable_rows(&rows, |row| row.id == "safe").is_ok());
        for id in ["old", "copy"] {
            let error = require_exportable_variable_rows(&rows, |row| row.id == id).unwrap_err();
            assert!(!error.to_string().contains("buried-value"));
        }
        for exported in [
            serde_json::json!({"items": [{"value": "prefix buried-value"}]}),
            serde_json::json!({"items": [{"prefix buried-value": "ordinary"}]}),
        ] {
            let error = assert_known_variable_export_hygiene(&rows, &exported).unwrap_err();
            assert!(!error.to_string().contains("buried-value"));
        }
        assert!(
            assert_known_variable_export_hygiene(&rows, &serde_json::json!({"value": "Alice"}))
                .is_ok()
        );
    }

    #[test]
    fn rejects_secret_looking_variable_values() {
        assert!(looks_like_secret_value("sk-live-secret-token"));
        assert!(looks_like_secret_key("OPENAI_API_KEY"));
        assert!(!looks_like_secret_value("https://example.test"));
    }
}
