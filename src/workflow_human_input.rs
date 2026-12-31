//! Schema-18 human-in-the-loop form and approval gate.
use crate::model::{Error, Node, NodeKind, Payload, Result, Workflow, valid_id, valid_text};
use crate::model_providers::contains_secret_material;
use crate::sqlite::{SqliteStore, decode, encode, event, finish_step};
use crate::studio_workspaces::resolve_workspace_id;
use crate::workflow_resilience::redact_summary;
use crate::workspace_vars::{interpolate, vars_for_run_tx};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const IR_VERSION: u32 = 18;
pub(crate) const SCHEMA_VERSION: i64 = 40;
const _: () = assert!(SCHEMA_VERSION > crate::published_apps::SCHEMA_VERSION);
pub const MAX_FIELDS: usize = 16;
const MAX_TITLE: usize = 160;
const MAX_INSTRUCTIONS: usize = 4_096;
const MAX_LABEL: usize = 80;
const MAX_DEFAULT: usize = 1_024;
const MAX_OPTION: usize = 80;
const MAX_OPTIONS: usize = 32;
const MAX_COMMENT: usize = 1_024;
const MAX_VALUE: usize = 4_096;
const MAX_PAGE: u32 = 100;
const MAX_DEADLINE_MS: i64 = 86_400_000;
const EXPIRE_BATCH: u32 = 32;

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS human_tasks (
    id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL,
    workflow_id TEXT NOT NULL,
    run_id INTEGER NOT NULL,
    node_id TEXT NOT NULL,
    status TEXT NOT NULL CHECK(status IN ('pending','responded','cancelled')),
    title TEXT NOT NULL,
    instructions TEXT NOT NULL,
    fields_json TEXT NOT NULL,
    require_decision INTEGER NOT NULL CHECK(require_decision IN (0,1)),
    on_reject TEXT NOT NULL CHECK(on_reject IN ('continue','cancel')),
    input_json TEXT NOT NULL,
    decision TEXT,
    values_json TEXT,
    comment TEXT,
    created_at INTEGER NOT NULL,
    responded_at INTEGER,
    UNIQUE(run_id, node_id)
);
CREATE INDEX IF NOT EXISTS human_tasks_workspace
    ON human_tasks(workspace_id, status, created_at DESC);
CREATE INDEX IF NOT EXISTS human_tasks_run
    ON human_tasks(run_id, node_id);
PRAGMA user_version=40;
";

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(SCHEMA)?;
    // What the run continues from once a person has answered: the step's
    // input as it was. `input_json` is the copy people are shown, with long
    // texts cut and credentials replaced; it is not what the next node gets.
    let has_resume: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('human_tasks') WHERE name='resume_json')",
        [],
        |row| row.get(0),
    )?;
    if !has_resume {
        tx.execute_batch("ALTER TABLE human_tasks ADD COLUMN resume_json TEXT;")?;
    }
    let has_deadline: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('human_tasks') WHERE name='expires_at')",
        [],
        |row| row.get(0),
    )?;
    if !has_deadline {
        tx.execute_batch(
            "ALTER TABLE human_tasks ADD COLUMN expires_at INTEGER;
             ALTER TABLE human_tasks ADD COLUMN on_timeout TEXT CHECK(on_timeout IN ('cancel','continue'));",
        )?;
    }
    tx.execute_batch(
        "CREATE INDEX IF NOT EXISTS human_task_deadlines ON human_tasks(expires_at, id)
         WHERE status='pending' AND expires_at IS NOT NULL;",
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    #[default]
    Text,
    Textarea,
    Select,
    Boolean,
    /// A number, kept as a number: `12`, `-0.5`, `1e3`.
    Number,
    /// A day of the calendar, written `YYYY-MM-DD`.
    Date,
    /// One e-mail address, `name@domain`.
    Email,
    /// A clock time without a timezone, written `HH:MM` or `HH:MM:SS`.
    Time,
}

impl FieldType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Textarea => "textarea",
            Self::Select => "select",
            Self::Boolean => "boolean",
            Self::Number => "number",
            Self::Date => "date",
            Self::Email => "email",
            Self::Time => "time",
        }
    }
}

/// The longest text read as a number.
const MAX_NUMBER_TEXT: usize = 64;

/// A number as a person types it or a caller sends it: a JSON number, or a
/// text of digits with an optional sign, fraction and exponent. A whole
/// number that fits stays whole; anything else must be finite.
fn number_of(value: &Value) -> Option<Value> {
    let text = match value {
        Value::Number(_) => return Some(value.clone()),
        Value::String(text) => text.trim(),
        _ => return None,
    };
    let shaped = !text.is_empty()
        && text.len() <= MAX_NUMBER_TEXT
        && text.bytes().any(|byte| byte.is_ascii_digit())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(&byte));
    if !shaped {
        return None;
    }
    if let Ok(whole) = text.parse::<i64>() {
        return Some(Value::from(whole));
    }
    let number = text
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())?;
    serde_json::Number::from_f64(number).map(Value::Number)
}

/// Whether `text` is a day that exists, written `YYYY-MM-DD`.
pub(crate) fn is_calendar_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let part = |range: std::ops::Range<usize>| -> Option<u32> {
        let digits = &text[range];
        digits
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| digits.parse().ok())
            .flatten()
    };
    let (Some(year), Some(month), Some(day)) = (part(0..4), part(5..7), part(8..10)) else {
        return false;
    };
    year >= 1
        && (1..=12).contains(&month)
        && day >= 1
        && day <= crate::datetime::days_in_month(i64::from(year), month)
}

