//! Schema-9 trigger and workspace-memory node bindings.
use crate::model::{Error, Node, NodeKind, Payload, Result, valid_id, valid_text};
use crate::model_providers::{contains_secret_material, valid_env_name};
use crate::schedule_phrases::parse_interval;
use crate::schedule_zone::Zone;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub const IR_VERSION: u32 = 9;
const MAX_SCHEDULE: usize = 160;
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

/// Mark the removal of one or more credential-shaped object keys without
/// overwriting an ordinary key supplied by the caller.
pub(crate) fn mark_redacted_keys(map: &mut Payload) {
    let mut marker = "[redacted-key]".to_owned();
    while map.contains_key(&marker) {
        marker.push('_');
    }
    map.insert(marker, json!("[redacted]"));
}

pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) if contains_secret_material(text) => json!("[redacted]"),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => {
            let mut clean = Payload::new();
            let mut removed = false;
            for (key, item) in map {
                if contains_secret_material(key) {
                    removed = true;
                } else {
                    clean.insert(key.clone(), redact_value(item));
                }
            }
            if removed {
                mark_redacted_keys(&mut clean);
            }
            Value::Object(clean)
        }
        other => other.clone(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduleSpec {
    IntervalMs(i64),
    /// One time and no other (`at:2027-01-05T09:00:00Z`), in milliseconds
    /// since 1970 UTC.
    Once(i64),
    /// One time and no other, a length of time after the line was set
    /// (`in:30m`), in milliseconds. The line alone does not say when that
    /// is: the time is kept where the line is kept, from the moment it was
    /// set there.
    After(i64),
    Cron(CronSpec),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSpec {
    /// The seconds of a minute it fires at: second 0 for a line of five
    /// fields, the first field of a line of six.
    second: CronField,
    minute: CronField,
    hour: CronField,
    day: CronDay,
    month: CronField,
    weekday: CronDay,
    years: Option<CronYears>,
    /// The clock the fields are read on.
    zone: Zone,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum CronDay {
    Field(CronField),
    Unspecified,
    LastDay(u32),
    NearWeekday(u32),
    LastWorkday,
    LastWeekday(u32),
    NthWeekday(u32, u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CronYears {
    first: i32,
    last: i32,
    step: i32,
}

pub fn parse_schedule(expression: &str) -> Result<ScheduleSpec> {
    let expression = expression.trim();
    if expression.is_empty() || expression.len() > MAX_SCHEDULE {
        return Err(Error::Invalid("invalid schedule expression".into()));
    }
    let (expression, jitter) = split_jitter(expression)?;
    let (zone, expression) = split_zone(expression)?;
    let canonical = crate::schedule_phrases::canonical(expression);
    let expression = canonical.as_ref();
    if jitter.is_some() && (expression.starts_with("in:") || expression.starts_with("at:")) {
        return Err(Error::Invalid(JITTER_ONCE.into()));
    }
    let interval = expression.starts_with("@every ") || expression.starts_with("interval:");
    if interval && zone.is_some() {
        return Err(Error::Invalid(
            "a time zone applies to a cron line, not to an interval".into(),
        ));
    }
    if let Some(rest) = expression.strip_prefix("in:") {
        if zone.is_some() {
            return Err(Error::Invalid(
                "a time zone applies to a cron line or to at:, not to a length of time".into(),
            ));
        }
        return parse_interval(rest.trim())
            .map(ScheduleSpec::After)
            .map_err(|_| Error::Invalid(AFTER_FORM.into()));
    }
    if let Some(rest) = expression.strip_prefix("at:") {
        return Ok(ScheduleSpec::Once(parse_once(rest.trim(), zone.as_ref())?));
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
    let expression = match expression {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@yearly" | "@annually" => "0 0 1 1 *",
        other => other,
    };
    let fields: Vec<&str> = expression.split_whitespace().collect();
    // Six and seven fields begin with seconds; the seventh, when present, is the year.
    let (second, fields, years) = match fields.as_slice() {
        [second, rest @ .., year] if rest.len() == 5 => (
            parse_cron_field(second, 0, 59)?,
            rest,
            parse_cron_years(year)?,
        ),
        [second, rest @ ..] if rest.len() == 5 => (parse_cron_field(second, 0, 59)?, rest, None),
        five if five.len() == 5 => (CronField::Value(0), five, None),
        _ => return Err(Error::Invalid(CRON_FORM.into())),
    };
    let day = parse_cron_day(fields[2])?;
    let weekday = parse_cron_weekday(fields[4])?;
    if day == CronDay::Unspecified && weekday == CronDay::Unspecified {
        return Err(Error::Invalid(
            "cron cannot leave both day fields unspecified".into(),
        ));
    }
    Ok(ScheduleSpec::Cron(CronSpec {
        second,
        minute: parse_cron_field(fields[0], 0, 59)?,
        hour: parse_cron_field(fields[1], 0, 23)?,
        day,
        month: parse_cron_field(&named(fields[3], &MONTHS, 1)?, 1, 12)?,
        weekday,
        years,
        zone: zone.unwrap_or(Zone::UTC),
    }))
}

/// What `jitter:` takes.
pub const JITTER_FORM: &str =
    "jitter: is written last, with a length of time such as 30s, 5m or 1h, from 1 second to 1 hour";

/// What a one-shot line with `jitter:` is told.
pub const JITTER_ONCE: &str = "jitter: applies to a schedule that repeats, not to at: or in:";

/// The longest `jitter:`. It bounds how many times of a line are looked at
/// to find the next one due.
const MAX_JITTER_MS: i64 = 3_600_000;

/// `0 9 * * * jitter:5m`: the line, and how much later each of its times
/// may run, in milliseconds. A line with no `jitter:` is given back whole.
pub fn split_jitter(expression: &str) -> Result<(&str, Option<i64>)> {
    let expression = expression.trim();
    let refused = || Error::Invalid(JITTER_FORM.into());
    let (line, length) = match expression.rsplit_once(char::is_whitespace) {
        Some((line, last)) if last.starts_with("jitter:") => {
            (line.trim_end(), &last["jitter:".len()..])
        }
        _ => (expression, ""),
    };
    // Written anywhere but last, or twice, it would be read as part of the line.
    if line
        .split_whitespace()
        .any(|word| word.starts_with("jitter:"))
    {
        return Err(refused());
    }
    if line.len() == expression.len() {
        return Ok((expression, None));
    }
    let length = parse_interval(length)
        .ok()
        .filter(|length| *length <= MAX_JITTER_MS)
        .ok_or_else(refused)?;
    Ok((line, Some(length)))
}

/// The `jitter:` of a line in milliseconds; none for a line without one or
/// one that does not read.
pub fn jitter_ms(expression: &str) -> Option<i64> {
    split_jitter(expression).ok().and_then(|(_, jitter)| jitter)
}

/// How much later than `slot_ms` the schedule kept under `key` runs that
/// time: whole seconds from none up to `jitter_ms`. It is worked out from
/// the two and nothing else, so the same schedule gives the same answer for
/// the same time after a restart or a save, and two schedules written alike
/// give different ones.
pub fn jitter_offset_ms(key: &str, slot_ms: i64, jitter_ms: i64) -> i64 {
    let mut hasher = Sha256::new();
    hasher.update(key.as_bytes());
    hasher.update([0]);
    hasher.update(slot_ms.to_be_bytes());
    let digest = hasher.finalize();
    let drawn = u64::from_be_bytes(digest[..8].try_into().expect("eight bytes of a digest"));
    let seconds = (jitter_ms / 1_000).max(0) as u64;
    (drawn % (seconds + 1)) as i64 * 1_000
}

/// What a line that is none of the schedule forms is told.
pub const CRON_FORM: &str = "schedule must be `@every 15m`, `interval:60`, `@daily`, `every monday 9am`, `in 1h30m` or a cron expression of 5 fields (or 6, with the seconds first), with `TZ=zone` before a clock-based line for a time zone. A seventh field specifies the year";

/// `TZ=America/Sao_Paulo 0 9 * * *` (also `CRON_TZ=`): the zone and the rest.
/// What `next_fire_ms` says of a one-shot time that is not ahead any more.
pub const ONCE_PASSED: &str = "the one-shot time has passed";

/// What `in:` takes.
pub const AFTER_FORM: &str =
    "in: needs a length of time such as 30m or 1h30m, from 1 second to 365 days";

/// What `next_fire_ms` says of `in:`: when it fires is counted from when the
/// line was set, which the line does not carry.
pub const AFTER_HAS_NO_NEXT: &str =
    "a time counted from when the line was set has no next time of its own";

/// Whether a schedule is one time and no other. A line that does not read
/// as a schedule is not.
pub fn fires_once(expression: &str) -> bool {
    matches!(
        parse_schedule(expression),
        Ok(ScheduleSpec::Once(_) | ScheduleSpec::After(_))
    )
}

/// The length of `in:30m` in milliseconds; none for any other line.
pub fn relative_ms(expression: &str) -> Option<i64> {
    match parse_schedule(expression) {
        Ok(ScheduleSpec::After(length)) => Some(length),
        _ => None,
    }
}

/// Aliases of an existing one-shot must retain its original deadline or receipt.
pub(crate) fn same_one_shot_schedule(previous: Option<&str>, expression: &str) -> bool {
    previous.is_some_and(|previous| {
        if previous == expression {
            return true;
        }
        let Ok(next) = parse_schedule(expression) else {
            return false;
        };
        matches!(next, ScheduleSpec::Once(_) | ScheduleSpec::After(_))
            && parse_schedule(previous).is_ok_and(|old| old == next)
    })
}

/// When a one-shot line that has no time ahead of its own is due, where the
/// line is kept. `kept` is what stands there for this same line while it is
/// on: its time, or none once it has fired. A line that was not there, or
/// was off, starts anew: `in:` counts from `now`, and `at:` behind has
/// nothing ahead.
pub fn one_shot_due(expression: &str, kept: Option<Option<i64>>, now: i64) -> Option<i64> {
    match kept {
        Some(due) => due,
        None => relative_ms(expression).map(|length| now.saturating_add(length)),
    }
}

/// Reads the time of `at:`: a date and a time of day, with an offset
/// (`2027-01-05T09:00:00Z`, `2027-01-05T09:00-03:00`), or without one and
/// then on the clock of the zone written before it (`TZ=America/Sao_Paulo
/// at:2027-01-05T09:00`) or on UTC.
///
/// A local time the zone's clock skips (the hour lost when it is set
/// forward) is read with the offset of before the change, so it lands after
/// it; one that comes twice is the first of the two.
fn parse_once(text: &str, zone: Option<&Zone>) -> Result<i64> {
    let refused = || {
        Error::Invalid(
            "at: needs a date and a time such as 2027-01-05T09:00:00Z or 2027-01-05T09:00-03:00"
                .into(),
        )
    };
    // The date is ten characters; a time of day is at least `T09:00`.
    let clock = text
        .get(10..)
        .filter(|clock| clock.len() >= 6)
        .ok_or_else(refused)?;
    let has_offset = clock.contains(['Z', 'z', '+', '-']);
    let moment = crate::datetime::parse_text(text).ok_or_else(refused)?;
    let at = match zone {
        Some(_) if has_offset => {
            return Err(Error::Invalid(
                "a one-shot time is written with an offset or after a time zone, not both".into(),
            ));
        }
        Some(zone) => {
            // Read as UTC, the text gives the zone's own clock. The offset
            // is the one of a day before or of a day after: the instant
            // that shows this clock, the earlier one if both do, and if
            // neither does (a skipped hour) the later one.
            let local = moment.millis.div_euclid(1_000);
            let tried =
                [local - DAY_S, local + DAY_S].map(|near| local - i64::from(zone.offset_at(near)));
            let utc = tried
                .into_iter()
                .filter(|at| at + i64::from(zone.offset_at(*at)) == local)
                .min()
                .unwrap_or(tried[0].max(tried[1]));
            moment.millis - (local - utc) * 1_000
        }
        None => moment.millis,
    };
    if !(-MAX_INSTANT_MS..=MAX_INSTANT_MS).contains(&at) {
        return Err(refused());
    }
    Ok(at)
}

fn split_zone(expression: &str) -> Result<(Option<Zone>, &str)> {
    let Some(rest) = expression
        .strip_prefix("CRON_TZ=")
        .or_else(|| expression.strip_prefix("TZ="))
    else {
        return Ok((None, expression));
    };
    let (name, rest) = rest
        .split_once(char::is_whitespace)
        .ok_or_else(|| Error::Invalid("a schedule must follow the time zone".into()))?;
    Ok((Some(crate::schedule_zone::zone(name)?), rest.trim_start()))
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

/// Writes the names of a month or weekday field as numbers: `MON-FRI` is
/// `1-5`, `JAN,JUL` is `1,7`. A step (`/2`) is a number and is left as it is.
fn named(field: &str, names: &[&str], first: usize) -> Result<String> {
    if !field.bytes().any(|byte| byte.is_ascii_alphabetic()) {
        return Ok(field.to_owned());
    }
    let one = |text: &str| -> Result<String> {
        if !text.bytes().all(|byte| byte.is_ascii_alphabetic()) {
            return Ok(text.to_owned());
        }
        names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(text))
            .map(|index| (index + first).to_string())
            .ok_or_else(|| Error::Invalid(format!("`{text}` is not a month or weekday name")))
    };
    let mut written = Vec::new();
    for part in field.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, Some(step)),
            None => (part, None),
        };
        let mut text = match range.split_once('-') {
            Some((from, to)) => format!("{}-{}", one(from)?, one(to)?),
            None => one(range)?,
        };
        if let Some(step) = step {
            text = format!("{text}/{step}");
        }
        written.push(text);
    }
    Ok(written.join(","))
}

fn parse_cron_day(text: &str) -> Result<CronDay> {
    let upper = text.to_ascii_uppercase();
    match upper.as_str() {
        "?" => Ok(CronDay::Unspecified),
        "L" => Ok(CronDay::LastDay(0)),
        "LW" => Ok(CronDay::LastWorkday),
        _ => {
            if let Some(offset) = upper.strip_prefix("L-") {
                return offset
                    .parse::<u32>()
                    .ok()
                    .filter(|day| *day <= 30)
                    .map(CronDay::LastDay)
                    .ok_or_else(|| {
                        Error::Invalid("cron L- requires an offset from 0 to 30".into())
                    });
            }
            if let Some(day) = upper.strip_suffix('W') {
                return day
                    .parse::<u32>()
                    .ok()
                    .filter(|day| (1..=31).contains(day))
                    .map(CronDay::NearWeekday)
                    .ok_or_else(|| Error::Invalid("cron W requires a day from 1 to 31".into()));
            }
            parse_cron_field(text, 1, 31).map(CronDay::Field)
        }
    }
}

fn parse_cron_weekday(text: &str) -> Result<CronDay> {
    let upper = text.to_ascii_uppercase();
    let single = |value: &str| -> Result<u32> {
        match parse_cron_field(&named(value, &WEEKDAYS, 0)?, 0, 6)? {
            CronField::Value(day) => Ok(day),
            _ => Err(Error::Invalid(
                "cron L and # require a single weekday".into(),
            )),
        }
    };
    if text == "?" {
        return Ok(CronDay::Unspecified);
    }
    if let Some((day, position)) = upper.split_once('#') {
        let position = position
            .parse::<u32>()
            .ok()
            .filter(|position| (1..=5).contains(position))
            .ok_or_else(|| Error::Invalid("cron # requires an occurrence from 1 to 5".into()))?;
        return Ok(CronDay::NthWeekday(single(day)?, position));
    }
    if let Some(day) = upper.strip_suffix('L') {
        return single(day).map(CronDay::LastWeekday);
    }
    parse_cron_field(&named(text, &WEEKDAYS, 0)?, 0, 6).map(CronDay::Field)
}

fn parse_cron_years(text: &str) -> Result<Option<CronYears>> {
    if text == "*" {
        return Ok(None);
    }
    let invalid = || {
        Error::Invalid(
            "cron year must be 1970 to 2199, a year range with an optional step, or *".into(),
        )
    };
    let parse = |year: &str| {
        year.parse::<i32>()
            .ok()
            .filter(|year| (1970..=2199).contains(year))
            .ok_or_else(invalid)
    };
    let (span, step) = match text.split_once('/') {
        Some((range, step)) if range.contains('-') => {
            let step = step
                .parse::<i32>()
                .ok()
                .filter(|step| (1..=230).contains(step))
                .ok_or_else(invalid)?;
            (range, step)
        }
        Some(_) => return Err(invalid()),
        None => (text, 1),
    };
    let (first, last) = if let Some((first, last)) = span.split_once('-') {
        (parse(first)?, parse(last)?)
    } else {
        let year = parse(span)?;
        (year, year)
    };
    if last < first {
        return Err(invalid());
    }
    Ok(Some(CronYears { first, last, step }))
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

fn nearest_weekday(day: u32, weekday: u32, last: u32) -> u32 {
    match weekday {
        6 if day == 1 => 3,
        6 => day - 1,
        0 if day == last => day - 2,
        0 => day + 1,
        _ => day,
    }
}

impl CronDay {
    fn open(&self) -> bool {
        match self {
            Self::Unspecified => true,
            Self::Field(field) => field.open(),
            _ => false,
        }
    }

    fn matches(&self, day: u32, weekday: u32, last: u32, weekday_field: bool) -> bool {
        let weekday_of =
            |target| (i64::from(weekday) + i64::from(target) - i64::from(day)).rem_euclid(7) as u32;
        match self {
            Self::Field(field) => field.matches(if weekday_field { weekday } else { day }),
            Self::Unspecified => true,
            Self::LastDay(offset) => last.checked_sub(*offset) == Some(day),
            Self::NearWeekday(target) => {
                *target <= last && nearest_weekday(*target, weekday_of(*target), last) == day
            }
            Self::LastWorkday => nearest_weekday(last, weekday_of(last), last) == day,
            Self::LastWeekday(wanted) => *wanted == weekday && day + 7 > last,
            Self::NthWeekday(wanted, occurrence) => {
                *wanted == weekday && 1 + (day - 1) / 7 == *occurrence
            }
        }
    }
}

impl CronSpec {
    /// The day rule of cron: when both the day of the month and the weekday
    /// name values, either one matching is enough (`0 9 13 * 5` is the 13th
    /// and every Friday). When one of them is open, the other decides.
    fn on_day(&self, day: u32, weekday: u32, last: u32) -> bool {
        let date_matches = self.day.matches(day, weekday, last, false);
        let weekday_matches = self.weekday.matches(day, weekday, last, true);
        if self.day.open() || self.weekday.open() {
            date_matches && weekday_matches
        } else {
            date_matches || weekday_matches
        }
    }

    /// Whether the month and the day fields take this day, counted from 1970.
    fn on_date(&self, days: i64) -> bool {
        let (year, month, day) = civil_from_days(days);
        let weekday = (days + 4).rem_euclid(7) as u32; // 1970-01-01 was Thursday = 4
        self.years.as_ref().is_none_or(|range| {
            (range.first..=range.last).contains(&year) && (year - range.first) % range.step == 0
        }) && self.month.matches(month)
            && self.on_day(
                day,
                weekday,
                crate::datetime::days_in_month(i64::from(year), month),
            )
    }

    /// Whether every field takes this second of the zone's own clock.
    fn at_local(&self, local: i64) -> bool {
        let second = local.rem_euclid(DAY_S);
        second % 60 == 0
            && self.hour.matches((second / 3_600) as u32)
            && self.minute.matches((second % 3_600 / 60) as u32)
            && self.on_date(local.div_euclid(DAY_S))
    }

    /// The first second the line names in a minute, from `from` on.
    fn second_from(&self, from: i64) -> Option<i64> {
        (from.max(0)..60).find(|second| self.second.matches(*second as u32))
    }

    /// A line whose hour or minute starts with `*` follows the hours that
    /// pass; any other names times of day.
    fn wild(&self) -> bool {
        self.hour.open() || self.minute.open()
    }

    /// The first fire time from `start` on a day whose clock keeps one offset.
    fn on_steady_day(&self, days: i64, offset: i64, start: i64) -> Option<i64> {
        let midnight = days * DAY_S - offset;
        let from = (start - midnight).max(0).div_euclid(60);
        (from..DAY_S / 60)
            .find(|minute| {
                self.hour.matches((minute / 60) as u32) && self.minute.matches((minute % 60) as u32)
            })
            .map(|minute| midnight + minute * 60)
    }

    /// The first fire time from `start`, minute by minute, where the clock is
    /// changed between `from` and `to`. A time of day the clock skips runs
    /// once, at the change; one the clock shows twice runs the first time.
    fn across_a_change(&self, from: i64, to: i64, start: i64) -> Option<i64> {
        let mut at = from.max(start);
        let mut before = i64::from(self.zone.offset_at(at - 60));
        while at < to {
            let offset = i64::from(self.zone.offset_at(at));
            if offset > before && !self.wild() {
                let skipped = (at + before..at + offset).step_by(60);
                if skipped.into_iter().any(|local| self.at_local(local)) {
                    return Some(at);
                }
            }
            // Offsets are whole minutes, except in the distant past: there the
            // minute of the zone's clock begins a few seconds into this one.
            let begins = at + (-(at + offset)).rem_euclid(60);
            if self.at_local(begins + offset) && (self.wild() || !self.shown_before(begins, offset))
            {
                return Some(begins);
            }
            before = offset;
            at += 60;
        }
        None
    }

    /// Whether the clock already showed, before a change back, the time it
    /// shows at `at`.
    fn shown_before(&self, at: i64, offset: i64) -> bool {
        // No zone sets its clock back by more than this.
        let earlier = i64::from(self.zone.offset_at(at - 3 * 3_600));
        earlier > offset && i64::from(self.zone.offset_at(at - (earlier - offset))) == earlier
    }
}

const DAY_S: i64 = 86_400;

/// How far ahead a fire time is looked for, in days. Eight years reach the
/// next 29 February from anywhere, also across a century without a leap year.
const CRON_HORIZON_DAYS: i64 = 8 * 366 + 1;
const CRON_EXHAUSTED: &str = "cron expression has no upcoming fire time";

pub fn next_fire_ms(expression: &str, after_ms: i64) -> Result<i64> {
    match parse_schedule(expression)? {
        ScheduleSpec::IntervalMs(interval) => Ok(after_ms.saturating_add(interval)),
        ScheduleSpec::Once(at) if at > after_ms => Ok(at),
        ScheduleSpec::Once(_) => Err(Error::Invalid(ONCE_PASSED.into())),
        ScheduleSpec::After(_) => Err(Error::Invalid(AFTER_HAS_NO_NEXT.into())),
        ScheduleSpec::Cron(spec) => next_cron_ms(&spec, after_ms),
    }
}

/// When the schedule kept under `key` is next due after `after_ms`: its
/// next time, moved later by its `jitter:` if it has one.
///
/// With a jitter the answer is the earliest of the line's times, each moved
/// by its own amount, that falls after `after_ms`. It is worked out from the
/// line, the key and `after_ms` alone: asked again at any moment before that
/// time (a save, a restart), it says the same, and asked at that time it
/// says the one after. An interval has no times of its own: its wait is
/// counted from `after_ms` and lengthened.
pub fn next_due_ms(key: &str, expression: &str, after_ms: i64) -> Result<i64> {
    let (line, jitter) = split_jitter(expression)?;
    let Some(jitter) = jitter else {
        return next_fire_ms(line, after_ms);
    };
    match parse_schedule(expression)? {
        ScheduleSpec::IntervalMs(interval) => {
            let slot = after_ms.saturating_add(interval);
            Ok(slot.saturating_add(jitter_offset_ms(key, slot, jitter)))
        }
        ScheduleSpec::Cron(spec) => {
            // A time up to one jitter behind may still be ahead once moved,
            // and none later than the first one ahead plus one jitter can
            // come before that one.
            let next = match next_cron_ms(&spec, after_ms) {
                Ok(slot) => slot,
                Err(_) if spec.years.is_some() => after_ms,
                Err(error) => return Err(error),
            };
            let last = next.saturating_add(jitter);
            let mut cursor = after_ms.saturating_sub(jitter).saturating_sub(1);
            let mut due: Option<i64> = None;
            while let Ok(slot) = next_cron_ms(&spec, cursor) {
                if slot > last {
                    break;
                }
                let moved = slot.saturating_add(jitter_offset_ms(key, slot, jitter));
                if moved > after_ms && due.is_none_or(|found| moved < found) {
                    due = Some(moved);
                }
                cursor = slot;
            }
            due.ok_or_else(|| Error::Invalid(CRON_EXHAUSTED.into()))
        }
        // `parse_schedule` refuses a jitter on a line that fires once.
        ScheduleSpec::Once(_) | ScheduleSpec::After(_) => Err(Error::Invalid(JITTER_ONCE.into())),
    }
}

/// `next_due_ms`, with none for a one-shot time that is not ahead any more.
pub fn upcoming_due_ms(key: &str, expression: &str, after_ms: i64) -> Result<Option<i64>> {
    match jitter_ms(expression) {
        Some(_) => match next_due_ms(key, expression, after_ms) {
            Ok(next) => Ok(Some(next)),
            Err(error) if finite_cron_exhausted(expression, &error) => Ok(None),
            Err(error) => Err(error),
        },
        None => upcoming_fire_ms(expression, after_ms),
    }
}

/// The next time a schedule fires after `after_ms`; none for a one-shot
/// time that is not ahead any more, which is a schedule that has nothing
/// left to do and not a mistake.
pub fn upcoming_fire_ms(expression: &str, after_ms: i64) -> Result<Option<i64>> {
    match next_fire_ms(expression, after_ms) {
        Ok(next) => Ok(Some(next)),
        Err(_) if fires_once(expression) => Ok(None),
        Err(error) if finite_cron_exhausted(expression, &error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn finite_cron_exhausted(expression: &str, error: &Error) -> bool {
    matches!(error, Error::Invalid(reason) if reason == CRON_EXHAUSTED)
        && matches!(parse_schedule(expression), Ok(ScheduleSpec::Cron(spec)) if spec.years.is_some())
}

fn next_cron_ms(spec: &CronSpec, after_ms: i64) -> Result<i64> {
    // A line without a seconds field, or with 0 there, fires as a minute begins.
    if spec.second == CronField::Value(0) {
        return next_cron_minute_ms(spec, after_ms);
    }
    // The first whole second after.
    let start = after_ms
        .clamp(-MAX_INSTANT_MS, MAX_INSTANT_MS)
        .saturating_add(1_000)
        .div_euclid(1_000);
    // A minute that began less than sixty seconds before may still hold a
    // second that is ahead; the one before it cannot.
    let mut cursor = (start - 60) * 1_000;
    for _ in 0..4 {
        let minute = next_cron_minute_ms(spec, cursor)?;
        if let Some(second) = spec.second_from(start - minute.div_euclid(1_000)) {
            return Ok(minute.saturating_add(second * 1_000));
        }
        cursor = minute;
    }
    Err(Error::Invalid(CRON_EXHAUSTED.into()))
}

/// The beginning of the first minute after `after_ms` that the line's minute,
/// hour, day, month and weekday take.
fn next_cron_minute_ms(spec: &CronSpec, after_ms: i64) -> Result<i64> {
    /// Further than any zone is from UTC, with room for a change of offset.
    const REACH: i64 = 18 * 3_600;
    // The first whole minute after, in seconds.
    let start = after_ms
        .clamp(-MAX_INSTANT_MS, MAX_INSTANT_MS)
        .saturating_add(60_000)
        .div_euclid(60_000)
        * 60;
    // A day early: where the clock was set back, a day's last hour comes twice.
    let first_day = (start + i64::from(spec.zone.offset_at(start))).div_euclid(DAY_S) - 1;
    let (first_day, last_day) =
        spec.years
            .as_ref()
            .map_or((first_day, first_day + CRON_HORIZON_DAYS), |years| {
                (
                    first_day.max(crate::datetime::days_from_civil(
                        i64::from(years.first),
                        1,
                        1,
                    )),
                    crate::datetime::days_from_civil(i64::from(years.last), 12, 31),
                )
            });
    // Days are tried one at a time, and minutes only within a day that fits:
    // a schedule years away costs a few thousand steps, not millions.
    for days in first_day..=last_day {
        if !spec.on_date(days) {
            continue;
        }
        let (from, to) = (days * DAY_S - REACH, (days + 1) * DAY_S + REACH);
        let offset = i64::from(spec.zone.offset_at(from));
        let found = if offset == i64::from(spec.zone.offset_at(to)) && offset % 60 == 0 {
            spec.on_steady_day(days, offset, start)
        } else {
            spec.across_a_change(from, to, start)
        };
        if let Some(found) = found {
            return Ok(found.saturating_mul(1_000));
        }
    }
    Err(Error::Invalid(CRON_EXHAUSTED.into()))
}

/// Past any time a schedule is asked about (the year 9999 and its mirror).
const MAX_INSTANT_MS: i64 = 253_402_300_800_000;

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
    fn redaction_removes_credential_shaped_keys_without_overwriting_clean_keys() {
        let key = format!("{}{}", "sk-", "p6Q7".repeat(6));
        let input = json!({"nested": [{(key.clone()): "private", "[redacted-key]": "keep",
                                      "ordinary": {"token": "a value"}}]});
        let result = redact_value(&input);
        let item = &result["nested"][0];
        assert_eq!(item["[redacted-key]"], "keep");
        assert_eq!(item["[redacted-key]_"], "[redacted]");
        assert_eq!(item["ordinary"]["token"], "a value");
        assert!(!result.to_string().contains(&key));
        assert!(!result.to_string().contains("private"));
        let result = crate::workflow_resilience::redact_output(input);
        assert_eq!(result["nested"][0]["[redacted-key]"], "keep");
        assert_eq!(result["nested"][0]["[redacted-key]_"], "[redacted]");
        assert_eq!(result["nested"][0]["ordinary"]["token"], "[redacted]");
        assert!(!result.to_string().contains(&key));
    }

    #[test]
    fn a_length_of_time_fires_once_counted_from_when_it_is_set() {
        for (line, length) in [
            ("in:1s", 1_000),
            ("in:90s", 90_000),
            ("in:1h30m", 5_400_000),
            ("in:30m", 1_800_000),
            ("in: 2h", 7_200_000),
            (" in:1d ", 86_400_000),
            ("in:365d", 31_536_000_000),
        ] {
            assert_eq!(
                parse_schedule(line).unwrap(),
                ScheduleSpec::After(length),
                "{line}"
            );
            assert_eq!(relative_ms(line), Some(length), "{line}");
            assert!(fires_once(line), "{line}");
            // The line does not say when: nothing is ahead by the line alone.
            for after in [0, 1_700_000_000_000] {
                assert_eq!(
                    next_fire_ms(line, after).unwrap_err().to_string(),
                    Error::Invalid(AFTER_HAS_NO_NEXT.into()).to_string()
                );
                assert_eq!(upcoming_fire_ms(line, after).unwrap(), None);
            }
        }
        for bad in [
            "in:",
            "in:soon",
            "in:30",
            "in:0m",
            "in:-5m",
            "in:1w",
            "in:366d",
            "in:30m1h",
            "in:1h2h",
            "in:30m and more",
            "in:1.5h",
            "in:m",
            "in:30 m",
            "in:99999999999999999999d",
        ] {
            assert_eq!(
                parse_schedule(bad).unwrap_err().to_string(),
                Error::Invalid(AFTER_FORM.into()).to_string(),
                "{bad}"
            );
            assert_eq!(relative_ms(bad), None, "{bad}");
            assert!(!fires_once(bad), "{bad}");
        }
        for zoned in [
            "TZ=America/Sao_Paulo in:30m",
            "CRON_TZ=UTC in:30m",
            "TZ=-03:00 in:1h",
        ] {
            assert_eq!(
                parse_schedule(zoned).unwrap_err().to_string(),
                Error::Invalid(
                    "a time zone applies to a cron line or to at:, not to a length of time".into()
                )
                .to_string(),
                "{zoned}"
            );
        }
        // No other line is a length of time.
        for other in [
            "@every 30m",
            "interval:1800",
            "at:2031-03-10T12:00:00Z",
            "0 9 * * *",
            "in",
        ] {
            assert_eq!(relative_ms(other), None, "{other}");
        }
    }

    #[test]
    fn a_one_shot_line_is_due_as_it_stands_where_it_is_kept() {
        // A line that is new where it is kept, or was off: counted from now.
        assert_eq!(one_shot_due("in:30m", None, 1_000), Some(1_801_000));
        assert_eq!(one_shot_due("in:1s", None, i64::MAX), Some(i64::MAX));
        // The same line, kept and on: as it stands, waiting or fired.
        assert_eq!(one_shot_due("in:30m", Some(Some(77)), 1_000), Some(77));
        assert_eq!(one_shot_due("in:30m", Some(None), 1_000), None);
        // A date that is behind has nothing ahead unless it still waits.
        let behind = "at:2020-01-01T00:00:00Z";
        assert_eq!(one_shot_due(behind, None, 1_000), None);
        assert_eq!(one_shot_due(behind, Some(Some(55)), 1_000), Some(55));
        assert_eq!(one_shot_due(behind, Some(None), 1_000), None);
    }

    #[test]
    fn a_one_shot_time_fires_once() {
        let at = utc_ms(2027, 1, 5, 9, 0);
        for written in [
            "at:2027-01-05T09:00:00Z",
            "at: 2027-01-05T09:00Z",
            "at:2027-01-05 09:00",
            "at:2027-01-05T06:00-03:00",
            "at:2027-01-05T14:30:00.000+05:30",
            "TZ=America/Sao_Paulo at:2027-01-05T06:00",
            "CRON_TZ=-03:00 at:2027-01-05T06:00:00",
            "TZ=UTC at:2027-01-05T09:00",
        ] {
            assert_eq!(
                parse_schedule(written).unwrap(),
                ScheduleSpec::Once(at),
                "{written}"
            );
            assert!(fires_once(written));
        }
        // Ahead of it the time is next; at it and after it nothing is.
        let line = "at:2027-01-05T09:00:00Z";
        assert_eq!(next_fire_ms(line, 0).unwrap(), at);
        assert_eq!(next_fire_ms(line, at - 1).unwrap(), at);
        for after in [at, at + 1, i64::MAX] {
            assert_eq!(
                next_fire_ms(line, after).unwrap_err().to_string(),
                ONCE_PASSED
            );
            assert_eq!(upcoming_fire_ms(line, after).unwrap(), None);
        }
        assert_eq!(upcoming_fire_ms(line, i64::MIN).unwrap(), Some(at));
        // Other schedules always have a next time, and a line that is no schedule is still refused.
        assert!(!fires_once("@every 15m") && !fires_once("0 9 * * *") && !fires_once("at:soon"));
        assert!(upcoming_fire_ms("0 9 * * *", at).unwrap().is_some());
        assert!(upcoming_fire_ms("at:soon", 0).is_err());
        assert!(upcoming_fire_ms("0 0 31 2 *", 0).is_err());
    }

    #[test]
    fn a_one_shot_time_is_a_whole_date_and_time() {
        for refused in [
            "at:",
            "at:soon",
            "at:2027-01-05",
            "at:2027-01-05T09",
            "at:2027-02-30T09:00:00Z",
            "at:2027-01-05T24:00:00Z",
            "at:2027-01-05T09:00:00+25:00",
            "at:09:00",
            "at:1798970400",
            "at:2027-01-05T09:00:00Z and more",
            "TZ=America/Sao_Paulo at:2027-01-05T06:00-03:00",
            "TZ=America/Sao_Paulo at:2027-01-05T09:00Z",
            "TZ=Nowhere/Missing at:2027-01-05T09:00",
        ] {
            assert!(parse_schedule(refused).is_err(), "{refused}");
        }
        assert!(
            parse_schedule("TZ=UTC at:2027-01-05T09:00Z")
                .unwrap_err()
                .to_string()
                .contains("not both")
        );
    }

    #[test]
    fn a_one_shot_time_on_a_clock_that_changes() {
        let once = |written: &str| match parse_schedule(written).unwrap() {
            ScheduleSpec::Once(at) => at,
            other => panic!("{other:?}"),
        };
        // New York, 2027: forward on 14 March (02:00 is 03:00), back on 7 November.
        let ny = |clock: &str| once(&format!("TZ=America/New_York at:{clock}"));
        assert_eq!(ny("2027-03-14T01:30"), utc_ms(2027, 3, 14, 6, 30));
        assert_eq!(ny("2027-03-14T03:30"), utc_ms(2027, 3, 14, 7, 30));
        // 02:30 is skipped that day: read as before the change, it is 03:30 after it.
        assert_eq!(ny("2027-03-14T02:30"), utc_ms(2027, 3, 14, 7, 30));
        // 01:30 comes twice on 7 November: the first of the two.
        assert_eq!(ny("2027-11-07T01:30"), utc_ms(2027, 11, 7, 5, 30));
        assert_eq!(ny("2027-11-07T00:30"), utc_ms(2027, 11, 7, 4, 30));
        assert_eq!(ny("2027-11-07T02:30"), utc_ms(2027, 11, 7, 7, 30));
        // East of UTC the same rules hold. Sydney, 2027: forward on 3 October, back on 4 April.
        let sydney = |clock: &str| once(&format!("TZ=Australia/Sydney at:{clock}"));
        assert_eq!(sydney("2027-10-03T02:30"), utc_ms(2027, 10, 2, 16, 30));
        assert_eq!(sydney("2027-10-03T01:30"), utc_ms(2027, 10, 2, 15, 30));
        assert_eq!(sydney("2027-04-04T02:30"), utc_ms(2027, 4, 3, 15, 30));
        assert_eq!(sydney("2027-07-01T09:00"), utc_ms(2027, 6, 30, 23, 0));
    }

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
            "0 9 * * mon-fr",
            "0 9 mon * *",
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

    #[test]
    fn cron_calendar_rules_use_local_dates_and_bounded_years() {
        let millis = |text| crate::datetime::parse_text(text).unwrap().millis;
        for (rule, from, expected) in [
            ("0 9 L FEB ?", "2028-02-01T00:00Z", "2028-02-29T09:00Z"),
            ("0 9 L-2 FEB ?", "2028-02-01T00:00Z", "2028-02-27T09:00Z"),
            ("0 9 1W MAY ?", "2027-05-01T00:00Z", "2027-05-03T09:00Z"),
            ("0 9 31W OCT ?", "2027-10-01T00:00Z", "2027-10-29T09:00Z"),
            ("0 9 LW JUL ?", "2027-07-01T00:00Z", "2027-07-30T09:00Z"),
            ("0 9 ? JAN MON#2", "2027-01-01T00:00Z", "2027-01-11T09:00Z"),
            ("0 9 ? FEB FRIL", "2027-02-01T00:00Z", "2027-02-26T09:00Z"),
            (
                "0 0 9 ? JAN MON#2 2031",
                "2027-01-01T00:00Z",
                "2031-01-13T09:00Z",
            ),
            (
                "30 0 9 1 JAN ? 2027-2033/2",
                "2027-01-01T09:00:30Z",
                "2029-01-01T09:00:30Z",
            ),
            (
                "TZ=America/New_York 0 2 ? MAR SUN#2",
                "2027-03-01T00:00Z",
                "2027-03-14T07:00Z",
            ),
            (
                "TZ=America/New_York 0 1 ? NOV SUN#1",
                "2027-11-01T00:00Z",
                "2027-11-07T05:00Z",
            ),
        ] {
            assert_eq!(
                next_fire_ms(rule, millis(from)).unwrap(),
                millis(expected),
                "{rule}"
            );
        }
        let line = "0 0 9 L DEC ? 2027";
        let slot = millis("2027-12-31T09:00Z");
        assert_eq!(upcoming_fire_ms(line, slot).unwrap(), None);
        let spread = format!("{line} jitter:5m");
        let key = (0..20)
            .map(|n| format!("final-slot-{n}"))
            .find(|key| jitter_offset_ms(key, slot, 300_000) > 0)
            .unwrap();
        let moved = slot + jitter_offset_ms(&key, slot, 300_000);
        assert_eq!(upcoming_due_ms(&key, &spread, slot).unwrap(), Some(moved));
        assert_eq!(upcoming_due_ms(&key, &spread, moved).unwrap(), None);
        for bad in [
            "0 9 ? * ?",
            "0 9 L-31 * ?",
            "0 9 0W * ?",
            "0 9 ? * MON#0",
            "0 9 ? * MON#6",
            "0 0 9 L DEC ? 2029-2027",
            "0 0 9 L DEC ? 2200",
        ] {
            assert!(parse_schedule(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names_and_shortcuts_read_as_the_numbers_they_stand_for() {
        for (written, numbers) in [
            ("0 9 * * MON-FRI", "0 9 * * 1-5"),
            ("0 9 * * mon,Wed,FRI", "0 9 * * 1,3,5"),
            ("0 9 * * sun", "0 9 * * 0"),
            ("0 0 1 JAN,JUL *", "0 0 1 1,7 *"),
            ("0 0 1 jan-mar/2 *", "0 0 1 1-3/2 *"),
            ("0 0 * dec sat", "0 0 * 12 6"),
            ("@hourly", "0 * * * *"),
            ("@daily", "0 0 * * *"),
            ("@midnight", "0 0 * * *"),
            ("@weekly", "0 0 * * 0"),
            ("@monthly", "0 0 1 * *"),
            ("@yearly", "0 0 1 1 *"),
            ("@annually", "0 0 1 1 *"),
        ] {
            assert_eq!(
                parse_schedule(written).unwrap(),
                parse_schedule(numbers).unwrap(),
                "{written}"
            );
        }
        for refused in [
            "@fortnightly",
            "0 9 * * funday",
            "0 9 * jan-mon *",
            "0 9 * * */mon",
            "0 9 * * mon/2",
            "mon 9 * * *",
            "@daily 5",
        ] {
            assert!(parse_schedule(refused).is_err(), "{refused}");
        }
    }

    fn utc_ms(year: i64, month: u32, day: u32, hour: i64, minute: i64) -> i64 {
        (crate::datetime::days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60)
            * 1_000
    }

    /// The fire times of `schedule` after `after`, one after the other.
    fn fires(schedule: &str, after: i64, count: usize) -> Vec<i64> {
        (0..count)
            .scan(after, |after, _| {
                *after = next_fire_ms(schedule, *after).unwrap();
                Some(*after)
            })
            .collect()
    }

    #[test]
    fn a_jitter_is_read_last_and_only_on_a_schedule_that_repeats() {
        for (written, line, length) in [
            ("0 9 * * * jitter:5m", "0 9 * * *", 300_000),
            ("@every 15m jitter:30s", "@every 15m", 30_000),
            ("interval:60 jitter:10s", "interval:60", 10_000),
            ("@daily   jitter:90s ", "@daily", 90_000),
            ("0 9 * * MON-FRI jitter:1h", "0 9 * * MON-FRI", 3_600_000),
            ("0 9 * * * jitter:60m", "0 9 * * *", 3_600_000),
            (
                "TZ=America/Sao_Paulo 0 9 * * * jitter:1s",
                "TZ=America/Sao_Paulo 0 9 * * *",
                1_000,
            ),
        ] {
            assert_eq!(split_jitter(written).unwrap(), (line, Some(length)));
            assert_eq!(jitter_ms(written), Some(length), "{written}");
            // The schedule is the line's own.
            assert_eq!(
                parse_schedule(written).unwrap(),
                parse_schedule(line).unwrap()
            );
            assert_eq!(jitter_ms(line), None);
            assert_eq!(split_jitter(line).unwrap(), (line, None));
        }
        for refused in [
            "jitter:5m",
            "jitter:5m 0 9 * * *",
            "0 9 * jitter:5m * *",
            "0 9 * * * jitter:5m jitter:5m",
            "0 9 * * * jitter:",
            "0 9 * * * jitter:5",
            "0 9 * * * jitter:0s",
            "0 9 * * * jitter:-5m",
            "0 9 * * * jitter:5x",
            "0 9 * * * jitter:1.5m",
            "0 9 * * * jitter:61m",
            "0 9 * * * jitter:3601s",
            "0 9 * * * jitter:2h",
            "0 9 * * * jitter:1d",
            "@every 15m jitter:99999999999999999999s",
        ] {
            assert_eq!(
                parse_schedule(refused).unwrap_err().to_string(),
                Error::Invalid(JITTER_FORM.into()).to_string(),
                "{refused}"
            );
            assert_eq!(jitter_ms(refused), None);
        }
        // A length that stands apart is not a jitter, and the line does not read.
        assert!(parse_schedule("0 9 * * * jitter: 5m").is_err());
        for once in [
            "in:30m jitter:5m",
            "at:2027-01-05T09:00:00Z jitter:5m",
            "TZ=UTC at:2027-01-05T09:00 jitter:5m",
        ] {
            assert_eq!(
                parse_schedule(once).unwrap_err().to_string(),
                Error::Invalid(JITTER_ONCE.into()).to_string(),
                "{once}"
            );
            assert!(next_due_ms("key", once, 0).is_err());
        }
    }

    #[test]
    fn a_jitter_moves_each_time_by_an_amount_of_its_own() {
        let slot = utc_ms(2027, 6, 1, 9, 0);
        // Whole seconds, from none up to the whole length, both reached.
        let drawn: Vec<i64> = (0..2_000)
            .map(|index| jitter_offset_ms(&format!("key-{index}"), slot, 10_000))
            .collect();
        assert!(
            drawn
                .iter()
                .all(|ms| (0..=10_000).contains(ms) && ms % 1_000 == 0)
        );
        for amount in (0..=10_000).step_by(1_000) {
            assert!(drawn.contains(&amount), "{amount} is never drawn");
        }
        // The same for the same schedule and time; another for another of either.
        assert_eq!(
            jitter_offset_ms("key-1", slot, 3_600_000),
            jitter_offset_ms("key-1", slot, 3_600_000)
        );
        let by_key: std::collections::BTreeSet<i64> = (0..50)
            .map(|index| jitter_offset_ms(&format!("key-{index}"), slot, 3_600_000))
            .collect();
        let by_time: std::collections::BTreeSet<i64> = (0..50)
            .map(|hour| jitter_offset_ms("key-1", slot + hour * 3_600_000, 3_600_000))
            .collect();
        assert!(
            by_key.len() > 40 && by_time.len() > 40,
            "{by_key:?} {by_time:?}"
        );
        // The key and the time are not run together.
        assert_ne!(
            jitter_offset_ms("a", 0x6200, 3_600_000),
            jitter_offset_ms("ab", 0, 3_600_000)
        );
    }

    /// The times `schedule` is due under `key` after `after`, one after the other.
    fn dues(key: &str, schedule: &str, after: i64, count: usize) -> Vec<i64> {
        (0..count)
            .scan(after, |after, _| {
                *after = next_due_ms(key, schedule, *after).unwrap();
                Some(*after)
            })
            .collect()
    }

    #[test]
    fn with_a_jitter_each_time_runs_once_and_within_its_length() {
        const MINUTE: i64 = 60_000;
        const HOUR: i64 = 60 * MINUTE;
        let line = "0 * * * * jitter:10m";
        let start = utc_ms(2027, 6, 1, 0, 30);
        let walked = dues("a", line, start, 48);
        for (index, due) in walked.iter().enumerate() {
            // One for each hour, none later than the jitter after it.
            let slot = utc_ms(2027, 6, 1, 1, 0) + index as i64 * HOUR;
            assert!((slot..=slot + 10 * MINUTE).contains(due), "{index}: {due}");
            assert_eq!(*due, slot + jitter_offset_ms("a", slot, 10 * MINUTE));
        }
        // Not all at the top of the hour, and not all alike.
        let offsets: std::collections::BTreeSet<i64> =
            walked.iter().map(|due| due % HOUR).collect();
        assert!(offsets.len() > 30, "{offsets:?}");
        // Another schedule written alike runs at other moments.
        assert_ne!(walked, dues("b", line, start, 48));

        // Asked again at any moment before it comes, the answer is the same:
        // before the line's own time, at it, and after it within the jitter.
        let first = walked[0];
        let slot = utc_ms(2027, 6, 1, 1, 0);
        assert!(first > slot + 1, "pick a key whose first time is moved");
        for asked in [start, start + 1, slot - 1, slot, slot + 1, first - 1] {
            assert_eq!(next_due_ms("a", line, asked).unwrap(), first, "{asked}");
        }
        // At its moment, and after it, the one that follows.
        assert_eq!(next_due_ms("a", line, first).unwrap(), walked[1]);
        assert_eq!(next_due_ms("a", line, first + 1).unwrap(), walked[1]);
        // Long after (the server was down), the first one still ahead.
        assert_eq!(next_due_ms("a", line, walked[20]).unwrap(), walked[21]);

        // A zone moves the line's time as it does without a jitter.
        let nine = next_due_ms("a", "TZ=America/Sao_Paulo 0 9 * * * jitter:30m", start).unwrap();
        let noon = utc_ms(2027, 6, 1, 12, 0);
        assert!((noon..=noon + 30 * MINUTE).contains(&nine), "{nine}");
    }

    #[test]
    fn a_jitter_longer_than_the_gap_loses_no_time_but_one_on_the_same_second() {
        const MINUTE: i64 = 60_000;
        let line = "* * * * * jitter:5m";
        let start = utc_ms(2027, 6, 1, 0, 0) + 17_000;
        // Every minute's time, moved, that falls after the start: each of
        // them is due once, in the order they come.
        let first = utc_ms(2027, 6, 1, 0, 0) - 10 * MINUTE;
        let mut expected: Vec<i64> = (0..400)
            .map(|index| first + index * MINUTE)
            .map(|slot| slot + jitter_offset_ms("busy", slot, 5 * MINUTE))
            .filter(|due| *due > start)
            .collect();
        expected.sort_unstable();
        let ties = expected.len();
        expected.dedup();
        let walked = dues("busy", line, start, 200);
        assert_eq!(walked, expected[..200]);
        assert!(walked.windows(2).all(|pair| pair[0] < pair[1]));
        // Two times that land on the same second are one run.
        assert!(ties > expected.len(), "no two times landed together");
    }

    #[test]
    fn a_jitter_lengthens_each_wait_of_an_interval() {
        let line = "@every 15m jitter:30s";
        let walked = dues("a", line, 1_000, 40);
        let mut after = 1_000;
        for due in &walked {
            let slot = after + 900_000;
            assert_eq!(*due, slot + jitter_offset_ms("a", slot, 30_000));
            assert!((slot..=slot + 30_000).contains(due));
            after = *due;
        }
        assert!(walked.windows(2).any(|pair| pair[1] - pair[0] != 900_000));
        let seconds = next_due_ms("a", "interval:60 jitter:10s", 5_000).unwrap();
        assert!((65_000..=75_000).contains(&seconds), "{seconds}");
    }

    #[test]
    fn without_a_jitter_the_time_due_is_the_schedule_s_own() {
        let noon = utc_ms(2027, 6, 1, 12, 0);
        for line in [
            "0 9 * * *",
            "@every 15m",
            "interval:60",
            "TZ=America/Sao_Paulo 0 9 * * MON-FRI",
            "at:2031-03-10T12:00:00Z",
        ] {
            assert_eq!(
                next_due_ms("a", line, noon).unwrap(),
                next_fire_ms(line, noon).unwrap(),
                "{line}"
            );
            assert_eq!(
                upcoming_due_ms("a", line, noon).unwrap(),
                upcoming_fire_ms(line, noon).unwrap(),
                "{line}"
            );
        }
        // A one-shot time that is behind, or counted from when it was set, has none.
        for line in ["at:2020-01-01T00:00:00Z", "in:30m"] {
            assert_eq!(upcoming_due_ms("a", line, noon).unwrap(), None, "{line}");
            assert!(next_due_ms("a", line, noon).is_err(), "{line}");
        }
        assert_eq!(
            upcoming_due_ms("a", "0 9 * * * jitter:5m", noon).unwrap(),
            Some(next_due_ms("a", "0 9 * * * jitter:5m", noon).unwrap())
        );
        assert!(upcoming_due_ms("a", "0 9 * * * jitter:2h", noon).is_err());
    }

    #[test]
    fn a_zone_moves_the_fire_time_to_its_own_clock() {
        let noon = utc_ms(2027, 6, 1, 12, 0);
        // 09:00 in São Paulo is 12:00 UTC, all year.
        assert_eq!(
            fires("TZ=America/Sao_Paulo 0 9 * * *", noon, 2),
            [utc_ms(2027, 6, 2, 12, 0), utc_ms(2027, 6, 3, 12, 0)]
        );
        assert_eq!(
            next_fire_ms(
                "CRON_TZ=America/Sao_Paulo 0 9 * * *",
                utc_ms(2027, 6, 1, 11, 59)
            )
            .unwrap(),
            noon
        );
        // A fixed offset, and the day of the week of the zone, not of UTC:
        // Monday 00:30 at +09:00 is still Sunday in UTC.
        assert_eq!(
            next_fire_ms("TZ=-03:00 30 18 * * *", noon).unwrap(),
            utc_ms(2027, 6, 1, 21, 30)
        );
        assert_eq!(
            next_fire_ms("TZ=+09:00 30 0 * * MON", utc_ms(2027, 6, 1, 0, 0)).unwrap(),
            utc_ms(2027, 6, 6, 15, 30)
        );
        // The first of the month at +14:00 is the last of the month before in UTC.
        assert_eq!(
            next_fire_ms("TZ=+14:00 0 0 1 * *", noon).unwrap(),
            utc_ms(2027, 6, 30, 10, 0)
        );
        // UTC written out reads as no zone at all.
        assert_eq!(
            parse_schedule("TZ=UTC 0 9 * * *").unwrap(),
            parse_schedule("0 9 * * *").unwrap()
        );
        assert_eq!(
            next_fire_ms("TZ=America/New_York @daily", utc_ms(2027, 1, 10, 0, 0)).unwrap(),
            utc_ms(2027, 1, 10, 5, 0)
        );
        for refused in [
            "TZ=America/Sao_Paulo @every 15m",
            "TZ=America/Sao_Paulo interval:60",
            "TZ=America/Sao_Paulo",
            "TZ= 0 9 * * *",
            "TZ=Nowhere/Missing 0 9 * * *",
            "TZ=../../etc/passwd 0 9 * * *",
            "tz=UTC 0 9 * * *",
        ] {
            assert!(parse_schedule(refused).is_err(), "{refused}");
        }
        assert!(parse_schedule(&format!("TZ=UTC 0 9 * * {}", "1,".repeat(80))).is_err());
    }

    #[test]
    fn a_time_of_day_follows_the_clock_through_its_changes() {
        // New York, 2027: the clock goes from 02:00 to 03:00 on 14 March
        // (07:00 UTC) and from 02:00 back to 01:00 on 7 November (06:00 UTC).
        let daily = "TZ=America/New_York 0 9 * * *";
        assert_eq!(
            fires(daily, utc_ms(2027, 3, 12, 15, 0), 3),
            [
                utc_ms(2027, 3, 13, 14, 0),
                utc_ms(2027, 3, 14, 13, 0),
                utc_ms(2027, 3, 15, 13, 0)
            ]
        );
        assert_eq!(
            fires(daily, utc_ms(2027, 11, 5, 14, 0), 3),
            [
                utc_ms(2027, 11, 6, 13, 0),
                utc_ms(2027, 11, 7, 14, 0),
                utc_ms(2027, 11, 8, 14, 0)
            ]
        );
        // 02:30 does not exist on 14 March: it runs once, at the change.
        assert_eq!(
            fires(
                "TZ=America/New_York 30 2 * * *",
                utc_ms(2027, 3, 13, 12, 0),
                2
            ),
            [utc_ms(2027, 3, 14, 7, 0), utc_ms(2027, 3, 15, 6, 30)]
        );
        // Several skipped times and the first real one are one run, not many.
        assert_eq!(
            fires(
                "TZ=America/New_York 0,30 2,3 * * *",
                utc_ms(2027, 3, 14, 6, 0),
                3
            ),
            [
                utc_ms(2027, 3, 14, 7, 0),
                utc_ms(2027, 3, 14, 7, 30),
                utc_ms(2027, 3, 15, 6, 0)
            ]
        );
        // 01:30 comes twice on 7 November: it runs the first time only.
        assert_eq!(
            fires(
                "TZ=America/New_York 30 1 * * *",
                utc_ms(2027, 11, 6, 12, 0),
                2
            ),
            [utc_ms(2027, 11, 7, 5, 30), utc_ms(2027, 11, 8, 6, 30)]
        );
        // Asked in the middle of the second 01:00 hour, it does not run again.
        assert_eq!(
            next_fire_ms("TZ=America/New_York 30 1 * * *", utc_ms(2027, 11, 7, 6, 10)).unwrap(),
            utc_ms(2027, 11, 8, 6, 30)
        );
    }

    #[test]
    fn a_line_with_a_star_follows_the_hours_that_pass() {
        // Every hour runs every real hour: 23 times on the short day, 25 on the long one.
        let hourly = "TZ=America/New_York 0 * * * *";
        let short = fires(hourly, utc_ms(2027, 3, 14, 4, 59), 24);
        assert!(short.windows(2).all(|pair| pair[1] - pair[0] == 3_600_000));
        assert_eq!(short[0], utc_ms(2027, 3, 14, 5, 0));
        assert_eq!(short[23], utc_ms(2027, 3, 15, 4, 0));
        let long = fires(hourly, utc_ms(2027, 11, 7, 3, 59), 26);
        assert!(long.windows(2).all(|pair| pair[1] - pair[0] == 3_600_000));
        assert_eq!(long[25], utc_ms(2027, 11, 8, 5, 0));
        // Every 20 minutes of hour 1 runs in both of its hours on the long day.
        assert_eq!(
            fires(
                "TZ=America/New_York */20 1 * * *",
                utc_ms(2027, 11, 7, 4, 59),
                7
            ),
            [
                utc_ms(2027, 11, 7, 5, 0),
                utc_ms(2027, 11, 7, 5, 20),
                utc_ms(2027, 11, 7, 5, 40),
                utc_ms(2027, 11, 7, 6, 0),
                utc_ms(2027, 11, 7, 6, 20),
                utc_ms(2027, 11, 7, 6, 40),
                utc_ms(2027, 11, 8, 6, 0)
            ]
        );
        // And not at all in an hour the clock skips.
        assert_eq!(
            next_fire_ms(
                "TZ=America/New_York */20 2 * * *",
                utc_ms(2027, 3, 14, 0, 0)
            )
            .unwrap(),
            utc_ms(2027, 3, 15, 6, 0)
        );
    }

    #[test]
    fn the_next_fire_time_is_never_the_one_asked_about_and_never_out_of_order() {
        // Minute by minute across both changes, against the plain reading of
        // each instant on the zone's clock.
        let zone = crate::schedule_zone::zone("America/New_York").unwrap();
        for (line, from, hours) in [
            ("*/7 * * * *", utc_ms(2027, 3, 14, 3, 0), 8),
            ("*/7 * * * *", utc_ms(2027, 11, 7, 3, 0), 8),
            ("13 */2 * * *", utc_ms(2027, 11, 6, 20, 0), 30),
        ] {
            let schedule = format!("TZ=America/New_York {line}");
            let ScheduleSpec::Cron(spec) = parse_schedule(&schedule).unwrap() else {
                panic!("{schedule}");
            };
            for minute in 0..hours * 60 {
                let after = from + minute * 60_000;
                let next = next_fire_ms(&schedule, after).unwrap();
                assert!(next > after, "{schedule} at {after}");
                let expected = (1..)
                    .map(|step| after / 1_000 + step * 60)
                    .find(|at| spec.at_local(at + i64::from(zone.offset_at(*at))))
                    .unwrap();
                assert_eq!(next, expected * 1_000, "{schedule} at {after}");
            }
        }
        // The far past and the far future neither loop nor overflow.
        assert!(next_fire_ms("TZ=America/New_York 0 9 * * *", i64::MIN).is_ok());
        assert!(next_fire_ms("TZ=America/New_York 0 9 * * *", i64::MAX).is_ok());
        assert!(next_fire_ms("0 9 * * *", i64::MAX).is_ok());
    }

    #[test]
    fn a_line_of_six_fields_begins_with_the_seconds() {
        let at = utc_ms(2027, 6, 1, 8, 59);
        // 09:00:30, every day.
        assert_eq!(
            fires("30 0 9 * * *", at, 2),
            [
                utc_ms(2027, 6, 1, 9, 0) + 30_000,
                utc_ms(2027, 6, 2, 9, 0) + 30_000
            ]
        );
        // Every ten seconds, counted from the minute's first.
        assert_eq!(
            fires("*/10 * * * * *", at + 5_000, 4),
            [at + 10_000, at + 20_000, at + 30_000, at + 40_000]
        );
        // Lists, ranges and stepped ranges, as in any other field.
        assert_eq!(
            fires("5,50 * * * * *", at, 3),
            [at + 5_000, at + 50_000, at + 65_000]
        );
        assert_eq!(
            fires("10-12 * * * * *", at + 11_000, 3),
            [at + 12_000, at + 70_000, at + 71_000]
        );
        let half = utc_ms(2027, 6, 1, 9, 30);
        assert_eq!(
            fires("0-59/25 30 9 * * *", at, 4),
            [
                half,
                half + 25_000,
                half + 50_000,
                utc_ms(2027, 6, 2, 9, 30)
            ]
        );
        // Asked at one of its times it says the one after; a millisecond
        // before, that time.
        let time = at + 5_000;
        assert_eq!(next_fire_ms("5 * * * * *", time).unwrap(), time + 60_000);
        assert_eq!(next_fire_ms("5 * * * * *", time - 1).unwrap(), time);
        assert_eq!(
            next_fire_ms("5 * * * * *", time + 1).unwrap(),
            time + 60_000
        );
        // The last second of a minute and the first of the next.
        assert_eq!(fires("59 * * * * *", at, 2), [at + 59_000, at + 119_000]);
        assert_eq!(
            fires("0,59 * * * * *", at + 58_999, 3),
            [at + 59_000, at + 60_000, at + 119_000]
        );
        // With a zone before it and a name in it. 1 June 2027 is a Tuesday;
        // São Paulo is three hours behind UTC all year.
        assert_eq!(
            fires(
                "TZ=America/Sao_Paulo 15 30 9 * * MON",
                utc_ms(2027, 6, 1, 0, 0),
                2
            ),
            [
                utc_ms(2027, 6, 7, 12, 30) + 15_000,
                utc_ms(2027, 6, 14, 12, 30) + 15_000
            ]
        );
        // Five fields fire as the minute begins, as they always did.
        assert_eq!(
            parse_schedule("0 0 9 * * *").unwrap(),
            parse_schedule("0 9 * * *").unwrap()
        );
        assert_eq!(fires("0 9 * * *", at, 1), [utc_ms(2027, 6, 1, 9, 0)]);
    }

    #[test]
    fn a_seconds_field_is_from_0_to_59_and_a_line_has_five_or_six_fields() {
        for line in [
            "60 * * * * *",
            "-1 * * * * *",
            "x * * * * *",
            "*/0 * * * * *",
            "5/10 * * * * *",
            "30-10 * * * * *",
            "MON * * * * *",
        ] {
            assert!(parse_schedule(line).is_err(), "{line}");
        }
        for line in ["* * * *", "* * * * * * * *", "0 0 0 9 * * * *", "9"] {
            assert!(
                matches!(parse_schedule(line), Err(Error::Invalid(said)) if said == CRON_FORM),
                "{line}"
            );
        }
        // A shortcut is a whole line: it takes no seconds before it.
        assert!(parse_schedule("30 @daily").is_err());
        // The zone goes before and the jitter after, as with five fields.
        assert!(parse_schedule("TZ=America/Sao_Paulo 30 0 9 * * * jitter:10s").is_ok());
        assert!(!fires_once("30 0 9 * * *"));
    }

    #[test]
    fn second_0_written_as_a_range_fires_as_the_line_of_five_fields() {
        // `0-0` is second 0 as a set, which is looked for second by second;
        // a line of five fields is looked for minute by minute.
        for line in [
            "*/7 * * * *",
            "13 */2 * * *",
            "30 2 * * *",
            "0,30 1,2,3 * * *",
            "0 9 13 * 5",
        ] {
            let five = format!("TZ=America/New_York {line}");
            let six = format!("TZ=America/New_York 0-0 {line}");
            // Across both changes of the clock in 2027, every 15 seconds and
            // off the whole second.
            for from in [utc_ms(2027, 3, 14, 3, 0), utc_ms(2027, 11, 7, 3, 0)] {
                for step in 0..8 * 240 {
                    let after = from + step * 15_000 + step % 7 * 137;
                    assert_eq!(
                        next_fire_ms(&six, after).unwrap(),
                        next_fire_ms(&five, after).unwrap(),
                        "{line} at {after}"
                    );
                }
            }
        }
        for after in [i64::MIN, -1, 0, i64::MAX] {
            assert_eq!(
                next_fire_ms("0-0 0 9 * * *", after).unwrap(),
                next_fire_ms("0 9 * * *", after).unwrap()
            );
        }
    }

    #[test]
    fn seconds_follow_the_clock_through_its_changes() {
        // Second by second across both changes, against the plain reading of
        // each instant on the zone's clock.
        let zone = crate::schedule_zone::zone("America/New_York").unwrap();
        for (line, from) in [
            ("*/17 */7 * * * *", utc_ms(2027, 3, 14, 6, 20)),
            ("20,45 */7 * * * *", utc_ms(2027, 11, 7, 5, 20)),
        ] {
            let schedule = format!("TZ=America/New_York {line}");
            let ScheduleSpec::Cron(spec) = parse_schedule(&schedule).unwrap() else {
                panic!("{schedule}");
            };
            let fires_at = |at: i64| {
                let local = at + i64::from(zone.offset_at(at));
                let second = local.rem_euclid(60);
                spec.second.matches(second as u32) && spec.at_local(local - second)
            };
            for second in 0..80 * 60 {
                let after = from + second * 1_000 + second % 5 * 199;
                let next = next_fire_ms(&schedule, after).unwrap();
                assert!(next > after, "{schedule} at {after}");
                let expected = (1..)
                    .map(|step| after.div_euclid(1_000) + step)
                    .find(|at| fires_at(*at))
                    .unwrap();
                assert_eq!(next, expected * 1_000, "{schedule} at {after}");
            }
        }
        // 02:30:20 does not exist on 14 March: it runs once, at the change
        // and at its second.
        assert_eq!(
            fires(
                "TZ=America/New_York 20 30 2 * * *",
                utc_ms(2027, 3, 13, 12, 0),
                2
            ),
            [
                utc_ms(2027, 3, 14, 7, 0) + 20_000,
                utc_ms(2027, 3, 15, 6, 30) + 20_000
            ]
        );
        // 01:30:20 comes twice on 7 November: it runs the first time.
        assert_eq!(
            fires(
                "TZ=America/New_York 20 30 1 * * *",
                utc_ms(2027, 11, 6, 12, 0),
                2
            ),
            [
                utc_ms(2027, 11, 7, 5, 30) + 20_000,
                utc_ms(2027, 11, 8, 6, 30) + 20_000
            ]
        );
        // The far past and the far future neither loop nor overflow.
        assert!(next_fire_ms("TZ=America/New_York */5 0 9 * * *", i64::MIN).is_ok());
        assert!(next_fire_ms("TZ=America/New_York */5 0 9 * * *", i64::MAX).is_ok());
        assert!(next_fire_ms("*/5 * * * * *", i64::MAX).is_ok());
    }

    #[test]
    fn a_jitter_on_a_line_with_seconds_moves_each_of_its_times() {
        let line = "*/20 * * * * * jitter:5s";
        let start = utc_ms(2027, 6, 1, 0, 0) + 3_000;
        let first = utc_ms(2027, 6, 1, 0, 0) - 60_000;
        let mut expected: Vec<i64> = (0..200)
            .map(|index| first + index * 20_000)
            .map(|slot| slot + jitter_offset_ms("spread", slot, 5_000))
            .filter(|due| *due > start)
            .collect();
        expected.sort_unstable();
        let walked = dues("spread", line, start, 100);
        assert_eq!(walked, expected[..100]);
        // Twenty seconds apart and at most five later: none meets another.
        assert!(walked.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(walked.iter().any(|due| due % 20_000 != 0));
    }
}
