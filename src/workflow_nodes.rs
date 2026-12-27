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
    /// What a webhook asks of its callers: sign-in, addresses, origins, raw body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<crate::webhook_options::WebhookOptions>,
}

impl TriggerBinding {
    pub fn validate(&self) -> Result<()> {
        if self.response_mode.is_some() && self.trigger_type != TriggerType::Webhook {
            return Err(Error::Invalid(
                "response_mode belongs to webhook triggers".into(),
            ));
        }
        match &self.options {
            Some(_) if self.trigger_type != TriggerType::Webhook => {
                return Err(Error::Invalid("options belong to webhook triggers".into()));
            }
            Some(options) => options.validate(self.secret_env.is_some())?,
            None => {}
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
    /// `*/N`: every Nth value counted from the field's first one, as one bit
    /// per value. Days and months start at 1, so `*/2` there is 1, 3, 5…
    Step(u64),
    Value(u32),
    /// A list or a range (`1,3`, `1-5`, `0-30/10`): one bit per value.
    Set(u64),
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
        let set = (min..=max)
            .step_by(step as usize)
            .fold(0u64, |set, item| set | (1 << item));
        return Ok(CronField::Step(set));
    }
    if value.contains([',', '-', '/']) {
        return parse_cron_set(value, min, max).map(CronField::Set);
    }
    let parsed: u32 = value
        .parse()
        .ok()
        // Sunday may be written 0 or 7.
        .map(|item| if max == 6 && item == 7 { 0 } else { item })
        .filter(|item| (*item >= min) && (*item <= max))
        .ok_or_else(|| Error::Invalid("invalid cron field".into()))?;
    Ok(CronField::Value(parsed))
}

/// `1,3`, `1-5` and `0-30/10`, as one bit per value.
fn parse_cron_set(value: &str, min: u32, max: u32) -> Result<u64> {
    let invalid = || Error::Invalid("invalid cron list or range".into());
    let number = |text: &str| -> Result<u32> {
        let plain = !text.is_empty() && text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit());
        text.parse()
            .ok()
            .filter(|item| plain && (min..=max).contains(item))
            .ok_or_else(invalid)
    };
    let mut set = 0u64;
    for part in value.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, number(step).ok().filter(|step| *step > 0)),
            None => (part, Some(1)),
        };
        let step = step.ok_or_else(invalid)?;
        let (first, last) = match range.split_once('-') {
            Some((first, last)) => (number(first)?, number(last)?),
            // A step needs a range to walk: `5/10` is not read.
            None if part.contains('/') => return Err(invalid()),
            None => (number(range)?, number(range)?),
        };
        if first > last {
            return Err(invalid());
        }
        for item in (first..=last).step_by(step as usize) {
            set |= 1 << item;
        }
    }
    Ok(set)
}

impl CronField {
    fn matches(&self, value: u32) -> bool {
        match self {
            Self::Any => true,
            Self::Value(expected) => value == *expected,
            Self::Step(set) | Self::Set(set) => value < 64 && set & (1 << value) != 0,
        }
    }

    /// A field written with a leading `*` names no particular values.
    fn open(&self) -> bool {
        matches!(self, Self::Any | Self::Step(_))
    }
}

impl CronSpec {
    /// The day rule of cron: when both the day of the month and the weekday
    /// name values, either one matching is enough (`0 9 13 * 5` is the 13th
    /// and every Friday). When one of them is open, the other decides.
    fn on_day(&self, day: u32, weekday: u32) -> bool {
        if self.day.open() || self.weekday.open() {
            self.day.matches(day) && self.weekday.matches(weekday)
        } else {
            self.day.matches(day) || self.weekday.matches(weekday)
        }
    }
}

/// How far ahead a fire time is looked for, in days. Eight years reach the
/// next 29 February from anywhere, also across a century without a leap year.
const CRON_HORIZON_DAYS: i64 = 8 * 366 + 1;

pub fn next_fire_ms(expression: &str, after_ms: i64) -> Result<i64> {
    match parse_schedule(expression)? {
        ScheduleSpec::IntervalMs(interval) => Ok(after_ms.saturating_add(interval)),
        ScheduleSpec::Cron(spec) => next_cron_ms(&spec, after_ms),
    }
}