/// What a number, date, e-mail or time field keeps of `value`. `Ok(None)` when
/// nothing was entered.
fn typed_value(field: &HumanInputField, value: &Value) -> Result<Option<Value>> {
    if matches!(value, Value::Null)
        || matches!(value, Value::String(text) if text.trim().is_empty())
    {
        return Ok(None);
    }
    let wrong = |what: &str| Error::Invalid(format!("field {} must be {what}", field.key));
    match field.field_type {
        FieldType::Number => number_of(value).map(Some).ok_or_else(|| wrong("a number")),
        FieldType::Date => match value {
            Value::String(text) if is_calendar_day(text.trim()) => {
                Ok(Some(Value::String(text.trim().to_owned())))
            }
            _ => Err(wrong("a date written YYYY-MM-DD")),
        },
        FieldType::Email => match value {
            Value::String(text) if crate::notify_email::valid_address(text.trim()) => {
                Ok(Some(Value::String(text.trim().to_owned())))
            }
            _ => Err(wrong("an e-mail address")),
        },
        FieldType::Time => match value {
            Value::String(text) if crate::published_forms::valid_time_of_day(text.trim()) => {
                Ok(Some(Value::String(text.trim().to_owned())))
            }
            _ => Err(wrong("a time written HH:MM or HH:MM:SS")),
        },
        _ => Ok(Some(value.clone())),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnReject {
    #[default]
    Continue,
    Cancel,
}

impl OnReject {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Continue => "continue",
            Self::Cancel => "cancel",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanInputField {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub field_type: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
}

impl HumanInputField {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.key) {
            return Err(Error::Invalid("invalid human_input field key".into()));
        }
        if !valid_text(&self.label, MAX_LABEL, false) || contains_secret_material(&self.label) {
            return Err(Error::Invalid("invalid human_input field label".into()));
        }
        if let Some(default) = &self.default_value {
            let encoded = stringify_value(default);
            if encoded.len() > MAX_DEFAULT || contains_secret_material(&encoded) {
                return Err(Error::Invalid("invalid human_input default_value".into()));
            }
            // A number, a date or an address that is given beforehand is one.
            if matches!(
                self.field_type,
                FieldType::Number | FieldType::Date | FieldType::Email | FieldType::Time
            ) {
                typed_value(self, default)
                    .map_err(|_| Error::Invalid("invalid human_input default_value".into()))?;
            }
        }
        if self.field_type == FieldType::Select {
            if self.options.is_empty() || self.options.len() > MAX_OPTIONS {
                return Err(Error::Invalid(
                    "select fields require 1 to 32 options".into(),
                ));
            }
            let mut seen = BTreeSet::new();
            for option in &self.options {
                if !valid_text(option, MAX_OPTION, false)
                    || contains_secret_material(option)
                    || !seen.insert(option.as_str())
                {
                    return Err(Error::Invalid("invalid human_input select option".into()));
                }
            }
        } else if !self.options.is_empty() {
            return Err(Error::Invalid(
                "options are only valid on select fields".into(),
            ));
        }
        Ok(())
    }
}

fn default_title() -> String {
    "Human review".into()
}

fn default_instructions() -> String {
    "Review {{input}} and submit the form to continue.".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FormDeadline {
    pub after_ms: i64,
    #[serde(default = "cancel_on_timeout")]
    pub action: OnReject,
}

fn cancel_on_timeout() -> OnReject {
    OnReject::Cancel
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanInputBinding {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_instructions")]
    pub instructions: String,
    #[serde(default)]
    pub fields: Vec<HumanInputField>,
    #[serde(default)]
    pub require_decision: bool,
    #[serde(default)]
    pub on_reject: OnReject,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<FormDeadline>,
}

impl HumanInputBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_text(&self.title, MAX_TITLE, false) || contains_secret_material(&self.title) {
            return Err(Error::Invalid("invalid human_input title".into()));
        }
        if !valid_text(&self.instructions, MAX_INSTRUCTIONS, true)
            || contains_secret_material(&self.instructions)
        {
            return Err(Error::Invalid("invalid human_input instructions".into()));
        }
        if self.fields.is_empty() || self.fields.len() > MAX_FIELDS {
            return Err(Error::Invalid(
                "human_input nodes require 1 to 16 form fields".into(),
            ));
        }
        if let Some(deadline) = &self.deadline {
            if !(1..=MAX_DEADLINE_MS).contains(&deadline.after_ms) {
                return Err(Error::Invalid("invalid human input deadline".into()));
            }
            if self.require_decision && deadline.action == OnReject::Continue {
                return Err(Error::Invalid(
                    "an expired approval must cancel the run".into(),
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for field in &self.fields {
            field.validate()?;
            if !seen.insert(field.key.as_str()) {
                return Err(Error::Invalid(
                    "human_input field keys must be unique".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanTaskQuery {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub run_id: Option<i64>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanTaskResponse {
    pub decision: String,
    #[serde(default)]
    pub values: Map<String, Value>,
    #[serde(default)]
    pub comment: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HumanTaskView {
    pub id: String,
    pub workspace_id: String,
    pub workflow_id: String,
    pub run_id: i64,
    pub node_id: String,
    pub status: String,
    pub title: String,
    pub instructions: String,
    pub fields: Vec<HumanInputField>,
    pub require_decision: bool,
    pub on_reject: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub responded_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

pub fn default_binding() -> HumanInputBinding {
    HumanInputBinding {
        title: default_title(),
        instructions: default_instructions(),
        fields: vec![
            HumanInputField {
                key: "notes".into(),
                label: "Review notes".into(),
                field_type: FieldType::Textarea,
                required: true,
                default_value: None,
                options: Vec::new(),
            },
            HumanInputField {
                key: "publish".into(),
                label: "Publish this draft".into(),
                field_type: FieldType::Boolean,
                required: false,
                default_value: Some(Value::Bool(true)),
                options: Vec::new(),
            },
        ],
        require_decision: true,
        on_reject: OnReject::Cancel,
        deadline: None,
    }
}

pub fn planned_human_input_tx(
    tx: &Transaction<'_>,
    node: &Node,
    mut input: Payload,
    run: i64,
) -> Result<Payload> {
    let binding = node
        .human_input
        .as_ref()
        .ok_or_else(|| Error::Invalid("human_input nodes require a binding".into()))?;
    binding.validate()?;
    let vars = vars_for_run_tx(tx, run)?;
    let title = interpolate_human(&binding.title, &vars, &input)?;
    let instructions = interpolate_human(&binding.instructions, &vars, &input)?;
    write_preview(&mut input, binding, &title, &instructions, true)?;
    Ok(input)
}

pub(crate) fn arm_if_human_input(
    tx: &Transaction<'_>,
    claim: &crate::model::Claim,
    now: i64,
) -> Result<bool> {
    if claim.node.kind != NodeKind::HumanInput {
        return Ok(false);
    }
    if crate::workflow_pin::is_pinned(&claim.node) {
        return Ok(false);
    }
    let binding = claim
        .node
        .human_input
        .as_ref()
        .ok_or_else(|| Error::Invalid("human_input nodes require a binding".into()))?;
    binding.validate()?;
    let vars = vars_for_run_tx(tx, claim.run_id)?;
    let title = interpolate_human(&binding.title, &vars, &claim.input)?;
    let instructions = interpolate_human(&binding.instructions, &vars, &claim.input)?;
    let (workflow_id, workspace_id) = run_scope(tx, claim.run_id)?;
    let id = format!("ht-{}-{}", claim.run_id, claim.node.id);
    let expires_at = binding
        .deadline
        .as_ref()
        .map(|deadline| now.saturating_add(deadline.after_ms));
    let on_timeout = binding
        .deadline
        .as_ref()
        .map(|deadline| deadline.action.as_str());
    tx.execute(
        "INSERT INTO human_tasks(
            id,workspace_id,workflow_id,run_id,node_id,status,title,instructions,fields_json,
            require_decision,on_reject,input_json,created_at,resume_json,expires_at,on_timeout
         ) VALUES (?1,?2,?3,?4,?5,'pending',?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
         ON CONFLICT(run_id,node_id) DO UPDATE SET
            status='pending', title=excluded.title, instructions=excluded.instructions,
            fields_json=excluded.fields_json, require_decision=excluded.require_decision,
            on_reject=excluded.on_reject, input_json=excluded.input_json,
            resume_json=excluded.resume_json, expires_at=excluded.expires_at, on_timeout=excluded.on_timeout,
            decision=NULL, values_json=NULL, comment=NULL, responded_at=NULL",
        params![
            id,
            workspace_id,
            workflow_id,
            claim.run_id,
            claim.node.id,
            redact_summary(&title),
            redact_summary(&instructions),
            encode_fields(&binding.fields)?,
            i64::from(binding.require_decision),
            binding.on_reject.as_str(),
            encode(&redact_payload(&claim.input))?,
            now,
            encode(&claim.input)?,
            expires_at,
            on_timeout,
        ],
    )?;
    tx.execute(
        "UPDATE steps SET state='waiting_human',worker=NULL,deadline_ms=NULL,failure=NULL
         WHERE run_id=?1 AND node_id=?2",
        params![claim.run_id, claim.node.id],
    )?;
    tx.execute(
        "UPDATE runs SET state='waiting_human' WHERE id=?1 AND state IN ('queued','running','waiting_human')",
        [claim.run_id],
    )?;
    event(
        tx,
        claim.run_id,
        Some(&claim.node.id),
        "step.waiting_human",
        now,
    )?;
    crate::workflow_resilience::refresh_run_telemetry(tx, claim.run_id, now)?;
    Ok(true)
}

pub(crate) fn cancel_pending(tx: &Transaction<'_>, run: i64) -> Result<()> {
    tx.execute(
        "UPDATE human_tasks SET status='cancelled', resume_json=NULL
         WHERE run_id=?1 AND status='pending'",
        [run],
    )?;
    Ok(())
}

fn cancel_human_run(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    crate::sqlite::cancel_open_run(tx, run, now)?;
    crate::workflow_resilience::refresh_run_telemetry(tx, run, now)
}

fn finish_human_step(
    tx: &Transaction<'_>,
    run: i64,
    node: &str,
    output: &Payload,
    now: i64,
) -> Result<()> {
    tx.execute(
        "UPDATE runs SET state='running' WHERE id=?1 AND state='waiting_human'",
        [run],
    )?;
    finish_step(tx, run, node, output, now)
}

fn expire_task(tx: &Transaction<'_>, id: &str, now: i64) -> Result<()> {
    let due: Option<(i64, String, bool, String)> = tx.query_row(
        "SELECT t.run_id,t.node_id,COALESCE(t.on_timeout='continue',0) AND t.require_decision=0,
                COALESCE(t.resume_json,t.input_json)
         FROM human_tasks t JOIN runs r ON r.id=t.run_id
         JOIN steps s ON s.run_id=t.run_id AND s.node_id=t.node_id
         WHERE t.id=?1 AND t.status='pending' AND t.expires_at<=?2 AND s.state='waiting_human'
           AND r.state IN ('queued','running','waiting_human')",
        params![id, now],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    ).optional()?;
    let Some((run, node, continue_run, input)) = due else {
        return Ok(());
    };
    let output = if continue_run {
        let result = decode::<Payload>(&input).and_then(|mut payload| {
            write_response(&mut payload, "timeout", &Map::new(), None, now)?;
            Ok(payload)
        });
        if result.is_err() {
            event(
                tx,
                run,
                Some(&node),
                "step.human_timeout_output_refused",
                now,
            )?;
        }
        result.ok()
    } else {
        None
    };
    let status = if output.is_some() {
        "responded"
    } else {
        "cancelled"
    };
    tx.execute(
        "UPDATE human_tasks SET status=?2,decision='timeout',responded_at=?3,resume_json=NULL
         WHERE id=?1 AND status='pending'",
        params![id, status, now],
    )?;
    event(tx, run, Some(&node), "step.human_timed_out", now)?;
    match output {
        Some(payload) => finish_human_step(tx, run, &node, &payload, now),
        None => cancel_human_run(tx, run, now),
    }
}

pub(crate) fn expire_due(tx: &Transaction<'_>, now: i64) -> Result<()> {
    let mut due = tx.prepare(
        "SELECT id FROM human_tasks WHERE status='pending' AND expires_at<=?1
         ORDER BY expires_at,id LIMIT ?2",
    )?;
    let ids = due
        .query_map(params![now, EXPIRE_BATCH], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(due);
    for id in ids {
        expire_task(tx, &id, now)?;
    }
    Ok(())
}

impl SqliteStore {
    pub(crate) fn validate_workflow_human_input(&self, workflow: &Workflow) -> Result<()> {
        if workflow.schema_version < IR_VERSION {
            if workflow
                .nodes
                .iter()
                .any(|node| node.kind == NodeKind::HumanInput || node.human_input.is_some())
            {
                return Err(Error::Invalid(
                    "human_input nodes require workflow schema_version 18".into(),
                ));
            }
            return Ok(());
        }
        for node in &workflow.nodes {
            if node.kind != NodeKind::HumanInput {
                continue;
            }
            node.human_input
                .as_ref()
                .ok_or_else(|| Error::Invalid("human_input nodes require a binding".into()))?
                .validate()?;
        }
        Ok(())
    }

    pub fn list_human_tasks(&self, query: &HumanTaskQuery) -> Result<Vec<HumanTaskView>> {
        let workspace_id = resolve_workspace_id(query.workspace_id.as_deref())?;
        self.require_workspace(&workspace_id)?;
        let status = query.status.as_deref().unwrap_or("pending");
        if !matches!(status, "pending" | "responded" | "cancelled" | "all") {
            return Err(Error::Invalid("invalid human task status".into()));
        }
        let limit = query.limit.unwrap_or(50).clamp(1, MAX_PAGE);
        let mut statement = self.connection.prepare(
            "SELECT id,workspace_id,workflow_id,run_id,node_id,status,title,instructions,fields_json,
                    require_decision,on_reject,decision,values_json,comment,created_at,responded_at,expires_at
             FROM human_tasks
             WHERE workspace_id=?1
               AND (?2='all' OR status=?2)
               AND (?3 IS NULL OR run_id=?3)
             ORDER BY created_at DESC, id DESC
             LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![workspace_id, status, query.run_id, limit],
            task_from_row,
        )?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Into::into)
    }

    pub fn human_task(&self, id: &str) -> Result<HumanTaskView> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid human task id".into()));
        }
        self.connection
            .query_row(
                "SELECT id,workspace_id,workflow_id,run_id,node_id,status,title,instructions,fields_json,
                        require_decision,on_reject,decision,values_json,comment,created_at,responded_at,expires_at
                 FROM human_tasks WHERE id=?1",
                [id],
                task_from_row,
            )
            .optional()?
            .ok_or(Error::NotFound)
    }

    pub fn respond_human_task(
        &mut self,
        id: &str,
        response: HumanTaskResponse,
        now: i64,
    ) -> Result<HumanTaskView> {
        self.respond_human_task_with_clock(id, response, || now)
    }

    pub fn respond_human_task_with_clock(
        &mut self,
        id: &str,
        response: HumanTaskResponse,
        clock: impl FnOnce() -> i64,
    ) -> Result<HumanTaskView> {
        if !valid_id(id) {
            return Err(Error::Invalid("invalid human task id".into()));
        }
        let decision = parse_decision(&response.decision)?;
        let comment = sanitize_comment(response.comment)?;
        let tx = self.write()?;
        let now = clock();
        let row = tx
            .query_row(
                "SELECT id,workspace_id,workflow_id,run_id,node_id,status,title,instructions,fields_json,
                        require_decision,on_reject,decision,values_json,comment,created_at,responded_at,expires_at,
                        COALESCE(resume_json, input_json)
                 FROM human_tasks WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        task_from_row(row)?,
                        row.get::<_, String>(17)?,
                    ))
                },
            )
            .optional()?
            .ok_or(Error::NotFound)?;
        let (task, input_json) = row;
        if task.status != "pending" {
            return Err(Error::Conflict("human task is no longer pending".into()));
        }
        let run_state: String =
            tx.query_row("SELECT state FROM runs WHERE id=?1", [task.run_id], |row| {
                row.get(0)
            })?;
        if !matches!(run_state.as_str(), "queued" | "running" | "waiting_human") {
            return Err(Error::Conflict(
                "run is no longer waiting for human input".into(),
            ));
        }
        let step_state: String = tx.query_row(
            "SELECT state FROM steps WHERE run_id=?1 AND node_id=?2",
            params![task.run_id, task.node_id],
            |row| row.get(0),
        )?;
        if step_state != "waiting_human" {
            return Err(Error::Conflict(
                "human_input step is not waiting for a response".into(),
            ));
        }
        if task.expires_at.is_some_and(|deadline| now >= deadline) {
            expire_task(&tx, id, now)?;
            tx.commit()?;
            return Err(Error::Conflict("human task deadline reached".into()));
        }
        let values = validate_values(&task.fields, &response.values)?;
        if task.require_decision && !matches!(decision, "approve" | "reject" | "submit") {
            return Err(Error::Invalid(
                "decision must be approve, reject, or submit".into(),
            ));
        }
        tx.execute(
            "UPDATE human_tasks SET status='responded', decision=?2, values_json=?3, comment=?4,
                responded_at=?5, resume_json=NULL
             WHERE id=?1 AND status='pending'",
            params![
                id,
                decision,
                serde_json::to_string(&values)
                    .map_err(|_| Error::Invalid("invalid values".into()))?,
                comment,
                now
            ],
        )?;
        event(
            &tx,
            task.run_id,
            Some(&task.node_id),
            "step.human_responded",
            now,
        )?;
        if decision == "reject" && task.on_reject == "cancel" {
            cancel_human_run(&tx, task.run_id, now)?;
        } else {
            let mut output: Payload = decode(&input_json)?;
            write_response(&mut output, decision, &values, comment.as_deref(), now)?;
            finish_human_step(&tx, task.run_id, &task.node_id, &output, now)?;
        }
        tx.commit()?;
        self.human_task(id)
    }
}

pub fn human_reviewed_draft_template() -> crate::workflow_resilience::WorkflowTemplate {
    let workflow: Workflow = serde_json::from_value(json!({
        "schema_version": 18,
        "id": "human-reviewed-ai-draft-publish",
        "name": "Human-Reviewed AI Draft & Publish",
        "permission_mode": "full_access",
        "nodes": [
            {"id":"start","kind":"trigger","trigger":{"trigger_type":"manual"},"position":{"x":40,"y":150}},
            {"id":"draft","kind":"llm","model":{
                "provider_id":"llama-local",
                "prompt":"Draft a short publishable note for: {{input.prompt}}",
                "output_field":"reply"
            },"position":{"x":270,"y":140}},
            {"id":"review","kind":"human_input","human_input":{
                "title":"Review AI draft",
                "instructions":"Review the draft below and approve, reject, or submit edits.\n\n{{reply}}",
                "require_decision": true,
                "on_reject": "cancel",
                "fields":[
                    {"key":"notes","label":"Review notes","field_type":"textarea","required":true},
                    {"key":"audience","label":"Audience","field_type":"select","required":true,"options":["internal","public"],"default_value":"internal"},
                    {"key":"publish","label":"Publish this draft","field_type":"boolean","required":false,"default_value":true}
                ]
            },"position":{"x":520,"y":140}},
            {"id":"publish","kind":"set","fields":{"status":"published"},"position":{"x":770,"y":150}}
        ],
        "edges": [
            {"from":"start","from_port":"main","to":"draft","to_port":"main"},
            {"from":"draft","from_port":"main","to":"review","to_port":"main"},
            {"from":"review","from_port":"main","to":"publish","to_port":"main"}
        ]
    }))
    .expect("human input template");
    crate::workflow_resilience::WorkflowTemplate {
        id: "human-reviewed-ai-draft-publish".into(),
        name: "Human-Reviewed AI Draft & Publish".into(),
        summary: "Draft with an LLM, pause for a human form and approval gate, then publish."
            .into(),
        schema_version: 18,
        workflow,
        supporting: Vec::new(),
    }
}

fn write_preview(
    input: &mut Payload,
    binding: &HumanInputBinding,
    title: &str,
    instructions: &str,
    planned: bool,
) -> Result<()> {
    input.insert("kind".into(), json!("human_input"));
    input.insert("title".into(), Value::String(redact_summary(title)));
    input.insert(
        "instructions".into(),
        Value::String(redact_summary(instructions)),
    );
    input.insert(
        "fields".into(),
        serde_json::to_value(&binding.fields).unwrap_or(json!([])),
    );
    input.insert("require_decision".into(), json!(binding.require_decision));
    input.insert("on_reject".into(), json!(binding.on_reject.as_str()));
    input.insert(
        "form_schema".into(),
        json!({
            "title": redact_summary(title),
            "instructions": redact_summary(instructions),
            "fields": binding.fields,
            "require_decision": binding.require_decision,
        }),
    );
    if planned {
        input.insert("planned".into(), Value::Bool(true));
        input.insert("decision".into(), json!("submit"));
        input.insert("values".into(), default_values(&binding.fields));
        input.insert("comment".into(), json!(""));
    }
    crate::model::validate_payload(input)
}

fn write_response(
    output: &mut Payload,
    decision: &str,
    values: &Map<String, Value>,
    comment: Option<&str>,
    responded_at: i64,
) -> Result<()> {
    output.insert("kind".into(), json!("human_input"));
    output.insert("decision".into(), json!(decision));
    // What the person typed goes on whole: it was checked when it came in.
    output.insert(
        "values".into(),
        crate::workflow_resilience::redact_output(Value::Object(values.clone())),
    );
    output.insert(
        "comment".into(),
        json!(
            comment
                .map(|text| crate::workflow_resilience::redact_reply(text, MAX_COMMENT))
                .unwrap_or_default()
        ),
    );
    output.insert("responded_at".into(), json!(responded_at));
    crate::model::validate_payload(output)
}

fn default_values(fields: &[HumanInputField]) -> Value {
    let mut values = Map::new();
    for field in fields {
        if let Some(default) = &field.default_value {
            // A number given beforehand as text is shown as the number it is.
            let shown = typed_value(field, default).ok().flatten();
            values.insert(field.key.clone(), shown.unwrap_or_else(|| default.clone()));
        } else if field.field_type == FieldType::Boolean {
            values.insert(field.key.clone(), Value::Bool(false));
        } else if field.field_type == FieldType::Select {
            values.insert(
                field.key.clone(),
                Value::String(field.options.first().cloned().unwrap_or_default()),
            );
        } else if field.field_type == FieldType::Number {
            values.insert(field.key.clone(), Value::Null);
        } else {
            values.insert(field.key.clone(), Value::String(String::new()));
        }
    }
    Value::Object(values)
}

fn validate_values(
    fields: &[HumanInputField],
    values: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let mut cleaned = Map::new();
    for field in fields {
        let value = values
            .get(&field.key)
            .cloned()
            .or_else(|| field.default_value.clone());
        match (field.required, value) {
            (true, None) => {
                return Err(Error::Invalid(format!(
                    "missing required field {}",
                    field.key
                )));
            }
            (_, None) => continue,
            (_, Some(value)) => {
                let checked = coerce_value(field, value)?;
                cleaned.insert(field.key.clone(), checked);
            }
        }
    }
    Ok(cleaned)
}

fn coerce_value(field: &HumanInputField, value: Value) -> Result<Value> {
    match field.field_type {
        FieldType::Boolean => match value {
            Value::Bool(flag) => Ok(Value::Bool(flag)),
            Value::String(text) if text == "true" || text == "false" => {
                Ok(Value::Bool(text == "true"))
            }
            _ => Err(Error::Invalid(format!(
                "field {} must be a boolean",
                field.key
            ))),
        },
        FieldType::Select => {
            let text = stringify_value(&value);
            if !field.options.iter().any(|option| option == &text) {
                return Err(Error::Invalid(format!(
                    "field {} must match a select option",
                    field.key
                )));
            }
            Ok(Value::String(text))
        }
        FieldType::Number | FieldType::Date | FieldType::Email | FieldType::Time => {
            match typed_value(field, &value)? {
                Some(kept) => Ok(kept),
                None if field.required => Err(Error::Invalid(format!(
                    "missing required field {}",
                    field.key
                ))),
                // Nothing entered: no number, or an empty text.
                None if field.field_type == FieldType::Number => Ok(Value::Null),
                None => Ok(Value::String(String::new())),
            }
        }
        FieldType::Text | FieldType::Textarea => {
            let text = stringify_value(&value);
            if field.required && text.trim().is_empty() {
                return Err(Error::Invalid(format!(
                    "missing required field {}",
                    field.key
                )));
            }
            if text.len() > MAX_VALUE || contains_secret_material(&text) {
                return Err(Error::Invalid(format!("invalid value for {}", field.key)));
            }
            Ok(Value::String(text))
        }
    }
}

fn parse_decision(value: &str) -> Result<&str> {
    match value {
        "approve" | "reject" | "submit" => Ok(value),
        _ => Err(Error::Invalid(
            "decision must be approve, reject, or submit".into(),
        )),
    }
}

fn sanitize_comment(comment: Option<String>) -> Result<Option<String>> {
    match comment {
        None => Ok(None),
        Some(value) if value.trim().is_empty() => Ok(None),
        Some(value) => {
            if !valid_text(&value, MAX_COMMENT, true) || contains_secret_material(&value) {
                return Err(Error::Invalid("invalid human task comment".into()));
            }
            Ok(Some(value.trim().to_owned()))
        }
    }
}

fn interpolate_human(
    template: &str,
    vars: &BTreeMap<String, String>,
    input: &Payload,
) -> Result<String> {
    interpolate(&replace_bare_input(template, input), vars, input)
}

fn replace_bare_input(template: &str, input: &Payload) -> String {
    let replacement = payload_text(input);
    let mut output = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        output.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("}}") {
            let raw = after[..end].trim();
            if raw == "input" {
                output.push_str(&replacement);
            } else {
                output.push_str("{{");
                output.push_str(&after[..end]);
                output.push_str("}}");
            }
            rest = &after[end + 2..];
        } else {
            output.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    output.push_str(rest);
    output
}

fn payload_text(input: &Payload) -> String {
    if let Some(prompt) = input.get("prompt").and_then(Value::as_str) {
        return prompt.to_owned();
    }
    if let Some(reply) = input.get("reply").and_then(Value::as_str) {
        return reply.to_owned();
    }
    serde_json::to_string(input).unwrap_or_default()
}

fn stringify_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

fn encode_fields(fields: &[HumanInputField]) -> Result<String> {
    serde_json::to_string(fields).map_err(|_| Error::Invalid("invalid human_input fields".into()))
}

fn decode_fields(encoded: &str) -> Result<Vec<HumanInputField>> {
    serde_json::from_str(encoded)
        .map_err(|_| Error::Storage("stored human_input fields are invalid".into()))
}

fn task_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<HumanTaskView> {
    let fields_json: String = row.get(8)?;
    let values_json: Option<String> = row.get(12)?;
    Ok(HumanTaskView {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        workflow_id: row.get(2)?,
        run_id: row.get(3)?,
        node_id: row.get(4)?,
        status: row.get(5)?,
        title: row.get(6)?,
        instructions: row.get(7)?,
        fields: decode_fields(&fields_json).unwrap_or_default(),
        require_decision: row.get::<_, i64>(9)? != 0,
        on_reject: row.get(10)?,
        decision: row.get(11)?,
        values: values_json.and_then(|encoded| serde_json::from_str(&encoded).ok()),
        comment: row.get(13)?,
        created_at: row.get(14)?,
        responded_at: row.get(15)?,
        expires_at: row.get(16)?,
    })
}

fn run_scope(tx: &Transaction<'_>, run: i64) -> Result<(String, String)> {
    let workflow_id: String =
        tx.query_row("SELECT workflow_id FROM runs WHERE id=?1", [run], |row| {
            row.get(0)
        })?;
    let workspace_id = tx
        .query_row(
            "SELECT COALESCE(workspace_id, 'default') FROM workflows WHERE id=?1",
            [&workflow_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(|| "default".into());
    Ok((workflow_id, workspace_id))
}

fn redact_payload(input: &Payload) -> Payload {
    redact_map(input)
}

fn redact_map(input: &Map<String, Value>) -> Map<String, Value> {
    let mut output = Map::new();
    for (key, value) in input {
        if secret_key(key) {
            output.insert(key.clone(), json!("[redacted]"));
        } else {
            output.insert(key.clone(), redact_value(value));
        }
    }
    output
}

fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_summary(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(redact_map(map)),
        other => other.clone(),
    }
}

fn secret_key(key: &str) -> bool {
    let lowered = key.to_ascii_lowercase();
    lowered.contains("secret")
        || lowered.contains("token")
        || lowered.contains("password")
        || lowered.contains("api_key")
        || lowered.contains("authorization")
}

pub(crate) fn run_is_open(state: &str) -> bool {
    matches!(state, "queued" | "running" | "waiting_human")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_binding_validates() {
        default_binding().validate().unwrap();
    }

    #[test]
    fn empty_fields_are_rejected() {
        let mut binding = default_binding();
        binding.fields.clear();
        assert!(binding.validate().is_err());
    }

    fn field(field_type: &str, required: bool, default: Option<Value>) -> HumanInputField {
        let mut field = serde_json::json!({
            "key": "asked", "label": "Asked", "field_type": field_type, "required": required,
        });
        if let Some(default) = default {
            field["default_value"] = default;
        }
        serde_json::from_value(field).unwrap()
    }

    fn answered(field: &HumanInputField, value: Value) -> Result<Value> {
        let mut values = Map::new();
        values.insert("asked".into(), value);
        validate_values(std::slice::from_ref(field), &values)
            .map(|mut kept| kept.remove("asked").unwrap())
    }

    #[test]
    fn the_three_typed_fields_are_named_as_they_are_written() {
        for (name, kind) in [
            ("number", FieldType::Number),
            ("date", FieldType::Date),
            ("email", FieldType::Email),
        ] {
            assert_eq!(field(name, false, None).field_type, kind);
            assert_eq!(kind.as_str(), name);
            assert_eq!(serde_json::to_value(kind).unwrap(), serde_json::json!(name));
        }
        assert!(serde_json::from_value::<FieldType>(serde_json::json!("password")).is_err());
        assert!(serde_json::from_value::<FieldType>(serde_json::json!("file")).is_err());
    }

    #[test]
    fn a_number_is_kept_as_a_number() {
        use serde_json::json;
        let number = field("number", true, None);
        for (given, kept) in [
            (json!(12), json!(12)),
            (json!(-0.5), json!(-0.5)),
            (json!("12"), json!(12)),
            (json!(" 12 "), json!(12)),
            (json!("-7"), json!(-7)),
            (json!("+7"), json!(7)),
            (json!("0.25"), json!(0.25)),
            (json!(".5"), json!(0.5)),
            (json!("1e3"), json!(1000.0)),
            (json!("9007199254740993"), json!(9_007_199_254_740_993_i64)),
        ] {
            assert_eq!(answered(&number, given.clone()).unwrap(), kept, "{given}");
        }
        for wrong in [
            json!("twelve"),
            json!("12 apples"),
            json!("1,5"),
            json!("0x10"),
            json!("--1"),
            json!("1e"),
            json!("e"),
            json!("-"),
            json!("1e999"),
            json!("NaN"),
            json!("inf"),
            json!("infinity"),
            json!(true),
            json!([1]),
            json!({"n": 1}),
            json!("1".repeat(65)),
        ] {
            let refused = answered(&number, wrong.clone()).unwrap_err();
            assert!(
                refused.to_string().contains("field asked must be a number"),
                "{wrong}: {refused}"
            );
        }
    }

    #[test]
    fn a_date_is_a_day_that_exists() {
        use serde_json::json;
        let date = field("date", true, None);
        for day in [
            "2026-12-28",
            "2024-02-29",
            "2000-02-29",
            "0001-01-01",
            "9999-12-31",
        ] {
            assert_eq!(answered(&date, json!(day)).unwrap(), json!(day));
        }
        assert_eq!(
            answered(&date, json!(" 2026-12-28 ")).unwrap(),
            json!("2026-12-28")
        );
        for wrong in [
            json!("2026-02-29"),
            json!("1900-02-29"),
            json!("2026-13-01"),
            json!("2026-00-10"),
            json!("2026-04-31"),
            json!("2026-12-00"),
            json!("0000-01-01"),
            json!("28/12/2026"),
            json!("2026/12/28"),
            json!("2026.12.28"),
            json!("2026-12/28"),
            json!("2026012028"),
            json!("2026-12-28T10:00:00Z"),
            json!("2026-1-5"),
            json!("2026-12-2x"),
            json!("+026-12-28"),
            json!("２０２６-12-28"),
            json!("tomorrow"),
            json!(20261228),
            json!(true),
        ] {
            let refused = answered(&date, wrong.clone()).unwrap_err();
            assert!(
                refused
                    .to_string()
                    .contains("must be a date written YYYY-MM-DD"),
                "{wrong}: {refused}"
            );
        }
    }

    #[test]
    fn an_email_is_one_address() {
        use serde_json::json;
        let email = field("email", true, None);
        assert_eq!(
            answered(&email, json!("ana@example.com")).unwrap(),
            json!("ana@example.com")
        );
        assert_eq!(
            answered(&email, json!(" ana@example.com ")).unwrap(),
            json!("ana@example.com")
        );
        for wrong in [
            json!("ana"),
            json!("ana@"),
            json!("@example.com"),
            json!("ana@example.com, rui@example.com"),
            json!("Ana <ana@example.com>"),
            json!("ana@exa mple.com"),
            json!("ana@example.com\r\nBcc: x@example.com"),
            json!(7),
        ] {
            let refused = answered(&email, wrong.clone()).unwrap_err();
            assert!(
                refused.to_string().contains("must be an e-mail address"),
                "{wrong}: {refused}"
            );
        }
    }

    #[test]
    fn nothing_entered_is_missing_when_required_and_empty_when_not() {
        use serde_json::json;
        for kind in ["number", "date", "email"] {
            let needed = field(kind, true, None);
            for nothing in [json!(""), json!("   "), Value::Null] {
                let refused = answered(&needed, nothing).unwrap_err();
                assert!(
                    refused.to_string().contains("missing required field asked"),
                    "{kind}"
                );
            }
            assert!(validate_values(std::slice::from_ref(&needed), &Map::new()).is_err());
            let optional = field(kind, false, None);
            let empty = if kind == "number" {
                Value::Null
            } else {
                json!("")
            };
            assert_eq!(answered(&optional, json!("")).unwrap(), empty, "{kind}");
            assert_eq!(answered(&optional, Value::Null).unwrap(), empty, "{kind}");
            // Not sent at all: not in what the node hands on.
            assert!(
                validate_values(std::slice::from_ref(&optional), &Map::new())
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn a_value_given_beforehand_is_checked_and_used() {
        use serde_json::json;
        // Refused when the workflow is saved, not when a person answers.
        assert!(
            field("number", false, Some(json!("five")))
                .validate()
                .is_err()
        );
        assert!(
            field("date", false, Some(json!("2026-02-30")))
                .validate()
                .is_err()
        );
        assert!(
            field("email", false, Some(json!("nobody")))
                .validate()
                .is_err()
        );
        for (kind, given, kept) in [
            ("number", json!("5"), json!(5)),
            ("number", json!(2.5), json!(2.5)),
            ("date", json!("2026-12-28"), json!("2026-12-28")),
            ("email", json!("ana@example.com"), json!("ana@example.com")),
        ] {
            let with = field(kind, true, Some(given));
            with.validate().unwrap();
            // Nothing sent: the value given beforehand answers, as the type it is.
            let kept_values = validate_values(std::slice::from_ref(&with), &Map::new()).unwrap();
            assert_eq!(kept_values["asked"], kept, "{kind}");
            assert_eq!(
                default_values(std::slice::from_ref(&with))["asked"],
                kept,
                "{kind}"
            );
        }
        // A plan shows no number where none was given, and an empty text for the others.
        assert_eq!(
            default_values(&[field("number", false, None)])["asked"],
            Value::Null
        );
        assert_eq!(
            default_values(&[field("date", false, None)])["asked"],
            json!("")
        );
        // The older types take a value given beforehand as they did.
        field("text", false, Some(json!("five")))
            .validate()
            .unwrap();
        field("number", false, None).validate().unwrap();
        // Choices belong to a select only.
        let mut chosen = field("number", false, None);
        chosen.options = vec!["1".into()];
        assert!(chosen.validate().is_err());
    }
}
