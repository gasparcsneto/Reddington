//! Schema-9 trigger and workspace-memory node bindings.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const IR_VERSION: u32 = 9;
const MAX_SCHEDULE: usize = 80;
const MAX_PATH: usize = 80;
const MAX_NAMESPACE: usize = 64;
const MAX_KEY: usize = 64;
const MAX_QUERY: usize = 256;
const MAX_TAGS: usize = 16;
const MAX_SCOPE: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TriggerType {
    #[default]
    Manual,
    Schedule,
    Webhook,
}

impl TriggerType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Schedule => "schedule",
            Self::Webhook => "webhook",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriggerBinding {
    #[serde(default)]
    pub trigger_type: TriggerType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_env: Option<String>,
    /// When a webhook answers its caller. Absent: when the run ends, with a summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_mode: Option<crate::webhook_response::ResponseMode>,
}

impl TriggerBinding {
    pub fn validate(&self) -> Result<()> {
        if self.response_mode.is_some() && self.trigger_type != TriggerType::Webhook {
            return Err(Error::Invalid(
                "response_mode belongs to webhook triggers".into(),
            ));
        }
        match self.trigger_type {
            TriggerType::Manual => {
                if self.schedule.is_some()
                    || self.path.is_some()
                    || self.method.is_some()
                    || self.secret_env.is_some()
                {
                    return Err(Error::Invalid(
                        "manual triggers cannot include schedule or webhook fields".into(),
                    ));
                }
            }
            TriggerType::Schedule => {
                let schedule = self.schedule.as_deref().ok_or_else(|| {
                    Error::Invalid("schedule triggers require a cron or interval expression".into())
                })?;
                parse_schedule(schedule)?;
                if self.path.is_some() || self.method.is_some() || self.secret_env.is_some() {
                    return Err(Error::Invalid(
                        "schedule triggers cannot include webhook fields".into(),
                    ));
                }
            }
            TriggerType::Webhook => {
                let path = self
                    .path
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("webhook triggers require a path".into()))?;
                if !valid_webhook_path(path) {
                    return Err(Error::Invalid("invalid webhook path".into()));
                }
                let method = self.method.as_deref().unwrap_or("POST");
                if !valid_http_method(method) {
                    return Err(Error::Invalid("invalid webhook HTTP method".into()));
                }
                if let Some(secret) = &self.secret_env
                    && !valid_env_name(secret)
                {
                    return Err(Error::Invalid(
                        "secret_env must be an uppercase environment variable name".into(),
                    ));
                }
                if self.schedule.is_some() {
                    return Err(Error::Invalid(
                        "webhook triggers cannot include a schedule".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryOp {
    Read,
    Write,
    Search,
    Delete,
}

impl MemoryOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Search => "search",
            Self::Delete => "delete",
        }
    }

    pub fn mutating(self) -> bool {
        matches!(self, Self::Write | Self::Delete)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryBinding {
    pub operation: MemoryOp,
    pub namespace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_path: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

impl MemoryBinding {
    pub fn validate(&self) -> Result<()> {
        if !valid_memory_token(&self.namespace, MAX_NAMESPACE) {
            return Err(Error::Invalid("invalid memory namespace".into()));
        }
        if let Some(scope) = &self.scope
            && !valid_memory_token(scope, MAX_SCOPE)
        {
            return Err(Error::Invalid("invalid memory scope".into()));
        }
        if let Some(tags) = &self.tags
            && (tags.len() > MAX_TAGS || tags.iter().any(|tag| !valid_memory_token(tag, 32)))
        {
            return Err(Error::Invalid("invalid memory tags".into()));
        }
        match self.operation {
            MemoryOp::Read | MemoryOp::Delete => {
                let key = self.key.as_deref().ok_or_else(|| {
                    Error::Invalid("read and delete memory nodes require a key".into())
                })?;
                if !valid_memory_token(key, MAX_KEY) {
                    return Err(Error::Invalid("invalid memory key".into()));
                }
            }
            MemoryOp::Write => {
                let key = self
                    .key
                    .as_deref()
                    .ok_or_else(|| Error::Invalid("write memory nodes require a key".into()))?;
                if !valid_memory_token(key, MAX_KEY) {
                    return Err(Error::Invalid("invalid memory key".into()));
                }
                if self.value.is_none() && self.value_path.is_none() {
                    return Err(Error::Invalid(
                        "write memory nodes require a value or value_path".into(),
                    ));
                }
                if let Some(path) = &self.value_path
                    && !crate::model::valid_payload_path(path)
                {
                    return Err(Error::Invalid("invalid memory value path".into()));
                }
                if let Some(value) = &self.value {
                    reject_secret_value(value)?;
                }
            }
            MemoryOp::Search => {
                if let Some(query) = &self.query
                    && (!valid_text(query, MAX_QUERY, false) || contains_secret_material(query))
                {
                    return Err(Error::Invalid("invalid memory search query".into()));
                }
            }
        }
        Ok(())
    }

    pub fn scope(&self) -> &str {
        self.scope.as_deref().unwrap_or("workspace")
    }
}

pub fn valid_webhook_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH
        && !path.starts_with('/')
        && !path.ends_with('/')
        && path.split('/').all(valid_id)
}

pub fn valid_http_method(method: &str) -> bool {
    matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE")
}

pub fn valid_memory_token(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' || byte == b'.'
        })
}

pub fn reject_secret_value(value: &Value) -> Result<()> {
    let encoded = value.to_string();
    if contains_secret_material(&encoded) {
        return Err(Error::Invalid(
            "memory values cannot include raw secret material".into(),
        ));
    }
    Ok(())
}

pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) if contains_secret_material(text) => json!("[redacted]"),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| {
                    if contains_secret_material(key) {
                        (key.clone(), json!("[redacted]"))
                    } else {
                        (key.clone(), redact_value(item))
                    }
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleSpec {
    IntervalMs(i64),
    Cron(CronSpec),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    minute: CronField,
    hour: CronField,
    day: CronField,
    month: CronField,
    weekday: CronField,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CronField {
    Any,
    Step(u32),
    Value(u32),
}

pub fn parse_schedule(expression: &str) -> Result<ScheduleSpec> {
    let expression = expression.trim();
    if expression.is_empty() || expression.len() > MAX_SCHEDULE {
        return Err(Error::Invalid("invalid schedule expression".into()));
    }
    if let Some(rest) = expression.strip_prefix("@every ") {
        return Ok(ScheduleSpec::IntervalMs(parse_interval(rest)?));
    }
    if let Some(rest) = expression.strip_prefix("interval:") {
        let seconds: i64 = rest
            .trim()
            .parse()
            .ok()
            .filter(|value| *value > 0)
            .ok_or_else(|| Error::Invalid("interval:N requires a positive second count".into()))?;
        let millis = seconds.saturating_mul(1_000);
        if !(1_000..=31_536_000_000).contains(&millis) {
            return Err(Error::Invalid(
                "interval must be between 1 second and 365 days".into(),
            ));
        }
        return Ok(ScheduleSpec::IntervalMs(millis));
    }
    let fields: Vec<&str> = expression.split_whitespace().collect();
    if fields.len() != 5 {
        return Err(Error::Invalid(
            "schedule must be `@every 15m`, `interval:60`, or a 5-field cron expression".into(),
        ));
    }
    Ok(ScheduleSpec::Cron(CronSpec {
        minute: parse_cron_field(fields[0], 0, 59)?,
        hour: parse_cron_field(fields[1], 0, 23)?,
        day: parse_cron_field(fields[2], 1, 31)?,
        month: parse_cron_field(fields[3], 1, 12)?,
        weekday: parse_cron_field(fields[4], 0, 6)?,
    }))
}

fn parse_interval(value: &str) -> Result<i64> {
    let (digits, unit) = value
        .char_indices()
        .find(|(_, ch)| !ch.is_ascii_digit())
        .map(|(index, _)| value.split_at(index))
        .ok_or_else(|| Error::Invalid("interval must include a unit such as 15m".into()))?;
    let amount: i64 = digits
        .parse()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| Error::Invalid("interval amount must be a positive integer".into()))?;
    let millis = match unit {
        "s" => amount.saturating_mul(1_000),
        "m" => amount.saturating_mul(60_000),
        "h" => amount.saturating_mul(3_600_000),
        "d" => amount.saturating_mul(86_400_000),
        _ => {
            return Err(Error::Invalid("interval unit must be s, m, h, or d".into()));
        }
    };
    if !(1_000..=31_536_000_000).contains(&millis) {
        return Err(Error::Invalid(
            "interval must be between 1 second and 365 days".into(),
        ));
    }
    Ok(millis)
}

fn parse_cron_field(value: &str, min: u32, max: u32) -> Result<CronField> {
    if value == "*" {
        return Ok(CronField::Any);
    }
    if let Some(step) = value.strip_prefix("*/") {
        let step: u32 = step
            .parse()
            .ok()
            .filter(|step| *step > 0 && *step <= max)
            .ok_or_else(|| Error::Invalid("invalid cron step".into()))?;
        return Ok(CronField::Step(step));
    }
    let parsed: u32 = value
        .parse()
        .ok()
        .filter(|item| (*item >= min) && (*item <= max))
        .ok_or_else(|| Error::Invalid("invalid cron field".into()))?;
    Ok(CronField::Value(parsed))
}

impl CronField {
    fn matches(&self, value: u32) -> bool {
        match self {
            Self::Any => true,
            Self::Step(step) => value.is_multiple_of(*step),
            Self::Value(expected) => value == *expected,
        }
    }
}

pub fn next_fire_ms(expression: &str, after_ms: i64) -> Result<i64> {
    match parse_schedule(expression)? {
        ScheduleSpec::IntervalMs(interval) => Ok(after_ms.saturating_add(interval)),
        ScheduleSpec::Cron(spec) => next_cron_ms(&spec, after_ms),
    }
}

fn next_cron_ms(spec: &CronSpec, after_ms: i64) -> Result<i64> {
    let mut cursor = after_ms.saturating_add(60_000) / 60_000 * 60_000;
    for _ in 0..(366 * 24 * 60) {
        let minutes = cursor / 60_000;
        let minute = (minutes % 60) as u32;
        let hour = ((minutes / 60) % 24) as u32;
        let days = minutes / (24 * 60);
        let weekday = ((days + 4) % 7) as u32; // 1970-01-01 was Thursday = 4
        let (year, month, day) = civil_from_days(days);
        let _ = year;
        if spec.minute.matches(minute)
            && spec.hour.matches(hour)
            && spec.day.matches(day)
            && spec.month.matches(month)
            && spec.weekday.matches(weekday)
        {
            return Ok(cursor);
        }
        cursor = cursor.saturating_add(60_000);
    }
    Err(Error::Invalid(
        "cron expression has no upcoming fire time".into(),
    ))
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i32 + era as i32 * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

pub fn apply_trigger_payload(node: &Node, mut input: Payload, now_ms: i64) -> Result<Payload> {
    let binding = node.trigger.clone().unwrap_or_default();
    binding.validate()?;
    let mut trigger = json!({
        "type": binding.trigger_type.as_str(),
        "node_id": node.id,
        "fired_ms": now_ms,
    });
    if let Some(schedule) = &binding.schedule {
        trigger["schedule"] = json!(schedule);
    }
    if let Some(path) = &binding.path {
        trigger["path"] = json!(path);
    }
    if let Some(method) = binding.method.as_deref().or(match binding.trigger_type {
        TriggerType::Webhook => Some("POST"),
        _ => None,
    }) {
        trigger["method"] = json!(method);
    }
    if binding.secret_env.is_some() {
        trigger["secret_configured"] = json!(true);
    }
    input.insert("trigger".into(), trigger);
    crate::model::validate_payload(&input)?;
    Ok(input)
}

impl Default for TriggerBinding {
    fn default() -> Self {
        Self {
            trigger_type: TriggerType::Manual,
            schedule: None,
            path: None,
            method: None,
            secret_env: None,
            response_mode: None,
        }
    }
}

pub fn node_is_root(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Manual | NodeKind::Trigger)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interval_and_cron_schedules() {
        assert_eq!(
            parse_schedule("@every 15m").unwrap(),
            ScheduleSpec::IntervalMs(900_000)
        );
        assert!(parse_schedule("*/15 * * * *").is_ok());
        assert!(parse_schedule("not a schedule").is_err());
        assert!(next_fire_ms("@every 15m", 1_000).unwrap() == 901_000);
    }

    #[test]
    fn webhook_bindings_keep_secret_env_references() {
        let binding = TriggerBinding {
            trigger_type: TriggerType::Webhook,
            schedule: None,
            path: Some("studio/hooks".into()),
            method: Some("POST".into()),
            secret_env: Some("ROUTINE_WEBHOOK_SECRET".into()),
            response_mode: None,
        };
        binding.validate().unwrap();
        let encoded = serde_json::to_string(&binding).unwrap();
        assert!(encoded.contains("ROUTINE_WEBHOOK_SECRET"));
        assert!(!encoded.contains("sk-"));
    }
}