fn next_cron_ms(spec: &CronSpec, after_ms: i64) -> Result<i64> {
    const DAY: i64 = 24 * 60;
    let start = after_ms.saturating_add(60_000).div_euclid(60_000);
    let first_day = start.div_euclid(DAY);
    // Days are tried one at a time, and minutes only within a day that fits:
    // a schedule years away costs a few thousand steps, not millions.
    for days in first_day..first_day.saturating_add(CRON_HORIZON_DAYS) {
        let (_, month, day) = civil_from_days(days);
        let weekday = (days + 4).rem_euclid(7) as u32; // 1970-01-01 was Thursday = 4
        if !spec.month.matches(month) || !spec.on_day(day, weekday) {
            continue;
        }
        let from = if days == first_day {
            start - first_day * DAY
        } else {
            0
        };
        for minute_of_day in from..DAY {
            if spec.hour.matches((minute_of_day / 60) as u32)
                && spec.minute.matches((minute_of_day % 60) as u32)
            {
                return Ok((days * DAY + minute_of_day).saturating_mul(60_000));
            }
        }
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
            options: None,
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
    fn cron_fields_take_lists_ranges_and_stepped_ranges() {
        const MINUTE: i64 = 60_000;
        const HOUR: i64 = 60 * MINUTE;
        const DAY: i64 = 24 * HOUR;
        // 1970-01-01 was a Thursday; 1970-01-05 the first Monday.
        let weekdays = "0 9 * * 1-5";
        assert_eq!(next_fire_ms(weekdays, 0).unwrap(), 9 * HOUR);
        assert_eq!(next_fire_ms(weekdays, 9 * HOUR).unwrap(), DAY + 9 * HOUR);
        // After Friday 09:00 the next fire is Monday, not Saturday.
        assert_eq!(
            next_fire_ms(weekdays, DAY + 9 * HOUR).unwrap(),
            4 * DAY + 9 * HOUR
        );
        assert_eq!(
            next_fire_ms("5 8 * * 1,3", 0).unwrap(),
            4 * DAY + 8 * HOUR + 5 * MINUTE
        );
        assert_eq!(
            next_fire_ms("5 8 * * 1,3", 5 * DAY).unwrap(),
            6 * DAY + 8 * HOUR + 5 * MINUTE
        );
        // Sunday is 0 or 7.
        assert_eq!(
            next_fire_ms("0 0 * * 7", 0).unwrap(),
            next_fire_ms("0 0 * * 0", 0).unwrap()
        );
        assert_eq!(next_fire_ms("0 0 * * 0", 0).unwrap(), 3 * DAY);
        let stepped = "0-30/10 6 * * *";
        let fires: Vec<i64> = (0..4)
            .scan(0, |after, _| {
                *after = next_fire_ms(stepped, *after).unwrap();
                Some(*after)
            })
            .collect();
        assert_eq!(
            fires,
            [
                6 * HOUR,
                6 * HOUR + 10 * MINUTE,
                6 * HOUR + 20 * MINUTE,
                6 * HOUR + 30 * MINUTE
            ]
        );
        assert_eq!(next_fire_ms("0 0 1,15 * *", DAY).unwrap(), 14 * DAY);
        // What was accepted before reads as before.
        assert_eq!(next_fire_ms("*/15 * * * *", 0).unwrap(), 15 * MINUTE);
        assert_eq!(
            next_fire_ms("30 6 * * *", 0).unwrap(),
            6 * HOUR + 30 * MINUTE
        );
        for refused in [
            "0 9 * * 1-8",
            "0 9 * * 5-1",
            "61,2 * * * *",
            "0 9 * * 1,,3",
            "0 9 * * -3",
            "5/10 * * * *",
            "0-30/0 * * * *",
            "0 9 * * mon-fri",
            "0 9 * * 1-5-6",
            "1,+2 * * * *",
            "0 25-26 * * *",
        ] {
            assert!(parse_schedule(refused).is_err(), "{refused}");
        }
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
            options: None,
        };
        binding.validate().unwrap();
        let encoded = serde_json::to_string(&binding).unwrap();
        assert!(encoded.contains("ROUTINE_WEBHOOK_SECRET"));
        assert!(!encoded.contains("sk-"));
    }

    #[test]
    fn cron_steps_count_from_the_first_value_and_days_follow_the_cron_rule() {
        const DAY: i64 = 86_400_000;
        // 2026-12-26 00:00 UTC, a Saturday.
        let start = 20_813 * DAY;
        assert_eq!(civil_from_days(20_813), (2026, 12, 26));
        // `*/2` in the day field is the 1st, 3rd, 5th… so the 27th comes next.
        assert_eq!(next_fire_ms("0 0 */2 * *", start).unwrap(), start + DAY);
        // `*/3` in the month field is January, April, July, October.
        let january = next_fire_ms("0 0 1 */3 *", start).unwrap();
        assert_eq!(civil_from_days(january / DAY), (2027, 1, 1));
        // The 13th or any Friday: the next one is Friday 1 January 2027.
        let either = next_fire_ms("0 9 13 * 5", start).unwrap();
        assert_eq!(civil_from_days(either / DAY), (2027, 1, 1));
        let then = next_fire_ms("0 9 13 * 5", either).unwrap();
        assert_eq!(civil_from_days(then / DAY), (2027, 1, 8));
        let thirteenth = next_fire_ms("0 9 13 * 5", then).unwrap();
        assert_eq!(civil_from_days(thirteenth / DAY), (2027, 1, 13));
        // An open weekday leaves the day of the month to decide alone.
        let only_day = next_fire_ms("0 9 13 * *", start).unwrap();
        assert_eq!(civil_from_days(only_day / DAY), (2027, 1, 13));
        // A fire time more than a year away is found, and found quickly.
        let leap = next_fire_ms("0 0 29 2 *", start).unwrap();
        assert_eq!(civil_from_days(leap / DAY), (2028, 2, 29));
        assert_eq!(
            civil_from_days(next_fire_ms("0 0 29 2 *", leap).unwrap() / DAY),
            (2032, 2, 29)
        );
        // A date that does not exist is refused, not searched for ever.
        assert!(next_fire_ms("0 0 31 2 *", start).is_err());
    }
}
