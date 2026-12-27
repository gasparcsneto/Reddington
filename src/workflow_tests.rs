//! Workspace workflow test cases, assertion scoring, and persisted regression runs.
use crate::model::{Error, Payload, Result, RunView, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::ports::WorkflowStore;
use crate::sqlite::{SqliteStore, decode, encode};
use crate::studio_workspaces::resolve_workspace_id;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_NAME: usize = 120;
const MAX_DESCRIPTION: usize = 512;
const MAX_ASSERTIONS: usize = 16;
const MAX_ASSERT_TEXT: usize = 512;
const MAX_LIST: usize = 100;
const MAX_TESTS: i64 = 64;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowAssertion {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowTestCase {
    pub id: String,
    pub workspace_id: String,
    pub workflow_id: String,
    pub name: String,
    pub description: String,
    pub input_payload: Payload,
    pub assertions: Vec<WorkflowAssertion>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowTestDraft {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub input_payload: Option<Payload>,
    #[serde(default)]
    pub input_payload_json: Option<Value>,
    #[serde(default)]
    pub assertions: Vec<WorkflowAssertion>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowTestUpdate {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub input_payload: Option<Payload>,
    #[serde(default)]
    pub input_payload_json: Option<Value>,
    #[serde(default)]
    pub assertions: Option<Vec<WorkflowAssertion>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkflowTestRunRequest {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub test_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AssertionOutcome {
    #[serde(rename = "type")]
    pub kind: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowTestCaseResult {
    pub test_id: String,
    pub name: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<i64>,
    pub latency_ms: i64,
    pub assertions: Vec<AssertionOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowTestRun {
    pub id: String,
    pub workspace_id: String,
    pub workflow_id: String,
    pub total: i64,
    pub passed: i64,
    pub failed: i64,
    pub duration_ms: i64,
    pub results: Vec<WorkflowTestCaseResult>,
    pub created_at: i64,
    /// The workflow revision every case of this run ran. Absent on runs
    /// recorded before revisions were tracked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkflowTestList {
    pub tests: Vec<WorkflowTestCase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_run: Option<WorkflowTestRun>,
}

fn new_id(tx: &Transaction<'_>, prefix: &str) -> Result<String> {
    let hex: String = tx.query_row("SELECT lower(hex(randomblob(8)))", [], |row| row.get(0))?;
    Ok(format!("{prefix}-{hex}"))
}

fn to_sql(error: Error) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(error))
}

fn reject_secrets(value: &str, label: &str) -> Result<()> {
    if contains_secret_material(value) {
        return Err(Error::Invalid(format!(
            "{label} must not include secret material"
        )));
    }
    Ok(())
}

fn payload_from_draft(payload: Option<Payload>, payload_json: Option<Value>) -> Result<Payload> {
    if let Some(payload) = payload {
        return Ok(payload);
    }
    match payload_json {
        None => Ok(Payload::new()),
        Some(Value::Object(map)) => Ok(map),
        Some(Value::String(text)) => {
            let parsed: Value = serde_json::from_str(&text)
                .map_err(|_| Error::Invalid("input_payload_json must be a JSON object".into()))?;
            match parsed {
                Value::Object(map) => Ok(map),
                _ => Err(Error::Invalid(
                    "input_payload_json must be a JSON object".into(),
                )),
            }
        }
        Some(_) => Err(Error::Invalid(
            "input_payload_json must be a JSON object".into(),
        )),
    }
}

fn validate_assertion(assertion: &WorkflowAssertion) -> Result<()> {
    match assertion.kind.as_str() {
        "status_ok" => Ok(()),
        "contains" | "not_contains" => {
            let value = assertion
                .value
                .as_ref()
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    Error::Invalid(format!("{} assertion requires a string value", assertion.kind))
                })?;
            if !valid_text(value, MAX_ASSERT_TEXT, true) {
                return Err(Error::Invalid("assertion value is empty or too large".into()));
            }
            reject_secrets(value, "assertion value")?;
            Ok(())
        }
        "equals_path" => {
            let target = assertion.target.as_deref().ok_or_else(|| {
                Error::Invalid("equals_path assertion requires a target path".into())
            })?;
            if !valid_text(target, 160, false) {
                return Err(Error::Invalid("equals_path target is invalid".into()));
            }
            if assertion.value.is_none() {
                return Err(Error::Invalid(
                    "equals_path assertion requires a value".into(),
                ));
            }
            Ok(())
        }
        "max_latency_ms" => {
            let limit = assertion
                .value
                .as_ref()
                .and_then(Value::as_i64)
                .or_else(|| {
                    assertion
                        .value
                        .as_ref()
                        .and_then(Value::as_u64)
                        .and_then(|value| i64::try_from(value).ok())
                })
                .ok_or_else(|| {
                    Error::Invalid("max_latency_ms assertion requires an integer value".into())
                })?;
            if !(1..=120_000).contains(&limit) {
                return Err(Error::Invalid(
                    "max_latency_ms must be an integer from 1 to 120000".into(),
                ));
            }
            Ok(())
        }
        _ => Err(Error::Invalid(
            "assertion type must be status_ok, contains, not_contains, equals_path, or max_latency_ms"
                .into(),
        )),
    }
}

fn validate_assertions(assertions: &[WorkflowAssertion]) -> Result<()> {
    if assertions.is_empty() || assertions.len() > MAX_ASSERTIONS {
        return Err(Error::Invalid(
            "test cases require 1 to 16 assertions".into(),
        ));
    }
    for assertion in assertions {
        validate_assertion(assertion)?;
    }
    Ok(())
}

/// What `contains` and `not_contains` search: everything the run produced, in
/// full. The test's own input is left out, or a test would find in the run
/// whatever it had put there itself. This text is only searched, never stored.
fn haystack(view: &RunView) -> String {
    serde_json::to_string(&json!({
        "state": view.state,
        "output": view.output,
    }))
    .unwrap_or_default()
}

fn document(view: &RunView) -> Value {
    json!({
        "state": view.state,
        "input": view.input,
        "output": view.output,
        "id": view.id,
        "workflow_id": view.workflow_id,
    })
}

fn value_at_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = root;
    for part in path.split('.').filter(|part| !part.is_empty()) {
        current = match current {
            Value::Object(map) => map.get(part)?,
            Value::Array(items) => items.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

fn resolve_path<'a>(doc: &'a Value, path: &str) -> Option<&'a Value> {
    if let Some(value) = value_at_path(doc, path) {
        return Some(value);
    }
    if let Some(output) = doc.get("output")
        && let Some(value) = value_at_path(output, path)
    {
        return Some(value);
    }
    None
}

fn values_equal(actual: &Value, expected: &Value) -> bool {
    if actual == expected {
        return true;
    }
    match (actual, expected) {
        (Value::String(left), other) => {
            left == &other.to_string().trim_matches('"').to_owned()
                || serde_json::to_string(other).ok().as_deref() == Some(left.as_str())
        }
        (other, Value::String(right)) => {
            other.to_string().trim_matches('"') == right
                || serde_json::from_str::<Value>(right).ok().as_ref() == Some(other)
        }
        _ => false,
    }
}

pub fn evaluate_assertions(
    assertions: &[WorkflowAssertion],
    view: Option<&RunView>,
    latency_ms: i64,
    run_error: Option<&str>,
) -> Vec<AssertionOutcome> {
    let text = view.map(haystack).unwrap_or_default();
    let doc = view.map(document).unwrap_or(Value::Null);
    assertions
        .iter()
        .map(|assertion| {
            let (passed, detail) = match assertion.kind.as_str() {
                "status_ok" => {
                    let ok = view.is_some_and(|run| run.state == "succeeded");
                    (
                        ok,
                        (!ok).then(|| {
                            run_error
                                .map(ToOwned::to_owned)
                                .or_else(|| view.map(|run| format!("run state is {}", run.state)))
                                .unwrap_or_else(|| "workflow run did not complete".into())
                        }),
                    )
                }
                "contains" => {
                    let needle = assertion
                        .value
                        .as_ref()
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let ok = text.contains(needle);
                    (ok, (!ok).then(|| format!("missing {needle}")))
                }
                "not_contains" => {
                    let needle = assertion
                        .value
                        .as_ref()
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let ok = !text.contains(needle);
                    (ok, (!ok).then(|| format!("found {needle}")))
                }
                "equals_path" => {
                    let path = assertion.target.as_deref().unwrap_or("");
                    match (resolve_path(&doc, path), assertion.value.as_ref()) {
                        (Some(actual), Some(expected)) => {
                            let ok = values_equal(actual, expected);
                            (
                                ok,
                                (!ok).then(|| format!("{path} was {actual}, expected {expected}")),
                            )
                        }
                        _ => (false, Some(format!("path {path} was missing"))),
                    }
                }
                "max_latency_ms" => {
                    let limit = assertion
                        .value
                        .as_ref()
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let ok = latency_ms <= limit;
                    (
                        ok,
                        (!ok).then(|| format!("{latency_ms} ms exceeded {limit} ms")),
                    )
                }
                other => (false, Some(format!("unknown assertion {other}"))),
            };
            AssertionOutcome {
                kind: assertion.kind.clone(),
                passed,
                target: assertion.target.clone(),
                detail,
            }
        })
        .collect()
}

fn read_test(row: &Row<'_>) -> rusqlite::Result<WorkflowTestCase> {
    Ok(WorkflowTestCase {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        workflow_id: row.get(2)?,
        name: row.get(3)?,
        description: row.get(4)?,
        input_payload: decode(&row.get::<_, String>(5)?).map_err(to_sql)?,
        assertions: decode(&row.get::<_, String>(6)?).map_err(to_sql)?,
        created_at: row.get(7)?,
        updated_at: row.get(8)?,
    })
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<WorkflowTestRun> {
    Ok(WorkflowTestRun {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        workflow_id: row.get(2)?,
        total: row.get(3)?,
        passed: row.get(4)?,
        failed: row.get(5)?,
        duration_ms: row.get(6)?,
        results: decode(&row.get::<_, String>(7)?).map_err(to_sql)?,
        created_at: row.get(8)?,
        revision: row.get(9)?,
    })
}

const TEST_SELECT: &str = "SELECT id, workspace_id, workflow_id, name, description, input_payload_json, assertions_json, created_at, updated_at FROM workflow_tests";
const RUN_SELECT: &str = "SELECT id, workspace_id, workflow_id, total, passed, failed, duration_ms, results_json, created_at, revision FROM workflow_test_runs";

impl SqliteStore {
    fn require_workflow(&self, workflow_id: &str) -> Result<()> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        self.revision(workflow_id, None).map(|_| ())
    }

    pub fn list_workflow_tests(
        &self,
        workflow_id: &str,
        workspace_id: &str,
    ) -> Result<WorkflowTestList> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workflow(workflow_id)?;
        let mut statement = self.connection.prepare(&format!(
            "{TEST_SELECT} WHERE workflow_id=?1 AND workspace_id=?2 ORDER BY updated_at DESC, id"
        ))?;
        let tests = statement
            .query_map(params![workflow_id, workspace_id], read_test)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let latest_run = self
            .connection
            .query_row(
                &format!(
                    "{RUN_SELECT} WHERE workflow_id=?1 AND workspace_id=?2 ORDER BY created_at DESC, id DESC LIMIT 1"
                ),
                params![workflow_id, workspace_id],
                read_run,
            )
            .optional()?;
        Ok(WorkflowTestList { tests, latest_run })
    }

    pub fn create_workflow_test(
        &mut self,
        workflow_id: &str,
        draft: WorkflowTestDraft,
        now: i64,
    ) -> Result<WorkflowTestCase> {
        let workspace_id = resolve_workspace_id(draft.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        self.require_workflow(workflow_id)?;
        if !valid_text(&draft.name, MAX_NAME, false) {
            return Err(Error::Invalid("test name is empty or too large".into()));
        }
        reject_secrets(&draft.name, "test name")?;
        let description = draft.description.unwrap_or_default();
        if !description.is_empty() && !valid_text(&description, MAX_DESCRIPTION, true) {
            return Err(Error::Invalid("test description is too large".into()));
        }
        if !description.is_empty() {
            reject_secrets(&description, "test description")?;
        }
        let payload = payload_from_draft(draft.input_payload, draft.input_payload_json)?;
        crate::model::validate_payload(&payload)?;
        let encoded_payload = serde_json::to_string(&payload).unwrap_or_default();
        reject_secrets(&encoded_payload, "input payload")?;
        validate_assertions(&draft.assertions)?;
        let count: i64 = self.connection.query_row(
            "SELECT COUNT(*) FROM workflow_tests WHERE workflow_id=?1 AND workspace_id=?2",
            params![workflow_id, workspace_id],
            |row| row.get(0),
        )?;
        if count >= MAX_TESTS {
            return Err(Error::Capacity);
        }
        let tx = self.write()?;
        let id = match draft.id {
            Some(id) if valid_id(&id) => id,
            Some(_) => return Err(Error::Invalid("invalid test id".into())),
            None => new_id(&tx, "wtest")?,
        };
        tx.execute(
            "INSERT INTO workflow_tests(
                id, workspace_id, workflow_id, name, description, input_payload_json,
                assertions_json, created_at, updated_at
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![
                id,
                workspace_id,
                workflow_id,
                draft.name,
                description,
                encode(&payload)?,
                encode(&draft.assertions)?,
                now
            ],
        )?;
        tx.commit()?;
        let test = self.workflow_test(workflow_id, &id, &workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &test.workspace_id,
                entity_type: "test_suite",
                entity_id: &test.id,
                entity_name: &test.name,
                action: "create",
                summary: "Created workflow test",
                metadata: serde_json::json!({ "workflow_id": test.workflow_id }),
            },
            now,
        );
        Ok(test)
    }

    pub fn workflow_test(
        &self,
        workflow_id: &str,
        test_id: &str,
        workspace_id: &str,
    ) -> Result<WorkflowTestCase> {
        if !valid_id(test_id) {
            return Err(Error::Invalid("invalid test id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{TEST_SELECT} WHERE id=?1 AND workflow_id=?2 AND workspace_id=?3"),
                params![test_id, workflow_id, workspace_id],
                read_test,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn update_workflow_test(
        &mut self,
        workflow_id: &str,
        test_id: &str,
        workspace_id: &str,
        update: WorkflowTestUpdate,
        now: i64,
    ) -> Result<WorkflowTestCase> {
        let current = self.workflow_test(workflow_id, test_id, workspace_id)?;
        let name = update.name.unwrap_or(current.name);
        if !valid_text(&name, MAX_NAME, false) {
            return Err(Error::Invalid("test name is empty or too large".into()));
        }
        reject_secrets(&name, "test name")?;
        let description = update.description.unwrap_or(current.description);
        if !description.is_empty() && !valid_text(&description, MAX_DESCRIPTION, true) {
            return Err(Error::Invalid("test description is too large".into()));
        }
        if !description.is_empty() {
            reject_secrets(&description, "test description")?;
        }
        let payload = if update.input_payload.is_some() || update.input_payload_json.is_some() {
            payload_from_draft(update.input_payload, update.input_payload_json)?
        } else {
            current.input_payload
        };
        crate::model::validate_payload(&payload)?;
        reject_secrets(
            &serde_json::to_string(&payload).unwrap_or_default(),
            "input payload",
        )?;
        let assertions = update.assertions.unwrap_or(current.assertions);
        validate_assertions(&assertions)?;
        let tx = self.write()?;
        tx.execute(
            "UPDATE workflow_tests
             SET name=?1, description=?2, input_payload_json=?3, assertions_json=?4, updated_at=?5
             WHERE id=?6 AND workflow_id=?7 AND workspace_id=?8",
            params![
                name,
                description,
                encode(&payload)?,
                encode(&assertions)?,
                now,
                test_id,
                workflow_id,
                current.workspace_id
            ],
        )?;
        tx.commit()?;
        let test = self.workflow_test(workflow_id, test_id, &current.workspace_id)?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &test.workspace_id,
                entity_type: "test_suite",
                entity_id: &test.id,
                entity_name: &test.name,
                action: "update",
                summary: "Updated workflow test",
                metadata: serde_json::json!({ "workflow_id": test.workflow_id }),
            },
            now,
        );
        Ok(test)
    }

    pub fn delete_workflow_test(
        &mut self,
        workflow_id: &str,
        test_id: &str,
        workspace_id: &str,
    ) -> Result<()> {
        let current = self.workflow_test(workflow_id, test_id, workspace_id)?;
        let tx = self.write()?;
        tx.execute(
            "DELETE FROM workflow_tests WHERE id=?1 AND workflow_id=?2 AND workspace_id=?3",
            params![current.id, workflow_id, current.workspace_id],
        )?;
        tx.commit()?;
        self.try_record_audit(
            crate::studio_audit::AuditDraft {
                workspace_id: &current.workspace_id,
                entity_type: "test_suite",
                entity_id: &current.id,
                entity_name: &current.name,
                action: "delete",
                summary: "Deleted workflow test",
                metadata: serde_json::json!({ "workflow_id": current.workflow_id }),
            },
            crate::studio_audit::now_ms(),
        );
        Ok(())
    }

    pub fn selected_workflow_tests(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        test_ids: &[String],
    ) -> Result<Vec<WorkflowTestCase>> {
        let listed = self.list_workflow_tests(workflow_id, workspace_id)?;
        if test_ids.is_empty() {
            if listed.tests.is_empty() {
                return Err(Error::Invalid(
                    "save at least one workflow test before running".into(),
                ));
            }
            return Ok(listed.tests);
        }
        let mut selected = Vec::new();
        for id in test_ids {
            selected.push(self.workflow_test(workflow_id, id, workspace_id)?);
        }
        Ok(selected)
    }

    pub fn save_workflow_test_run(
        &mut self,
        workspace_id: &str,
        workflow_id: &str,
        results: &[WorkflowTestCaseResult],
        duration_ms: i64,
        revision: Option<i64>,
        now: i64,
    ) -> Result<WorkflowTestRun> {
        let total = results.len() as i64;
        let passed = results.iter().filter(|item| item.passed).count() as i64;
        let failed = total.saturating_sub(passed);
        let tx = self.write()?;
        let id = new_id(&tx, "wtrun")?;
        tx.execute(
            "INSERT INTO workflow_test_runs(
                id, workspace_id, workflow_id, total, passed, failed, duration_ms, results_json, created_at, revision
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                id,
                workspace_id,
                workflow_id,
                total,
                passed,
                failed,
                duration_ms,
                encode(&results)?,
                now,
                revision
            ],
        )?;
        tx.commit()?;
        self.workflow_test_run(&id, workspace_id)
    }

    pub fn workflow_test_run(&self, id: &str, workspace_id: &str) -> Result<WorkflowTestRun> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid test run id".into()));
        }
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.connection
            .query_row(
                &format!("{RUN_SELECT} WHERE id=?1 AND workspace_id=?2"),
                params![id, workspace_id],
                read_run,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn list_workflow_test_runs(
        &self,
        workflow_id: &str,
        workspace_id: &str,
        limit: usize,
    ) -> Result<Vec<WorkflowTestRun>> {
        let workspace_id = resolve_workspace_id(Some(workspace_id))?;
        self.require_workflow(workflow_id)?;
        let limit = limit.clamp(1, MAX_LIST) as i64;
        let mut statement = self.connection.prepare(&format!(
            "{RUN_SELECT} WHERE workflow_id=?1 AND workspace_id=?2 ORDER BY created_at DESC, id DESC LIMIT ?3"
        ))?;
        let rows = statement.query_map(params![workflow_id, workspace_id, limit], read_run)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }
}
