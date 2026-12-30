//! Best-effort conversion of a workflow exported from n8n.
//!
//! This reads the JSON shape of an export and writes Reddington nodes; it
//! shares no code with n8n. Every node it writes is checked against the real
//! workflow validation, and what it cannot convert is kept as a placeholder
//! and listed in the report.
use crate::expression_filters;
use crate::integrations_hub::slug;
use crate::model::{Error, MAX_NODES, MAX_SCHEMA, Result, Workflow, valid_id};
use crate::model_providers::contains_secret_material;
use crate::workflow_conditions::Predicate;
use crate::workflow_nodes::{parse_schedule, valid_http_method, valid_webhook_path};
use crate::workflow_transform::{FLOW_VERSION, TransformOp};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[path = "n8n_convert_ai.rs"]
mod ai;
pub use ai::{Models, PLACE_PROVIDER};

/// The schema a conversion without newer features is written in.
const BASE_SCHEMA: u32 = 26;
const MAX_JOIN_INPUTS: usize = 8;
/// Where the list of a list operation is expected; n8n has no such field.
const LIST_PLACE: &str = "items";
/// Expression fields of one Set node that become steps of their own.
const MAX_CHAIN: usize = 8;
const MAX_PATH: usize = 8;
/// The variable an HMAC step reads; the export's secret is never copied.
const HMAC_KEY_ENV: &str = "N8N_HMAC_KEY";

/// The variable a converted Send Email node reads its server from.
const SMTP_URL_ENV: &str = "N8N_SMTP_URL";

const ITEMS_NOTE: &str = "n8n ran this on the items flowing through the node; here a list lives in one field of the payload. `items` was written as its place: point List path at the field that holds your list";
const ZONE_NOTE: &str =
    "n8n used the workflow's time zone; no time zone is applied here, check the offset";

const CLOCK_NOTE: &str = "`$now` is written in UTC here; n8n wrote it in the workflow's time zone";

/// What an n8n parameter holds.
#[derive(Debug, PartialEq)]
enum Expr {
    /// Plain text.
    Literal(String),
    /// Exactly one field of the current item: `={{ $json.a.b }}`.
    Path(Vec<String>),
    /// Text with `{{input.…}}` placeholders.
    Template(String),
    /// An expression this converter does not read.
    Unknown,
}

impl Expr {
    /// The text for a field that takes `{{input.…}}` placeholders.
    fn template(&self) -> Option<String> {
        let text = match self {
            Self::Literal(text) if !text.contains("{{") => text.clone(),
            Self::Path(path) => placeholder(path),
            Self::Template(text) => text.clone(),
            _ => return None,
        };
        (!contains_secret_material(&text)).then_some(text)
    }

    fn path(&self) -> Option<&[String]> {
        match self {
            Self::Path(path) => Some(path),
            _ => None,
        }
    }
}

fn placeholder(path: &[String]) -> String {
    format!("{{{{input.{}}}}}", path.join("."))
}

/// One `{{ … }}` of an n8n expression, as far as this converter reads it: a
/// field of the current item or the clock, then functions the runtime has.
#[derive(Debug, Default, PartialEq)]
struct Token {
    path: Vec<String>,
    calls: Vec<String>,
    clock: bool,
    indexed: bool,
}

impl Token {
    /// What goes between the braces here.
    fn inner(&self) -> String {
        let head = if self.clock {
            "$now".to_owned()
        } else {
            format!("input.{}", self.path.join("."))
        };
        std::iter::once(head)
            .chain(self.calls.iter().cloned())
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// The fields alone, when the token is nothing but a field of the item.
    fn field(self) -> Option<Vec<String>> {
        (!self.clock && !self.indexed && self.calls.is_empty()).then_some(self.path)
    }
}

/// The quoted texts between a method's brackets: `', '` or `"a", "b"`.
fn quoted_args(text: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let quote = rest.chars().next().filter(|ch| matches!(ch, '"' | '\''))?;
        let after = &rest[1..];
        let end = after.find(quote)?;
        let inner = &after[..end];
        let plain = inner.len() <= 64
            && !inner
                .chars()
                .any(|ch| matches!(ch, '"' | '\'' | '\\' | '{' | '}' | '|') || ch.is_control());
        if !plain || args.len() == 2 {
            return None;
        }
        args.push(inner.to_owned());
        rest = after[end + 1..].trim_start();
        match rest.strip_prefix(',') {
            Some(more) if !more.trim().is_empty() => rest = more.trim_start(),
            Some(_) => return None,
            None if rest.is_empty() => {}
            None => return None,
        }
    }
    Some(args)
}

/// The function a JavaScript method becomes; `Some(None)` for one that changes
/// nothing in a text (`toString`, `toISO`).
fn method(name: &str, args: &[String], clock: bool) -> Option<Option<String>> {
    let call = match (clock, name, args) {
        (true, "toISO", []) | (false, "toString", []) => return Some(None),
        (true, "toFormat", [pattern]) if known_date_format(pattern) => {
            format!("date: \"{pattern}\"")
        }
        (true, ..) => return None,
        (_, "toUpperCase", []) => "upper".into(),
        (_, "toLowerCase", []) => "lower".into(),
        (_, "trim", []) => "trim".into(),
        (_, "first" | "last" | "sum" | "min" | "max", []) => name.into(),
        // JavaScript joins with a comma when no separator is given.
        (_, "join", []) => "join: \",\"".into(),
        (_, "join", [separator]) => format!("join: \"{separator}\""),
        (_, "split", [separator]) if !separator.is_empty() => format!("split: \"{separator}\""),
        (_, "replaceAll", [from, to]) if !from.is_empty() => {
            format!("replace: \"{from}\", \"{to}\"")
        }
        _ => return None,
    };
    Some(Some(call))
}

/// `$json.a.b`, `$json["a"].b`, `$json.items[0].name`, `$json.name.trim()`,
/// `$json.items.length`, `$now`: the current item and the clock, nothing else.
fn token(inner: &str) -> Option<Token> {
    let inner = inner.trim();
    let mut token = Token::default();
    let mut rest = match inner.strip_prefix("$json") {
        Some(rest) => rest,
        None => {
            token.clock = true;
            inner.strip_prefix("$now")?
        }
    };
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix('.') {
            let end = after
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
                .unwrap_or(after.len());
            if end == 0 {
                return None;
            }
            let name = &after[..end];
            rest = &after[end..];
            if let Some(after) = rest.strip_prefix('(') {
                let close = after.find(')')?;
                let args = quoted_args(&after[..close])?;
                rest = &after[close + 1..];
                if !token.clock && token.path.is_empty() {
                    return None;
                }
                token.calls.extend(method(name, &args, token.clock)?);
                continue;
            }
            // `.length` is a property of a list or a text when it ends the
            // expression or a method follows it; anywhere else it is a field.
            let property = name == "length"
                && !token.path.is_empty()
                && (rest.is_empty() || rest.contains('('))
                && !rest.starts_with('[');
            if property && !token.clock {
                token.calls.push("length".into());
            } else if token.clock || !token.calls.is_empty() {
                return None;
            } else {
                token.path.push(name.to_owned());
            }
        } else if let Some(after) = rest.strip_prefix('[') {
            if token.clock || !token.calls.is_empty() {
                return None;
            }
            let end = after.find(']')?;
            let key = &after[..end];
            if !key.is_empty() && key.len() <= 4 && key.bytes().all(|b| b.is_ascii_digit()) {
                // A position in a list: read by templates, not by conditions.
                if token.path.is_empty() {
                    return None;
                }
                token.path.push(key.parse::<u16>().ok()?.to_string());
                token.indexed = true;
            } else {
                let quote = key.chars().next().filter(|ch| matches!(ch, '"' | '\''))?;
                let name = key[1..].strip_suffix(quote)?;
                if !valid_id(name) {
                    return None;
                }
                token.path.push(name.to_owned());
            }
            rest = &after[end + 1..];
        } else {
            return None;
        }
    }
    let readable = (token.clock || !token.path.is_empty())
        && token.path.len() <= MAX_PATH
        && token.calls.len() <= expression_filters::MAX_CALLS
        // What is written must read back as functions the runtime knows.
        && (token.calls.is_empty()
            || matches!(expression_filters::split(&token.inner()), Some(Ok(_))));
    readable.then_some(token)
}

fn read_expression(value: &Value) -> Expr {
    let Some(text) = value.as_str() else {
        return Expr::Unknown;
    };
    let Some(body) = text.strip_prefix('=') else {
        return Expr::Literal(text.to_owned());
    };
    if !body.contains("{{") {
        return Expr::Literal(body.to_owned());
    }
    let whole = body
        .trim()
        .strip_prefix("{{")
        .and_then(|rest| rest.strip_suffix("}}"))
        .filter(|inner| !inner.contains("{{") && !inner.contains("}}"));
    if let Some(inner) = whole {
        return match token(inner) {
            Some(token) if token.clock || token.indexed || !token.calls.is_empty() => {
                Expr::Template(format!("{{{{{}}}}}", token.inner()))
            }
            Some(token) => token.field().map_or(Expr::Unknown, Expr::Path),
            None => Expr::Unknown,
        };
    }
    let mut out = String::new();
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Expr::Unknown;
        };
        let Some(token) = token(&after[..end]) else {
            return Expr::Unknown;
        };
        out.push_str(&format!("{{{{{}}}}}", token.inner()));
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Expr::Template(out)
}

/// The nodes one n8n node became, and the port each of its outputs leaves by.
struct Piece {
    nodes: Vec<Value>,
    ports: Vec<String>,
    placeholder: bool,
}

impl Piece {
    fn one(node: Value) -> Self {
        Self {
            nodes: vec![node],
            ports: Vec::new(),
            placeholder: false,
        }
    }
}

struct Notes<'a> {
    name: &'a str,
    kind: &'a str,
    pending: &'a mut Vec<Value>,
}

impl Notes<'_> {
    fn add(&mut self, reason: &str) {
        self.pending
            .push(json!({ "node": self.name, "type": self.kind, "reason": reason }));
    }
}

/// Whether a node would be accepted in a workflow of the newest schema.
fn fits(node: &Value) -> bool {
    let probe = "n8n-probe";
    let (nodes, from, to) = if node["kind"] == "trigger" {
        let after = json!({ "id": probe, "kind": "set", "fields": { "probe": true } });
        (json!([node, after]), node["id"].clone(), json!(probe))
    } else {
        let before =
            json!({ "id": probe, "kind": "trigger", "trigger": { "trigger_type": "manual" } });
        (json!([before, node]), json!(probe), node["id"].clone())
    };
    let workflow = json!({
        "schema_version": MAX_SCHEMA, "id": "n8n-probe-flow", "name": "probe", "permission_mode": "plan",
        "nodes": nodes,
        "edges": [{ "from": from, "from_port": "main", "to": to, "to_port": "main" }],
    });
    serde_json::from_value::<Workflow>(workflow)
        .is_ok_and(|workflow| workflow.validate_manual().is_ok())
}

fn text<'a>(parameters: &'a Value, key: &str) -> Option<&'a str> {
    parameters.get(key).and_then(Value::as_str)
}

fn list<'a>(parameters: &'a Value, pointer: &str) -> &'a [Value] {
    parameters
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn whole_number(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

fn keep_placeholder(id: &str, short: &str) -> Piece {
    Piece {
        nodes: vec![json!({ "id": id, "kind": "set", "fields": { "converted_from": short } })],
        ports: Vec::new(),
        placeholder: true,
    }
}

/// A transform node, or a placeholder when the binding is not accepted.
fn transform(id: &str, short: &str, binding: Value, notes: &mut Notes) -> Piece {
    let node = json!({ "id": id, "kind": "transform", "transform": binding });
    if fits(&node) {
        return Piece::one(node);
    }
    notes.add("the node's settings could not be written as a transform step; rebuild it in the node editor");
    keep_placeholder(id, short)
}

fn webhook(id: &str, parameters: &Value, notes: &mut Notes) -> Value {
    let raw = text(parameters, "path").unwrap_or("").trim_matches('/');
    let mut path = raw.to_owned();
    if !valid_webhook_path(&path) {
        path = slug(if raw.is_empty() { id } else { raw });
        notes.add(&format!("the webhook path was rewritten as `{path}`"));
    }
    let asked = parameters
        .get("httpMethod")
        .and_then(|method| method.as_str().or_else(|| method.get(0)?.as_str()))
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let method = if valid_http_method(&asked) {
        asked
    } else {
        notes.add(&format!(
            "method {asked} is not available on a webhook trigger; POST was written"
        ));
        "POST".into()
    };
    let mut trigger = json!({ "trigger_type": "webhook", "path": path, "method": method });
    match text(parameters, "responseMode").unwrap_or("onReceived") {
        "onReceived" => trigger["response_mode"] = json!("immediately"),
        "responseNode" => trigger["response_mode"] = json!("respond_node"),
        "streaming" => trigger["response_mode"] = json!("stream"),
        "lastNode" => notes.add(
            "n8n answered with the last node's data; here the caller receives a summary of the run. Add a respond step and choose `when a respond step finishes`",
        ),
        _ => notes.add("this response mode has no equivalent; the caller receives a summary of the run"),
    }
    match text(parameters, "authentication").unwrap_or("none") {
        "none" => {}
        "basicAuth" => notes.add(
            "webhook authentication is not converted: name a secret variable holding user:password on the trigger and choose Basic sign-in",
        ),
        "jwtAuth" => notes.add(
            "webhook authentication is not converted: name a secret variable holding the signing key on the trigger and choose JWT sign-in (HS256 only)",
        ),
        _ => notes.add("webhook authentication is not converted; name a secret variable on the trigger"),
    }
    // Which addresses and pages may call, and whether the body stays as sent.
    let listed = |name: &str| -> Vec<String> {
        parameters
            .pointer(&format!("/options/{name}"))
            .and_then(Value::as_str)
            .map(|list| {
                list.split(',')
                    .map(|item| item.trim().to_owned())
                    .filter(|item| !item.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut options = crate::webhook_options::WebhookOptions {
        allowed_ips: listed("ipWhitelist"),
        allowed_origins: listed("allowedOrigins"),
        raw_body: parameters.pointer("/options/rawBody") == Some(&json!(true)),
        ..Default::default()
    };
    if options.validate(false).is_err() {
        notes
            .add("the webhook's address or origin list could not be read; set them on the trigger");
        options.allowed_ips.clear();
        options.allowed_origins.clear();
    }
    if options != Default::default() {
        if options.raw_body {
            notes.add("the raw body is handed on as text under `body`, not as a binary file");
        }
        trigger["options"] = json!(options);
    }
    notes.add(
        "n8n put the request under body, query and headers; here the fields of a JSON body are at the top of the payload and the rest under `webhook`. Check every expression that reads the request",
    );
    let node = json!({ "id": id, "kind": "trigger", "trigger": trigger });
    if fits(&node) {
        return node;
    }
    notes.add("the webhook could not be converted; recreate it in the Trigger Inspector");
    json!({ "id": id, "kind": "trigger", "trigger": { "trigger_type": "manual" } })
}

/// The first rule of an n8n Schedule Trigger as `@every …` or a cron line.
fn schedule_expression(parameters: &Value) -> Option<String> {
    let rule = list(parameters, "/rule/interval").first()?;
    let number = |key: &str, default: i64| rule.get(key).and_then(whole_number).unwrap_or(default);
    let minute = number("triggerAtMinute", 0);
    let hour = number("triggerAtHour", 0);
    let every = |key: &str| number(key, 1);
    let expression = match text(rule, "field").unwrap_or("days") {
        "seconds" => format!("@every {}s", number("secondsInterval", 30)),
        "minutes" => format!("@every {}m", number("minutesInterval", 5)),
        "hours" if every("hoursInterval") == 1 => format!("{minute} * * * *"),
        "hours" => format!("@every {}h", every("hoursInterval")),
        "days" if every("daysInterval") == 1 => format!("{minute} {hour} * * *"),
        "days" => format!("@every {}d", every("daysInterval")),
        "weeks" if every("weeksInterval") == 1 => {
            let days: Vec<String> = list(rule, "/triggerAtDay")
                .iter()
                .filter_map(whole_number)
                .filter(|day| (0..=6).contains(day))
                .map(|day| day.to_string())
                .collect();
            let days = if days.is_empty() {
                "0".into()
            } else {
                days.join(",")
            };
            format!("{minute} {hour} * * {days}")
        }
        "months" if every("monthsInterval") == 1 => {
            format!("{minute} {hour} {} * *", number("triggerAtDayOfMonth", 1))
        }
        "cronExpression" => {
            let fields: Vec<&str> = text(rule, "expression")?.split_whitespace().collect();
            match fields.as_slice() {
                [_, _, _, _, _] => fields.join(" "),
                // A leading seconds field of zero adds nothing.
                ["0", rest @ ..] if rest.len() == 5 => rest.join(" "),
                // Any other seconds field is kept: six fields are read here too.
                [_, _, _, _, _, _] => fields.join(" "),
                _ => return None,
            }
        }
        _ => return None,
    };
    parse_schedule(&expression).is_ok().then_some(expression)
}

fn schedule(id: &str, parameters: &Value, zone: Option<&str>, notes: &mut Notes) -> Value {
    let manual = json!({ "id": id, "kind": "trigger", "trigger": { "trigger_type": "manual" } });
    let Some(expression) = schedule_expression(parameters) else {
        notes.add("the schedule could not be converted; recreate it in the Trigger Inspector");
        return manual;
    };
    if list(parameters, "/rule/interval").len() > 1 {
        notes.add("only the first schedule rule was converted");
    }
    // The workflow's own time zone goes before a cron line, where this
    // system knows the zone. An interval has no time of day to move.
    let zoned = zone
        .filter(|_| !expression.starts_with('@'))
        .map(|zone| format!("TZ={zone} {expression}"))
        .filter(|zoned| parse_schedule(zoned).is_ok());
    let expression = match zoned {
        Some(zoned) => {
            notes.add(&format!(
                "schedule written as `{zoned}`, in the time zone of the n8n workflow"
            ));
            zoned
        }
        None => {
            notes.add(&format!(
                "schedule written as `{expression}`. n8n used the workflow's time zone; no time zone is applied here, check the hour and the weekday"
            ));
            expression
        }
    };
    let node = json!({ "id": id, "kind": "trigger", "trigger": { "trigger_type": "schedule", "schedule": expression } });
    if fits(&node) { node } else { manual }
}

/// The one condition of an If, Filter or Switch rule: left, operation, right, type.
/// One n8n test: what is compared, how, with what, and as which type.
type Test<'a> = (&'a Value, String, Value, String);

/// Every test of an n8n condition, and whether one passing is enough.
fn all_conditions(holder: &Value) -> Option<(Vec<Test<'_>>, bool)> {
    let conditions = holder.get("conditions")?;
    if let Some(current) = conditions.get("conditions").and_then(Value::as_array) {
        let tests = current
            .iter()
            .map(|condition| {
                let operator = condition.get("operator")?;
                Some((
                    condition.get("leftValue")?,
                    text(operator, "operation")?.to_owned(),
                    condition.get("rightValue").cloned().unwrap_or(Value::Null),
                    text(operator, "type").unwrap_or("string").to_owned(),
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        return Some((tests, text(conditions, "combinator") == Some("or")));
    }
    // The older shape: one list per type.
    let mut tests = Vec::new();
    for (kind, entries) in conditions.as_object()? {
        for entry in entries.as_array().into_iter().flatten() {
            tests.push((
                entry.get("value1")?,
                text(entry, "operation").unwrap_or("equal").to_owned(),
                entry.get("value2").cloned().unwrap_or(Value::Null),
                kind.clone(),
            ));
        }
    }
    Some((tests, text(holder, "combineOperation") == Some("any")))
}

fn single_condition(holder: &Value) -> Option<Test<'_>> {
    let (mut tests, _) = all_conditions(holder)?;
    if tests.len() == 1 { tests.pop() } else { None }
}

/// One n8n test as a test of a condition node.
fn condition_test(left: &Value, operation: &str, right: &Value, kind: &str) -> Option<Value> {
    if let Some((op, path, value, negated)) = comparison(left, operation, right, kind) {
        let op = match (op, negated) {
            ("eq", true) => "ne",
            ("exists", true) => "missing",
            ("contains", true) => "not_contains",
            (op, false) => op,
            _ => return None,
        };
        let mut test = json!({ "op": op, "path": path });
        if let Some(value) = value {
            test["value"] = value;
        }
        return Some(test);
    }
    let path = read_expression(left).path()?.to_vec();
    let fixed = || {
        right
            .as_str()
            .filter(|text| !text.starts_with('=') && !contains_secret_material(text))
    };
    Some(match operation {
        "startsWith" => json!({ "op": "starts_with", "path": path, "value": fixed()? }),
        "endsWith" => json!({ "op": "ends_with", "path": path, "value": fixed()? }),
        "empty" | "isEmpty" => json!({ "op": "empty", "path": path }),
        "notEmpty" | "isNotEmpty" => json!({ "op": "not_empty", "path": path }),
        _ => return None,
    })
}

/// A condition node for the tests of an n8n condition: the comparisons a
/// single old-style predicate cannot say, and several tests at once.
fn tests_condition(id: &str, parameters: &Value) -> Option<Value> {
    let (tests, any) = all_conditions(parameters)?;
    let mut tests = tests
        .iter()
        .map(|(left, operation, right, kind)| condition_test(left, operation, right, kind))
        .collect::<Option<Vec<_>>>()?;
    let predicate = match tests.len() {
        0 => return None,
        1 => tests.remove(0),
        _ => json!({ "op": if any { "any" } else { "all" }, "tests": tests }),
    };
    let node = json!({ "id": id, "kind": "condition", "predicate": predicate });
    fits(&node).then_some(node)
}

/// A comparison this runtime has: (operator, path, value, negated).
fn comparison(
    left: &Value,
    operation: &str,
    right: &Value,
    kind: &str,
) -> Option<(&'static str, Vec<String>, Option<Value>, bool)> {
    let path = read_expression(left).path()?.to_vec();
    let literal = || match right {
        Value::String(text) if text.starts_with('=') || contains_secret_material(text) => None,
        Value::String(text) if kind == "number" => text
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .ok()
            .or_else(|| text.trim().parse::<f64>().ok().map(Value::from)),
        Value::String(text) if kind == "boolean" => {
            text.trim().parse::<bool>().ok().map(Value::from)
        }
        Value::Null | Value::Array(_) | Value::Object(_) => None,
        other => Some(other.clone()),
    };
    let whole = || whole_number(right);
    Some(match operation {
        "equals" | "equal" => ("eq", path, Some(literal()?), false),
        "notEquals" | "notEqual" => ("eq", path, Some(literal()?), true),
        "exists" => ("exists", path, None, false),
        "notExists" => ("exists", path, None, true),
        "true" => ("eq", path, Some(json!(true)), false),
        "false" => ("eq", path, Some(json!(false)), false),
        "gt" | "larger" => ("gt", path, Some(json!(whole()?)), false),
        "lt" | "smaller" => ("lt", path, Some(json!(whole()?)), false),
        // Whole numbers only: at least n is more than n - 1.
        "gte" | "largerEqual" => ("gt", path, Some(json!(whole()?.checked_sub(1)?)), false),
        "lte" | "smallerEqual" => ("lt", path, Some(json!(whole()?.checked_add(1)?)), false),
        "contains" if right.as_str().is_some() => ("contains", path, Some(literal()?), false),
        "notContains" if right.as_str().is_some() => ("contains", path, Some(literal()?), true),
        _ => return None,
    })
}

/// n8n compared without regard to case; nothing here does.
fn case_note(holder: &Value, notes: &mut Notes) {
    if holder.pointer("/conditions/options/caseSensitive") == Some(&json!(false)) {
        notes.add("n8n compared text without regard to upper and lower case; the comparison here is exact");
    }
}

fn condition(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {
    let converted = single_condition(parameters)
        .and_then(|(left, operation, right, kind)| comparison(left, &operation, &right, &kind))
        .and_then(|(op, path, value, negated)| {
            // A condition node has no `contains`; a switch with one rule does.
            let (node, yes, no) = if op == "contains" {
                let rule = json!({ "branch": "yes", "path": path, "op": op, "value": value });
                let switch = json!({ "rules": [rule], "default_branch": "no" });
                (
                    json!({ "id": id, "kind": "switch", "switch": switch }),
                    "yes",
                    "no",
                )
            } else {
                let mut predicate = json!({ "op": op, "path": path });
                if let Some(value) = value {
                    predicate["value"] = value;
                }
                (
                    json!({ "id": id, "kind": "condition", "predicate": predicate }),
                    "true",
                    "false",
                )
            };
            let ports = if negated { [no, yes] } else { [yes, no] };
            fits(&node).then_some((node, ports))
        })
        .or_else(|| Some((tests_condition(id, parameters)?, ["true", "false"])));
    let Some((node, ports)) = converted else {
        notes.add(
            "the condition has a test that is not a comparison of one field with a fixed value; rebuild it on a condition node",
        );
        return keep_placeholder(id, "if");
    };
    case_note(parameters, notes);
    whole_note(parameters, notes);
    Piece {
        nodes: vec![node],
        ports: ports.map(str::to_owned).to_vec(),
        placeholder: false,
    }
}

fn switch(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {
    let rules = list(parameters, "/rules/values");
    let converted: Option<Vec<Value>> = (text(parameters, "mode").unwrap_or("rules") == "rules"
        && !rules.is_empty())
    .then(|| {
        rules
            .iter()
            .enumerate()
            .map(|(index, rule)| {
                let (left, operation, right, kind) = single_condition(rule)?;
                let (op, path, value, negated) = comparison(left, &operation, &right, &kind)?;
                let op = if op == "eq" { "equals" } else { op };
                let mut rule = json!({ "branch": format!("case-{index}"), "path": path, "op": op });
                if let Some(value) = value {
                    rule["value"] = value;
                }
                (!negated).then_some(rule)
            })
            .collect()
    })
    .flatten();
    let node = converted.map(|rules| {
        json!({ "id": id, "kind": "switch", "switch": { "rules": rules, "default_branch": "default" } })
    });
    let Some(node) = node.filter(fits) else {
        notes.add(
            "the switch is not a list of single comparisons of one field with a fixed value; rebuild it on a switch node",
        );
        return keep_placeholder(id, "switch");
    };
    let mut ports: Vec<String> = (0..rules.len())
        .map(|index| format!("case-{index}"))
        .collect();
    if parameters
        .pointer("/options/fallbackOutput")
        .and_then(Value::as_str)
        == Some("extra")
    {
        ports.push("default".into());
    }
    for rule in rules {
        if rule.pointer("/conditions/options/caseSensitive") == Some(&json!(false)) {
            case_note(rule, notes);
            break;
        }
    }
    whole_note(parameters, notes);
    if parameters.pointer("/options/allMatchingOutputs") == Some(&json!(true)) {
        notes.add(
            "n8n sent the item to every matching output; here the first matching rule decides",
        );
    }
    Piece {
        nodes: vec![node],
        ports,
        placeholder: false,
    }
}

fn item_switch_compatible(parameters: &Value) -> bool {
    parameters
        .pointer("/options/allMatchingOutputs")
        .is_none_or(|value| value == &Value::Bool(false))
        && parameters
            .pointer("/options/fallbackOutput")
            .is_none_or(|value| matches!(value.as_str(), Some("none" | "extra")))
        && list(parameters, "/rules/values").iter().all(|rule| {
            rule.pointer("/conditions/options/caseSensitive")
                .is_none_or(|value| value == &Value::Bool(true))
                && rule
                    .pointer("/conditions/options/typeValidation")
                    .is_none_or(|value| value.as_str() == Some("strict"))
        })
}

/// Fixed values become a `set` node; each field read from the payload becomes a template step.
fn set(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {
    let mut entries: Vec<&Value> = list(parameters, "/assignments/assignments")
        .iter()
        .collect();
    for kind in ["string", "number", "boolean"] {
        entries.extend(list(parameters, &format!("/values/{kind}")));
    }
    // Between those two shapes: one list, the value under a key named after its type.
    entries.extend(list(parameters, "/fields/values"));
    let mut fields = Map::new();
    let mut templates = Vec::new();
    let (mut unread, mut withheld) = (0, 0);
    for entry in entries {
        let value = ["value", "stringValue", "numberValue", "booleanValue"]
            .iter()
            .find_map(|key| entry.get(*key));
        let (Some(key), Some(value)) = (text(entry, "name").filter(|key| valid_id(key)), value)
        else {
            unread += 1;
            continue;
        };
        match (value, read_expression(value)) {
            (Value::String(_), Expr::Literal(text)) if contains_secret_material(&text) => {
                withheld += 1
            }
            (Value::String(_), Expr::Literal(text)) => {
                fields.insert(key.to_owned(), json!(text));
            }
            (Value::String(_), expression) => match expression.template() {
                Some(template) if templates.len() < MAX_CHAIN => templates.push((key, template)),
                _ => unread += 1,
            },
            (other, _) => {
                fields.insert(key.to_owned(), other.clone());
            }
        }
    }
    if unread > 0 {
        notes.add(&format!(
            "{unread} field(s) use an expression or a name that could not be converted; add them in the node editor"
        ));
    }
    if withheld > 0 {
        notes.add(&format!(
            "{withheld} value(s) shaped like a credential were not copied"
        ));
    }
    if !templates.is_empty() {
        notes.add("fields read from the payload are written by template steps, as text");
    }
    let mut nodes = Vec::new();
    if !fields.is_empty() || templates.is_empty() {
        if fields.is_empty() {
            fields.insert("converted".into(), json!(true));
        }
        nodes.push(json!({ "id": id, "kind": "set", "fields": fields }));
    }
    for (key, template) in templates {
        let node = json!({ "id": id, "kind": "transform", "transform": {
            "operation": "template", "template": template, "output_field": key } });
        if fits(&node) {
            nodes.push(node);
        } else {
            notes.add(&format!(
                "the field `{key}` could not be written as a template step"
            ));
        }
    }
    if nodes.is_empty() {
        nodes.push(json!({ "id": id, "kind": "set", "fields": { "converted": true } }));
    }
    Piece {
        nodes,
        ports: Vec::new(),
        placeholder: false,
    }
}

fn credential_header(name: &str) -> bool {
    let lowered = name.to_ascii_lowercase();
    [
        "authorization",
        "cookie",
        "key",
        "token",
        "secret",
        "password",
    ]
    .iter()
    .any(|word| lowered.contains(word))
}

/// A query or body field that carries a credential written out in the
/// export: named like one (`access_token`, `apikey`, `client_secret`,
/// `password`) and holding a fixed text, not a value read from the run.
fn written_credential(name: &str, value: &str) -> bool {
    let lowered = name.to_ascii_lowercase().replace(['-', '_'], "");
    let named = [
        "token",
        "apikey",
        "secret",
        "password",
        "passwd",
        "auth",
        "signature",
        "credential",
    ]
    .iter()
    .any(|word| lowered.contains(word))
        || matches!(lowered.as_str(), "key" | "sig" | "pwd");
    named && !value.is_empty() && !value.contains("{{")
}

/// The URL without the credentials an export may have written into it: a
/// `user:password@` before the host, and query fields named like a
/// credential. `None` when nothing had to be taken out.
fn without_written_credentials(url: &str) -> Option<String> {
    let mut changed = false;
    let (head, query) = match url.split_once('?') {
        Some((head, query)) => (head, Some(query)),
        None => (url, None),
    };
    let mut head = head.to_owned();
    if let Some(scheme) = head.find("://") {
        let rest = &head[scheme + 3..];
        let authority = rest.split('/').next().unwrap_or(rest);
        if let Some(at) = authority.rfind('@')
            && !authority[..at].contains("{{")
        {
            head.replace_range(scheme + 3..scheme + 3 + at + 1, "");
            changed = true;
        }
    }
    let Some(query) = query else {
        return changed.then_some(head);
    };
    let (query, fragment) = match query.split_once('#') {
        Some((query, fragment)) => (query, Some(fragment)),
        None => (query, None),
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let written = written_credential(name, value);
            changed |= written;
            !written
        })
        .collect();
    if !changed {
        return None;
    }
    if !kept.is_empty() {
        head.push('?');
        head.push_str(&kept.join("&"));
    }
    if let Some(fragment) = fragment {
        head.push('#');
        head.push_str(fragment);
    }
    Some(head)
}

/// Name and value pairs of an n8n parameter list, values as templates.
fn pairs(
    parameters: &Value,
    pointer: &str,
    headers: bool,
    skipped: &mut usize,
) -> Map<String, Value> {
    let mut out = Map::new();
    for entry in list(parameters, pointer) {
        let name = text(entry, "name").unwrap_or("");
        let value = entry
            .get("value")
            .map(read_expression)
            .and_then(|value| value.template());
        match value {
            Some(value)
                if !(name.is_empty()
                    || headers && credential_header(name)
                    || written_credential(name, &value)) =>
            {
                out.insert(name.to_owned(), json!(value));
            }
            _ => *skipped += 1,
        }
    }
    out
}

fn http(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {
    let method = text(parameters, "method")
        .or_else(|| text(parameters, "requestMethod"))
        .map(str::to_ascii_uppercase)
        .filter(|method| valid_http_method(method))
        .unwrap_or_else(|| "GET".into());
    let bare = |url: &str| json!({ "id": id, "kind": "http", "http": { "method": method, "url": url, "timeout_ms": 15_000 } });
    if parameters
        .get("authentication")
        .is_some_and(|kind| kind != "none")
    {
        notes.add("credentials are not converted; attach a credential profile");
    }
    let url = parameters
        .get("url")
        .map(read_expression)
        .and_then(|url| url.template());
    let url = url.map(|url| match without_written_credentials(&url) {
        Some(clean) => {
            notes.add("a credential written into the URL (a user and password, or a key in the query) was not copied; attach a credential profile");
            clean
        }
        None => url,
    });
    let Some(url) = url.filter(|url| !url.is_empty() && fits(&bare(url))) else {
        notes.add("the URL is missing or uses an expression that could not be converted; set it in the node editor");
        return Piece::one(bare("https://example.invalid/replace-me"));
    };
    let mut full = bare(&url);
    let mut skipped = 0;
    if parameters.pointer("/options/pagination").is_some() {
        notes.add("pagination is not converted; set it in the HTTP node's Pagination block");
    }
    if parameters.get("sendQuery") == Some(&json!(true)) {
        let query = pairs(
            parameters,
            "/queryParameters/parameters",
            false,
            &mut skipped,
        );
        if !query.is_empty() {
            full["http"]["query_params"] = Value::Object(query);
        }
    }
    if parameters.get("sendHeaders") == Some(&json!(true)) {
        let headers = pairs(
            parameters,
            "/headerParameters/parameters",
            true,
            &mut skipped,
        );
        if !headers.is_empty() {
            full["http"]["headers"] = Value::Object(headers);
        }
    }
    if parameters.get("sendBody") == Some(&json!(true)) {
        let written = text(parameters, "jsonBody")
            .filter(|body| !body.starts_with('=') && !contains_secret_material(body))
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .filter(Value::is_object)
            .map(|mut body| {
                if let Some(fields) = body.as_object_mut() {
                    let before = fields.len();
                    fields.retain(|name, value| {
                        !value
                            .as_str()
                            .is_some_and(|value| written_credential(name, value))
                    });
                    skipped += before - fields.len();
                }
                body
            });
        let fields = pairs(
            parameters,
            "/bodyParameters/parameters",
            false,
            &mut skipped,
        );
        match written {
            Some(body) => full["http"]["body_json"] = body,
            None if !fields.is_empty() => full["http"]["body_json"] = Value::Object(fields),
            None => notes.add("the request body could not be converted; set it in the node editor"),
        }
    }
    if skipped > 0 {
        notes.add(&format!(
            "{skipped} query, header or body value(s) were not copied: an expression that could not be converted, a header that carries a credential, or a query or body field that does (use a credential profile)"
        ));
    }
    if fits(&full) {
        return Piece::one(full);
    }
    notes.add("query, headers and body could not be converted; set them in the node editor");
    Piece::one(bare(&url))
}

/// The fields of an n8n form that can be asked here.
struct FormFields {
    /// Each as a `human_input` field: key, label, type, required, options.
    asked: Vec<Value>,
    /// How many could not be carried.
    left_out: usize,
    /// A dropdown took several choices, and takes one here.
    several: bool,
}

/// Reads `formFields` of an n8n Form Trigger, Form node or Wait node. Text,
/// long text, number, date, e-mail and one-choice fields are carried. A
/// password, a file, a hidden field, custom HTML and a choice of several
/// boxes are not.
fn form_fields(parameters: &Value) -> FormFields {
    let mut fields = FormFields {
        asked: Vec::new(),
        left_out: 0,
        several: false,
    };
    let mut keys = BTreeSet::new();
    for field in list(parameters, "/formFields/values") {
        if fields.asked.len() == crate::workflow_human_input::MAX_FIELDS {
            fields.left_out += 1;
            continue;
        }
        let kind = match text(field, "fieldType").unwrap_or("text") {
            "text" => "text",
            "textarea" => "textarea",
            "number" => "number",
            "date" => "date",
            "email" => "email",
            "dropdown" | "radio" => "select",
            _ => {
                fields.left_out += 1;
                continue;
            }
        };
        let label = text(field, "fieldLabel").unwrap_or("").trim();
        // n8n names an answer by its label; here it has a key made from it.
        let stem = slug(label).replace('-', "_");
        let mut key = stem.clone();
        let mut copy = 2;
        while keys.contains(&key) {
            key = format!("{stem}_{copy}");
            copy += 1;
        }
        let mut asked = json!({
            "key": key,
            "label": label,
            "field_type": kind,
            "required": field.get("requiredField") == Some(&json!(true)),
        });
        if kind == "select" {
            let mut seen = BTreeSet::new();
            let options: Vec<&str> = list(field, "/fieldOptions/values")
                .iter()
                .filter_map(|option| text(option, "option"))
                .map(str::trim)
                .filter(|option| !option.is_empty() && seen.insert(*option))
                .take(32)
                .collect();
            asked["options"] = json!(options);
        }
        let accepted =
            serde_json::from_value::<crate::workflow_human_input::HumanInputField>(asked.clone())
                .is_ok_and(|field| field.validate().is_ok());
        if accepted {
            fields.several |= kind == "select" && field.get("multiselect") == Some(&json!(true));
            keys.insert(key);
            fields.asked.push(asked);
        } else {
            fields.left_out += 1;
        }
    }
    fields
}

const FIELDS_LEFT_OUT: &str = "a password, a file, a hidden field, custom HTML, a choice of several boxes, or more than 16 fields cannot be asked here";

/// A page of an n8n form (a Wait that resumes on a form, or a Form node) as
/// a `human_input` node: the same questions, asked of a person in the
/// Studio. `None` when the page has no field that can be asked here.
fn form_page(id: &str, parameters: &Value, notes: &mut Notes) -> Option<Value> {
    let FormFields {
        asked: fields,
        left_out,
        several,
    } = form_fields(parameters);
    if fields.is_empty() {
        return None;
    }
    // A title or description written as an expression is not carried.
    let plain = |key: &str| {
        text(parameters, key)
            .map(str::trim)
            .filter(|text| !text.is_empty() && !text.starts_with('=') && !text.contains("{{"))
    };
    let mut binding = json!({
        "title": plain("formTitle").unwrap_or(notes.name),
        "instructions": plain("formDescription").unwrap_or("Fill in the form to continue."),
        "fields": fields,
    });
    let node = |binding: &Value| json!({ "id": id, "kind": "human_input", "human_input": binding });
    if !fits(&node(&binding)) {
        // The questions fit; a title or description that does not is replaced.
        binding["title"] = json!("Form");
        binding["instructions"] = json!("Fill in the form to continue.");
        if !fits(&node(&binding)) {
            return None;
        }
    }
    let keys: Vec<&str> = binding["fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|field| field["key"].as_str())
        .collect();
    notes.add(&format!(
        "n8n showed a form page here; it became a human_input node, answered in the Studio and not on a public page. The answers are under `values`, by these keys and not by their labels: {}",
        keys.join(", ")
    ));
    if left_out > 0 {
        notes.add(&format!(
            "{left_out} form field(s) were left out: {FIELDS_LEFT_OUT}"
        ));
    }
    if several {
        notes.add("a dropdown that took several choices takes one here");
    }
    Some(node(&binding))
}

/// What the report says of an n8n Form Trigger. The form that starts a
/// workflow is not part of the workflow here: it is the workflow published
/// as a form app, whose fields are that app's input schema. The report
/// gives that schema, ready to paste.
fn form_trigger(parameters: &Value, notes: &mut Notes) {
    let fields = form_fields(parameters);
    let schema: Vec<Value> = fields
        .asked
        .iter()
        .map(|field| {
            let mut shown = json!({
                "name": field["key"],
                "label": field["label"],
                "type": field["field_type"],
                "required": field["required"],
            });
            if let Some(options) = field.get("options") {
                shown["options"] = options.clone();
            }
            shown
        })
        .collect();
    if schema.is_empty() {
        notes.add("form trigger converted to a manual trigger; publish the workflow as a form app and describe its fields in the app's input schema");
    } else {
        notes.add(&format!(
            "form trigger converted to a manual trigger; publish the workflow as a form app with this input schema, and each answer arrives as `input.<name>`: {}",
            json!({ "fields": schema })
        ));
    }
    if fields.left_out > 0 {
        notes.add(&format!(
            "{} form field(s) were left out: {FIELDS_LEFT_OUT}",
            fields.left_out
        ));
    }
    if fields.several {
        notes.add("a dropdown that took several choices takes one here");
    }
}

/// The length in milliseconds of one of n8n's units of time.
fn unit_ms(unit: &str) -> f64 {
    match unit {
        "minutes" => 60_000.0,
        "hours" => 3_600_000.0,
        "days" => 86_400_000.0,
        _ => 1_000.0,
    }
}

fn wait(id: &str, parameters: &Value, notes: &mut Notes) -> Value {
    let longest = crate::workflow_wait::MAX_DURATION_MS;
    // n8n could also wait for a webhook call, a form or a moment in time.
    // A form becomes a form here, and a wait for a call a wait that a call
    // ends. A moment in time is not a length of time: the node gets a short
    // wait and the report says what it stood for.
    match text(parameters, "resume").unwrap_or("timeInterval") {
        "timeInterval" => {}
        "form" => {
            if let Some(page) = form_page(id, parameters, notes) {
                return page;
            }
            notes.add("n8n waited here for a form whose fields could not be converted; this became a 1 second wait: use a human_input node to wait for a person");
            return json!({ "id": id, "kind": "wait", "wait_ms": 1_000 });
        }
        "webhook" => {
            // n8n held the run until a call came, for as long as it took
            // unless the node set a limit. A wait here has an end: the
            // limit when one was set as a length of time, and the longest
            // wait otherwise.
            let limit = (parameters.get("limitWaitTime").and_then(Value::as_bool) == Some(true)
                && text(parameters, "limitType").unwrap_or("afterTimeInterval")
                    == "afterTimeInterval")
                .then(|| {
                    let amount = parameters
                        .get("resumeAmount")
                        .and_then(Value::as_f64)
                        .unwrap_or(1.0);
                    (amount * unit_ms(text(parameters, "resumeUnit").unwrap_or("hours"))) as i64
                });
            notes.add("n8n waited here for a webhook call; this became a wait that a call to POST /api/runs/{run}/waits/{this node's id}/resume ends early: that address is not n8n's resume URL and takes an editor's sign-in or API key, and when no call comes the run carries on at the end of the wait instead of waiting on");
            if limit.is_none_or(|asked| asked > longest) {
                notes.add("the wait for a call is the longest a wait node allows, 24 hours: n8n had no limit here, a longer one, or a moment in time");
            }
            return json!({ "id": id, "kind": "wait", "wait_ms": limit.unwrap_or(longest).clamp(1, longest) });
        }
        _ => {
            notes.add("n8n waited here until a moment in time; this became a 1 second wait: set the length on the node");
            return json!({ "id": id, "kind": "wait", "wait_ms": 1_000 });
        }
    }
    let amount = parameters
        .get("amount")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let asked = (amount * unit_ms(text(parameters, "unit").unwrap_or("seconds"))) as i64;
    if asked > longest {
        notes.add("the wait was longer than a wait node allows and was shortened to the longest one; use a schedule for longer pauses");
    }
    json!({ "id": id, "kind": "wait", "wait_ms": asked.clamp(1, longest) })
}

/// "At least 5" has no operator here and becomes "more than 4", which is the
/// same for whole numbers and not for 4.5.
fn whole_note(holder: &Value, notes: &mut Notes) {
    fn found(value: &Value) -> bool {
        match value {
            Value::Object(fields) => fields.iter().any(|(key, inner)| {
                (key == "operation"
                    && matches!(
                        inner.as_str(),
                        Some("gte" | "largerEqual" | "lte" | "smallerEqual")
                    ))
                    || found(inner)
            }),
            Value::Array(items) => items.iter().any(found),
            _ => false,
        }
    }
    if found(holder) {
        notes.add("\"at least\" and \"at most\" became \"more than\" and \"less than\" the next whole number: the result differs for values with decimals");
    }
}

fn names(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn list_operation(short: &str, parameters: &Value, notes: &mut Notes) -> Option<Value> {
    let place = json!([LIST_PLACE]);
    Some(match short {
        "sort" => {
            let keys = list(parameters, "/sortFieldsUi/sortField");
            let first = keys.first()?;
            if keys.len() > 1 || text(parameters, "type").is_some_and(|kind| kind != "simple") {
                notes.add("only the first sort field was converted");
            }
            let order = if text(first, "order") == Some("descending") {
                "desc"
            } else {
                "asc"
            };
            json!({ "operation": "sort", "array_path": place, "field": text(first, "fieldName")?, "order": order })
        }
        "limit" => {
            let from = if text(parameters, "keep") == Some("lastItems") {
                "last"
            } else {
                "first"
            };
            let count = parameters
                .get("maxItems")
                .and_then(whole_number)
                .unwrap_or(1);
            json!({ "operation": "limit", "array_path": place, "count": count, "from": from })
        }
        "removeDuplicates" => {
            if text(parameters, "operation").is_some_and(|kind| kind != "removeDuplicateInputItems")
            {
                return None;
            }
            match text(parameters, "compare").unwrap_or("allFields") {
                "allFields" => json!({ "operation": "dedupe", "array_path": place }),
                "selectedFields" => {
                    json!({ "operation": "dedupe", "array_path": place, "keys": names(text(parameters, "fieldsToCompare")?) })
                }
                _ => return None,
            }
        }
        "summarize" => {
            let mut columns = Vec::new();
            for column in list(parameters, "/fieldsToSummarize/values") {
                let function = match text(column, "aggregation").unwrap_or("count") {
                    "count" => "count",
                    "countUnique" => "count_unique",
                    "sum" => "sum",
                    "average" => "avg",
                    "min" => "min",
                    "max" => "max",
                    "append" => "collect",
                    _ => return None,
                };
                let field = text(column, "field")?;
                columns.push(json!({ "function": function, "field": field, "as": format!("{function}_{field}") }));
            }
            let mut binding =
                json!({ "operation": "summarize", "array_path": place, "aggregations": columns });
            match names(text(parameters, "fieldsToSplitBy").unwrap_or("")).as_slice() {
                [] => {}
                [group] => binding["group_by"] = json!(group),
                _ => return None,
            }
            notes.add("summary columns are named `function_field`; n8n named them differently");
            binding
        }
        "splitOut" => match names(text(parameters, "fieldToSplitOut")?).as_slice() {
            [field] => json!({ "operation": "split_out", "array_path": place, "field": field }),
            _ => return None,
        },
        "filter" => {
            let (left, operation, right, kind) = single_condition(parameters)?;
            let (op, path, value, negated) = comparison(left, &operation, &right, &kind)?;
            let [field] = path.as_slice() else {
                return None;
            };
            let matcher = match op {
                "eq" => "equals",
                "contains" | "exists" => op,
                _ => return None,
            };
            let mut binding = json!({ "operation": "filter_array", "array_path": place, "field": field, "matcher": matcher });
            if let Some(value) = value {
                binding["value"] = value;
            }
            (!negated).then_some(binding)?
        }
        _ => return None,
    })
}

fn date_unit(name: &str) -> Option<&'static str> {
    Some(match name.trim_end_matches('s') {
        "second" => "second",
        "minute" => "minute",
        "hour" => "hour",
        "day" => "day",
        "week" => "week",
        "month" => "month",
        "year" => "year",
        _ => return None,
    })
}

/// Whether every letter of a date pattern is a token this runtime writes.
fn known_date_format(format: &str) -> bool {
    const TOKENS: [&str; 24] = [
        "yyyy", "yy", "MMMM", "MMM", "MM", "M", "dd", "d", "EEEE", "EEE", "HH", "H", "hh", "h",
        "a", "mm", "m", "ss", "s", "SSS", "ZZZ", "ZZ", "X", "x",
    ];
    let mut quoted = false;
    let mut run = String::new();
    for ch in format.chars().chain([' ']) {
        if ch == '\'' {
            quoted = !quoted;
        }
        let letter = !quoted && ch.is_ascii_alphabetic();
        if !run.is_empty() && (!letter || !run.ends_with(ch)) {
            if !TOKENS.contains(&run.as_str()) {
                return false;
            }
            run.clear();
        }
        if letter {
            run.push(ch);
        }
    }
    !format.trim().is_empty() && !quoted
}

fn date_operation(parameters: &Value) -> Option<Value> {
    let field = |key: &str| {
        parameters
            .get(key)
            .map(read_expression)?
            .path()
            .map(<[String]>::to_vec)
    };
    let output = |default: &str| {
        text(parameters, "outputFieldName")
            .unwrap_or(default)
            .to_owned()
    };
    Some(
        match text(parameters, "operation").unwrap_or("getCurrentDate") {
            "getCurrentDate" => {
                json!({ "operation": "date_now", "output_field": output("currentDate") })
            }
            operation @ ("addToDate" | "subtractFromDate") => {
                let mut amount = parameters.get("duration").and_then(whole_number)?;
                let unit = match text(parameters, "timeUnit").unwrap_or("days") {
                    "quarters" => {
                        amount = amount.checked_mul(3)?;
                        "month"
                    }
                    unit => date_unit(unit)?,
                };
                if operation == "subtractFromDate" {
                    amount = amount.checked_neg()?;
                }
                json!({ "operation": "date_add", "value_path": field("magnitude")?, "amount": amount, "unit": unit,
                    "output_field": output("newDate") })
            }
            "formatDate" => {
                let format = match text(parameters, "format").unwrap_or("MM/dd/yyyy") {
                    "custom" => text(parameters, "customFormat")?,
                    preset => preset,
                };
                if !known_date_format(format) {
                    return None;
                }
                json!({ "operation": "date_format", "value_path": field("date")?, "format": format,
                    "output_field": output("formattedDate") })
            }
            "getTimeBetweenDates" => {
                let [unit] = list(parameters, "/units") else {
                    return None;
                };
                json!({ "operation": "date_diff", "value_path": field("startDate")?, "other_path": field("endDate")?,
                    "unit": date_unit(unit.as_str()?)?, "output_field": output("timeDifference") })
            }
            "extractDate" => {
                let part = text(parameters, "part").unwrap_or("month");
                json!({ "operation": "date_extract", "value_path": field("date")?, "part": date_unit(part)?,
                    "output_field": output("datePart") })
            }
            "roundDate" => {
                let rounding = if text(parameters, "mode") == Some("roundUp") {
                    "up"
                } else {
                    "down"
                };
                let unit = text(parameters, "toNearest")
                    .or_else(|| text(parameters, "to"))
                    .unwrap_or("month");
                json!({ "operation": "date_round", "value_path": field("date")?, "unit": date_unit(unit)?,
                    "rounding": rounding, "output_field": output("roundedDate") })
            }
            _ => return None,
        },
    )
}

fn crypto_operation(parameters: &Value, notes: &mut Notes) -> Option<Value> {
    let output = text(parameters, "dataPropertyName").unwrap_or("data");
    let action = text(parameters, "action").unwrap_or("hash");
    if action == "generate" {
        return (text(parameters, "encodingType").unwrap_or("uuid") == "uuid")
            .then(|| json!({ "operation": "uuid", "output_field": output }));
    }
    if !matches!(action, "hash" | "hmac") {
        return None;
    }
    let algorithm = match text(parameters, "type").unwrap_or("MD5") {
        "SHA256" => "sha256",
        "SHA384" => "sha384",
        "SHA512" => "sha512",
        other => {
            notes.add(&format!(
                "{other} is not available here: SHA-256, SHA-384 and SHA-512 are"
            ));
            return None;
        }
    };
    let value = parameters.get("value").map(read_expression)?;
    let mut binding = json!({ "operation": "hash", "value_path": value.path()?, "algorithm": algorithm,
        "encoding": if text(parameters, "encoding") == Some("base64") { "base64" } else { "hex" },
        "output_field": output });
    if action == "hmac" {
        binding["key_env"] = json!(HMAC_KEY_ENV);
        notes.add(&format!(
            "the HMAC secret was not copied: put it in an environment variable of the server and write the variable's name in Key variable (`{HMAC_KEY_ENV}` was written)"
        ));
    }
    Some(binding)
}

fn stop(parameters: &Value, notes: &mut Notes) -> Value {
    let message = parameters
        .get("errorMessage")
        .filter(|_| text(parameters, "errorType").unwrap_or("errorMessage") == "errorMessage")
        .map(read_expression)
        .and_then(|message| message.template())
        .map(|message| message.trim().chars().take(500).collect::<String>())
        .filter(|message| !message.is_empty());
    let message = message.unwrap_or_else(|| {
        notes.add("the error message could not be converted; write it in the node editor");
        "Stopped by the workflow".into()
    });
    json!({ "operation": "stop_error", "template": message })
}

/// A line of addresses as n8n writes one: `Ana <ana@example.com>, bo@example.com`.
/// The names are left out, for a notify node takes plain addresses; the second
/// value says whether any was. A line with `{{...}}` is kept as it is written.
fn address_line(value: &Value) -> Option<(String, bool)> {
    let line = read_expression(value).template()?;
    if line.contains("{{") {
        return Some((line, false));
    }
    let mut named = false;
    let mut found = Vec::new();
    for part in line.split([',', ';']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let address = match part.rsplit_once('<') {
            Some((_, rest)) => {
                named = true;
                rest.strip_suffix('>')?.trim()
            }
            None => part,
        };
        if !crate::notify_email::valid_address(address) {
            return None;
        }
        found.push(address.to_owned());
    }
    Some((found.join(", "), named))
}

/// n8n's Send Email node as a notify node on the email channel. The account is
/// a credential in n8n and is in no export: the server is the variable
/// `SMTP_URL_ENV`, for the operator to set, and until then nothing is sent.
fn send_email(id: &str, parameters: &Value, notes: &mut Notes) -> Piece {
    if text(parameters, "operation") == Some("sendAndWait") {
        notes.add("n8n sent a message and waited for an answer by e-mail; that is not converted: use a human_input node, or the Approvals Inbox");
        return keep_placeholder(id, "emailSend");
    }
    let options = parameters.get("options").unwrap_or(&Value::Null);
    // Older versions of the node kept copies beside the other fields.
    let option = |key: &str| options.get(key).or_else(|| parameters.get(key));
    let filled = |value: &&Value| value.as_str().is_some_and(|text| !text.trim().is_empty());
    let mut notify = json!({
        "channel": "email", "severity": "info", "dry_run": true, "smtp_url_env": SMTP_URL_ENV,
    });
    let mut names_left_out = false;
    for (key, field, needed) in [
        ("toEmail", "email_to", true),
        ("ccEmail", "email_cc", false),
        ("bccEmail", "email_bcc", false),
    ] {
        let Some(value) = option(key).filter(filled) else {
            if needed {
                notes.add("no address to send to was found; write it in the node editor");
            }
            continue;
        };
        match address_line(value) {
            Some((line, named)) if !line.is_empty() && line.len() <= crate::notify_email::MAX_TO_LINE => {
                names_left_out |= named;
                notify[field] = json!(line);
            }
            _ => notes.add(&format!("the addresses of `{key}` could not be converted; write them in the node editor (`{field}`)")),
        }
    }
    // One fixed address each: the sender, and where an answer goes.
    for (key, field) in [("fromEmail", "email_from"), ("replyTo", "email_reply_to")] {
        let Some(value) = option(key).filter(filled) else {
            if key == "fromEmail" {
                notes.add("no sender address was found; write it in the node editor");
            }
            continue;
        };
        match address_line(value) {
            Some((line, named))
                if !line.contains(',')
                    && (field == "email_reply_to" || !line.contains("{{"))
                    && !line.is_empty() =>
            {
                names_left_out |= named;
                notify[field] = json!(line);
            }
            _ => notes.add(&format!(
                "`{key}` is not one plain address; write it in the node editor (`{field}`)"
            )),
        }
    }
    if names_left_out {
        notes.add("names written beside addresses (`Ana <ana@example.com>`) were left out: a message here names plain addresses only");
    }
    let subject = parameters
        .get("subject")
        .map(read_expression)
        .and_then(|subject| subject.template())
        .map(|subject| subject.trim().chars().take(160).collect::<String>())
        .filter(|subject| !subject.is_empty());
    notify["title"] = json!(subject.unwrap_or_else(|| {
        notes.add("the subject could not be converted; write it in the node editor (the title)");
        notes.name.chars().take(160).collect()
    }));
    // Since version 2 the node sends HTML unless told otherwise.
    let format = text(parameters, "emailFormat")
        .or_else(|| text(options, "emailFormat"))
        .unwrap_or(
            if parameters.get("html").is_some() && parameters.get("text").is_none() {
                "html"
            } else {
                "text"
            },
        );
    let body = (format != "html")
        .then(|| parameters.get("text"))
        .flatten()
        .map(read_expression)
        .and_then(|body| body.template())
        .filter(|body| !body.trim().is_empty() && body.chars().count() <= 4_096);
    if format != "text" {
        notes.add("the HTML form of the message is not converted: a message here is plain text");
    }
    notify["message"] = json!(body.unwrap_or_else(|| {
        notes.add("the text of the message could not be converted; write it in the node editor (the message)");
        "Write this message.".into()
    }));
    if option("attachments").is_some_and(|value| filled(&value)) {
        notes.add("attachments are not converted: a message here carries no file");
    }
    if option("allowUnauthorizedCerts") == Some(&json!(true)) {
        notes.add("n8n accepted any certificate from the mail server; here the certificate is always checked");
    }
    notes.add(&format!("the mail account is a credential in n8n and is not in an export: set the variable {SMTP_URL_ENV} (smtps://user:password@host) and switch Dry run off; until then the message is shown and not sent"));
    let node = json!({ "id": id, "kind": "notify", "notify": notify });
    if fits(&node) {
        Piece::one(node)
    } else {
        notes.add(
            "the message's settings were not accepted as converted; rebuild it on a notify node",
        );
        keep_placeholder(id, "emailSend")
    }
}

fn respond(parameters: &Value, notes: &mut Notes) -> Value {
    let mut binding = json!({ "operation": "respond" });
    let options = parameters.get("options").unwrap_or(&Value::Null);
    let mut status = options.get("responseCode").and_then(whole_number);
    let mut headers = BTreeMap::new();
    for entry in list(options, "/responseHeaders/entries") {
        let value = entry
            .get("value")
            .map(read_expression)
            .and_then(|value| value.template());
        let (Some(name), Some(value)) = (text(entry, "name"), value) else {
            notes.add("a response header could not be converted");
            continue;
        };
        let single = BTreeMap::from([(name.to_owned(), value.clone())]);
        if crate::webhook_response::validate_headers(&single).is_ok() {
            headers.insert(name.to_owned(), value);
        } else {
            notes.add(&format!(
                "the response header `{name}` cannot be set by a workflow here"
            ));
        }
    }
    let body = parameters.get("responseBody").map(read_expression);
    match text(parameters, "respondWith").unwrap_or("firstIncomingItem") {
        "noData" => {}
        "text" => match body.and_then(|body| body.template()) {
            Some(template) if !template.is_empty() => binding["template"] = json!(template),
            _ => notes.add("the response text could not be converted; write it in Body text"),
        },
        "json" => match body.as_ref().and_then(Expr::path) {
            Some(path) => binding["value_path"] = json!(path),
            None => notes.add(
                "a JSON body written as text is not converted: put the value in the payload and point Body from path at it",
            ),
        },
        "redirect" => {
            let target = parameters.get("redirectURL").map(read_expression).and_then(|url| url.template());
            match target.filter(|url| url.starts_with("http://") || url.starts_with("https://") || url.starts_with("{{")) {
                Some(url) => {
                    headers.insert("Location".into(), url);
                    status = status.or(Some(307));
                }
                None => notes.add("the redirect address could not be converted; write it in a Location header"),
            }
        }
        "firstIncomingItem" | "allIncomingItems" => notes.add(
            "n8n answered with the incoming item; choose the field to send in Body from path",
        ),
        "binary" => notes.add(
            "n8n answered with a file carried by the item; here a respond step answers with a file of the File Vault: set Sent as to a file and give its id. Until then the step answers without a body",
        ),
        _ => notes.add("this kind of response (a signed token) is not available; the step answers without a body"),
    }
    if let Some(status) = status {
        binding["status_code"] = json!(status);
    }
    if !headers.is_empty() {
        binding["headers"] = json!(headers);
    }
    binding
}

/// One n8n node as nodes here, with a note when what was written reads the clock.
fn node(
    kind: &str,
    id: &str,
    source: &Value,
    zone: Option<&str>,
    pending: &mut Vec<Value>,
) -> Option<Piece> {
    let mut piece = convert_node(kind, id, source, zone, pending)?;
    if piece
        .nodes
        .iter()
        .any(|node| node.to_string().contains("{{$now"))
    {
        let name = source.get("name").and_then(Value::as_str).unwrap_or(id);
        // The workflow's own time zone, where this system knows it.
        let zoned = zone.filter(|zone| {
            zone.len() <= 64
                && !zone.contains(['"', '\\', '|', '{', '}'])
                && crate::schedule_zone::zone(zone).is_ok()
        });
        let reason = match zoned {
            Some(zone) => {
                piece
                    .nodes
                    .iter_mut()
                    .for_each(|node| on_the_clock_of(node, zone));
                "`$now` is read in the time zone of the n8n workflow (`date_in`)"
            }
            None => CLOCK_NOTE,
        };
        pending.push(json!({ "node": name, "type": kind, "reason": reason }));
    }
    Some(piece)
}

/// Puts `date_in` after every `$now` in the texts of a converted node, so
/// that the clock is read in `zone` as n8n read it. A token that already has
/// as many functions as a token may have is left as it is.
fn on_the_clock_of(value: &mut Value, zone: &str) {
    match value {
        Value::String(text) if text.contains("{{$now") => {
            let mut written = String::with_capacity(text.len() + 32);
            let mut rest = text.as_str();
            while let Some(start) = rest.find("{{$now") {
                let (before, token) = rest.split_at(start + "{{$now".len());
                written.push_str(before);
                let end = token.find("}}").unwrap_or(token.len());
                let calls = token[..end].matches(" | ").count();
                let whole = token.starts_with("}}") || token.starts_with(" | ");
                if whole && calls < crate::expression_filters::MAX_CALLS {
                    written.push_str(&format!(" | date_in: \"{zone}\""));
                }
                rest = token;
            }
            written.push_str(rest);
            *text = written;
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| on_the_clock_of(item, zone)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|field| on_the_clock_of(field, zone)),
        _ => {}
    }
}

fn convert_node(
    kind: &str,
    id: &str,
    source: &Value,
    zone: Option<&str>,
    pending: &mut Vec<Value>,
) -> Option<Piece> {
    let empty = json!({});
    let parameters = source.get("parameters").unwrap_or(&empty);
    let name = source.get("name").and_then(Value::as_str).unwrap_or(id);
    let short = kind.rsplit('.').next().unwrap_or(kind);
    let mut notes = Notes {
        name,
        kind,
        pending,
    };
    let manual = || json!({ "id": id, "kind": "trigger", "trigger": { "trigger_type": "manual" } });
    Some(match short {
        "noOp" | "stickyNote" => return None,
        "manualTrigger" | "start" => Piece::one(manual()),
        "webhook" => Piece::one(webhook(id, parameters, &mut notes)),
        "scheduleTrigger" => Piece::one(schedule(id, parameters, zone, &mut notes)),
        "executeWorkflowTrigger" => {
            notes.add("n8n started this workflow from another one; here a subworkflow node calls it, and it starts with a manual trigger");
            Piece::one(manual())
        }
        "errorTrigger" => {
            notes.add("n8n ran this workflow when another one failed; here name it as the error workflow of that one, and it starts with a manual trigger");
            Piece::one(manual())
        }
        "chatTrigger" => {
            notes.add("chat trigger converted to a manual trigger; pick the workflow in a chat thread or publish it as an app to chat with it. The message arrives as `prompt` here (n8n: `chatInput`)");
            Piece::one(manual())
        }
        "cron" => {
            notes.add("trigger converted to a manual trigger; recreate the webhook or schedule in the Trigger Inspector");
            Piece::one(manual())
        }
        "formTrigger" => {
            form_trigger(parameters, &mut notes);
            Piece::one(manual())
        }
        "httpRequest" => http(id, parameters, &mut notes),
        "emailSend" => send_email(id, parameters, &mut notes),
        "set" | "editFields" => set(id, parameters, &mut notes),
        "wait" => Piece::one(wait(id, parameters, &mut notes)),
        // The next page of an n8n form. Its closing page asks nothing.
        "form" if text(parameters, "operation").unwrap_or("page") == "page" => {
            match form_page(id, parameters, &mut notes) {
                Some(page) => Piece::one(page),
                None => {
                    notes.add("this form page has no field that could be converted; rebuild it with a human_input node");
                    keep_placeholder(id, short)
                }
            }
        }
        "if" => condition(id, parameters, &mut notes),
        "switch" => switch(id, parameters, &mut notes),
        "sort" | "limit" | "removeDuplicates" | "summarize" | "splitOut" | "filter" => {
            match list_operation(short, parameters, &mut notes) {
                Some(binding) => {
                    let piece = transform(id, short, binding, &mut notes);
                    if !piece.placeholder {
                        notes.add(ITEMS_NOTE);
                    }
                    piece
                }
                None => {
                    notes.add("this list operation's settings have no equivalent; rebuild it on a transform node");
                    keep_placeholder(id, short)
                }
            }
        }
        "dateTime" => match date_operation(parameters) {
            Some(mut binding) => {
                // Calendar months and years depend on the workflow's zone.
                // Elapsed seconds through weeks do not, as before.
                let zoned = zone.filter(|zone| {
                    (binding["operation"] != json!("date_diff")
                        || matches!(binding["unit"].as_str(), Some("month" | "year")))
                        && crate::schedule_zone::zone(zone).is_ok()
                });
                if let Some(zone) = zoned {
                    binding["utc_offset"] = json!(zone);
                }
                let piece = transform(id, short, binding, &mut notes);
                if !piece.placeholder && zoned.is_some() {
                    notes.add("dates are read in the time zone of the n8n workflow");
                } else if !piece.placeholder {
                    notes.add(ZONE_NOTE);
                }
                piece
            }
            None => {
                notes.add("this date operation reads something other than one field of the payload, or has no equivalent; rebuild it on a transform node");
                keep_placeholder(id, short)
            }
        },
        "crypto" => match crypto_operation(parameters, &mut notes) {
            Some(binding) => transform(id, short, binding, &mut notes),
            None => {
                notes.add("this crypto action has no equivalent, or its value is not one field of the payload; rebuild it on a transform node");
                keep_placeholder(id, short)
            }
        },
        "stopAndError" => {
            let binding = stop(parameters, &mut notes);
            transform(id, short, binding, &mut notes)
        }
        "respondToWebhook" => {
            let binding = respond(parameters, &mut notes);
            transform(id, short, binding, &mut notes)
        }
        "code" | "function" | "functionItem" => {
            notes.add("JavaScript is not converted; rewrite the logic in the Python code node");
            // The logic is not carried over: a code node to rewrite counts as a placeholder.
            Piece {
                nodes: vec![
                    json!({ "id": id, "kind": "code", "code": { "language": "python", "script": "result = dict(input)" } }),
                ],
                ports: Vec::new(),
                placeholder: true,
            }
        }
        // A join for now; `settle_joins` decides once the connections are known.
        "merge" => {
            Piece::one(json!({ "id": id, "kind": "join", "inputs": [join_port(0), join_port(1)] }))
        }
        "compareDatasets" => {
            notes
                .add("n8n compared two inputs; here use compare_lists on two lists of one payload");
            keep_placeholder(id, short)
        }
        "aggregate" | "itemLists" | "splitInBatches" | "executeWorkflow" => {
            notes.add("flow-control node kept as a pass-through; rebuild it with a transform, loop or subworkflow node");
            keep_placeholder(id, short)
        }
        _ if kind.contains("langchain") => {
            notes.add("AI node kept as a pass-through: only the AI Agent, the Basic LLM Chain and OpenAI's message-a-model node are converted; rebuild it with an llm or agent node");
            keep_placeholder(id, short)
        }
        _ => {
            notes.add("app node has no direct equivalent; replace it with an http, mcp_tool, or imported API operation");
            keep_placeholder(id, short)
        }
    })
}

/// What n8n keeps under a node's Settings tab, as far as it is carried.
#[derive(Default)]
struct NodeSettings {
    /// The note and whether it is shown on the canvas.
    note: Option<(String, bool)>,
    /// `{"max_retries": …, "backoff_ms": …}`.
    retry: Option<Value>,
    /// The run goes on after an error of this node.
    carry_on: bool,
    route_error: bool,
}

/// Reads Retry On Fail, On Error and the note of an n8n node, and says in
/// `pending` what is not carried as it was.
fn node_settings(source: &Value, name: &str, kind: &str, pending: &mut Vec<Value>) -> NodeSettings {
    let mut settings = NodeSettings::default();
    let mut say =
        |reason: String| pending.push(json!({ "node": name, "type": kind, "reason": reason }));
    if let Some(note) = source.get("notes").and_then(Value::as_str).map(str::trim)
        && !note.is_empty()
    {
        let clean: String = note
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        if crate::model_providers::contains_secret_material(&clean) {
            say("this node's note looks like it holds a credential and was left out".into());
        } else {
            let limit = crate::workflow_node_notes::MAX_NOTE_CHARS;
            if clean.chars().count() > limit {
                say(format!("this node's note was cut to {limit} characters"));
            }
            let kept: String = clean.chars().take(limit).collect();
            settings.note = Some((kept, source.get("notesInFlow") == Some(&json!(true))));
        }
    }
    if source.get("retryOnFail") == Some(&json!(true)) {
        // n8n counts tries (3 unless set) and waits a second between them unless told otherwise.
        let tries = source.get("maxTries").and_then(Value::as_u64).unwrap_or(3);
        let wait = source
            .get("waitBetweenTries")
            .and_then(Value::as_u64)
            .unwrap_or(1_000);
        let most_tries = u64::from(crate::workflow_resilience::MAX_RETRIES) + 1;
        let most_wait = crate::workflow_resilience::MAX_BACKOFF_MS as u64;
        if tries > most_tries || wait > most_wait {
            say(format!(
                "Retry On Fail asked for {tries} tries {wait} ms apart; here a node is tried {most_tries} times at most, {most_wait} ms apart at most"
            ));
        }
        settings.retry = Some(json!({
            "max_retries": tries.clamp(1, most_tries) - 1,
            "backoff_ms": wait.min(most_wait),
        }));
    }
    match source.get("onError").and_then(Value::as_str) {
        Some("continueRegularOutput") => settings.carry_on = true,
        Some("continueErrorOutput") => settings.route_error = true,
        _ => settings.carry_on = source.get("continueOnFail") == Some(&json!(true)),
    }
    settings
}

struct ImportedItemSettings<'a> {
    original: &'a str,
    kind: &'a str,
    stages: Option<(String, String)>,
    once: bool,
    always: bool,
}

fn apply_item_settings(
    workflow: &mut Value,
    requested: &[ImportedItemSettings<'_>],
    direct_graph: bool,
    pending: &mut Vec<Value>,
) {
    if requested.is_empty() {
        return;
    }
    let compatible = direct_graph
        && requested.iter().all(|setting| setting.stages.is_some())
        && workflow["nodes"].as_array().is_some_and(|nodes| {
            nodes.iter().all(|node| {
                matches!(
                    node["kind"].as_str(),
                    Some("manual" | "trigger" | "set" | "condition" | "switch" | "http")
                ) || node["transform"]["operation"] == "template"
                    || node["join_first_produced"] == json!(true)
            })
        });
    if compatible {
        let mut candidate = workflow.clone();
        candidate["schema_version"] = json!(MAX_SCHEMA);
        candidate["item_mode"] = json!(true);
        if let Some(nodes) = candidate["nodes"].as_array_mut() {
            for node in nodes {
                // Only the converter's Set-chain error collectors set this
                // flag. They have one produced branch, so item append keeps
                // exactly that branch's items and their source ports.
                if node["join_first_produced"] == json!(true)
                    && let Some(node) = node.as_object_mut()
                {
                    node.remove("join_first_produced");
                }
                for setting in requested {
                    if let Some((first, last)) = &setting.stages {
                        if setting.once && node["id"] == *first {
                            node["execute_once"] = json!(true);
                        }
                        if setting.always && node["id"] == *last {
                            node["always_output_data"] = json!(true);
                        }
                    }
                }
            }
        }
        if serde_json::from_value::<Workflow>(candidate.clone())
            .is_ok_and(|parsed| parsed.validate_manual().is_ok())
        {
            *workflow = candidate;
            return;
        }
    }
    for setting in requested {
        if setting.once {
            pending.push(json!({ "node": setting.original, "type": setting.kind,
                "reason": "Execute Once made this node run for the first item only in n8n; review item-mode compatibility and set Execute Once manually" }));
        }
        if setting.always {
            pending.push(json!({ "node": setting.original, "type": setting.kind,
                "reason": "Always Output Data requires a compatible item-mode graph; review item-mode compatibility and set it manually" }));
        }
    }
}

/// The schema the converted nodes need: 26 unless a newer feature is used.
fn needed_schema(nodes: &[Value]) -> u32 {
    nodes
        .iter()
        .map(|node| {
            if node["join_first_produced"] == json!(true) {
                return MAX_SCHEMA;
            }
            let tests = node
                .get("predicate")
                .and_then(|predicate| serde_json::from_value::<Predicate>(predicate.clone()).ok())
                .map_or(BASE_SCHEMA, |predicate| predicate.min_schema());
            if tests > crate::workflow_disabled::IR_VERSION {
                return tests;
            }
            if node["disabled"] == json!(true) || node.get("notes").is_some() {
                return crate::workflow_disabled::IR_VERSION;
            }
            if node.pointer("/trigger/options").is_some() {
                return crate::webhook_options::IR_VERSION;
            }
            if node.pointer("/trigger/response_mode").is_some() {
                return FLOW_VERSION;
            }
            node.pointer("/transform/operation")
                .and_then(|operation| serde_json::from_value::<TransformOp>(operation.clone()).ok())
                .map_or(BASE_SCHEMA, TransformOp::min_schema)
        })
        .fold(BASE_SCHEMA, u32::max)
}

/// The targets of each output of a node, in the export's order, each with
/// the number of the input it enters (a Merge node has several).
fn outputs<'a>(source: &'a Value, name: &str) -> Vec<Vec<(&'a str, usize)>> {
    source
        .pointer("/connections")
        .and_then(|connections| connections.get(name)?.get("main")?.as_array())
        .into_iter()
        .flatten()
        .map(|output| {
            output
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|target| {
                    let input = target.get("index").and_then(Value::as_u64).unwrap_or(0);
                    Some((target.get("node")?.as_str()?, usize::try_from(input).ok()?))
                })
                .collect()
        })
        .collect()
}

/// The nodes an output reaches, looking through nodes that were dropped.
fn reach<'a>(
    source: &'a Value,
    target: (&'a str, usize),
    dropped: &BTreeSet<String>,
    seen: &mut BTreeSet<&'a str>,
    found: &mut Vec<(&'a str, usize)>,
) {
    if !seen.insert(target.0) {
        return;
    }
    if !dropped.contains(target.0) {
        found.push(target);
        return;
    }
    for next in outputs(source, target.0).into_iter().flatten() {
        reach(source, next, dropped, seen, found);
    }
}

/// The port of a join that stands for input `index` of an n8n Merge node.
fn join_port(index: usize) -> String {
    format!("input{}", index + 1)
}

/// Whether `to` can be reached from `from` along the edges.
fn leads_to(edges: &[Value], from: &str, to: &str) -> bool {
    let mut seen = BTreeSet::new();
    let mut open = vec![from];
    while let Some(at) = open.pop() {
        if at == to {
            return true;
        }
        if seen.insert(at) {
            open.extend(
                edges
                    .iter()
                    .filter(|edge| edge["from"] == json!(at))
                    .filter_map(|edge| edge["to"].as_str()),
            );
        }
    }
    false
}

/// Settles the joins that Merge nodes became, once every connection is
/// known. A join needs two or more inputs with one connection each, and no
/// connection from a node that comes after it. A Merge that is left with
/// fewer becomes a pass-through. Returns how many did.
fn settle_joins(
    converted: &mut [Value],
    edges: &mut Vec<Value>,
    pending: &mut Vec<Value>,
) -> usize {
    let mut passed = 0;
    for node in converted.iter_mut().filter(|node| node["kind"] == "join") {
        let id = node["id"].as_str().unwrap_or_default().to_owned();
        // A connection that would close a loop cannot be an input of a join.
        let looped: Vec<Value> = edges
            .iter()
            .filter(|edge| edge["to"] == json!(id))
            .filter(|edge| leads_to(edges, &id, edge["from"].as_str().unwrap_or_default()))
            .cloned()
            .collect();
        for edge in &looped {
            pending.push(json!({ "node": id, "type": "connection",
                "reason": format!("connection from `{}` dropped: it comes back from a node after the merge, and a workflow here has no loops; use a loop node",
                    edge["from"].as_str().unwrap_or_default()) }));
        }
        edges.retain(|edge| !looped.contains(edge));
        let mut ports: Vec<String> = edges
            .iter()
            .filter(|edge| edge["to"] == json!(id))
            .filter_map(|edge| edge["to_port"].as_str().map(str::to_owned))
            .collect();
        ports.sort_by_key(|port| {
            port.trim_start_matches("input")
                .parse::<usize>()
                .unwrap_or(0)
        });
        if ports.len() > MAX_JOIN_INPUTS {
            let extra = ports.split_off(MAX_JOIN_INPUTS);
            edges.retain(|edge| {
                edge["to"] != json!(id) || !extra.iter().any(|port| edge["to_port"] == json!(port))
            });
            pending.push(json!({ "node": id, "type": "connection",
                "reason": format!("a join takes {MAX_JOIN_INPUTS} inputs; {} more were dropped", extra.len()) }));
        }
        if ports.len() >= 2 {
            node["inputs"] = json!(ports);
            pending.push(json!({ "node": id, "type": "merge",
                "reason": "n8n merged the items of its inputs; the join here waits for its branches and hands on what each produced under `inputs`, in order (`inputs.0.value`, `inputs.1.value`; a branch that did not run has `state: skipped`). Point the next step at the field it needs" }));
            continue;
        }
        // Fewer than two inputs: what arrives passes through.
        *node = json!({ "id": id, "kind": "set", "fields": { "converted_from": "merge" } });
        for edge in edges.iter_mut().filter(|edge| edge["to"] == json!(id)) {
            edge["to_port"] = json!("main");
        }
        pending.push(json!({ "node": id, "type": "merge",
            "reason": "fewer than two inputs of this merge are connected here; it was kept as a pass-through" }));
        passed += 1;
    }
    passed
}

/// Route errors from an expanded chain into a Join that preserves the first
/// failed step's payload. The remaining actions are skipped by normal port
/// resolution. Only bounded Set/template chains use this conversion.
fn route_expanded_error(
    stages: &[String],
    nodes: &mut Vec<Value>,
    edges: &mut Vec<Value>,
    taken: &mut BTreeSet<String>,
) -> bool {
    if !(2..=MAX_JOIN_INPUTS).contains(&stages.len())
        || nodes.len() >= MAX_NODES
        || edges.len() + stages.len() >= MAX_NODES
    {
        return false;
    }
    let stem: String = stages[0].chars().take(47).collect();
    let Some(collector) = (1..=MAX_NODES)
        .map(|index| format!("{stem}-errors-{index}"))
        .find(|id| taken.insert(id.clone()))
    else {
        return false;
    };
    for edge in edges.iter_mut().filter(|edge| {
        edge["from"].as_str() == stages.last().map(String::as_str) && edge["from_port"] == "error"
    }) {
        edge["from"] = json!(collector);
        edge["from_port"] = json!("main");
    }
    let ports: Vec<String> = (0..stages.len()).map(join_port).collect();
    for (id, port) in stages.iter().zip(&ports) {
        if let Some(node) = nodes.iter_mut().find(|node| node["id"] == *id) {
            node["on_error"] = json!("route_error");
        }
        edges.push(json!({ "from": id, "from_port": "error", "to": collector, "to_port": port }));
    }
    nodes.push(json!({
        "id": collector, "kind": "join", "inputs": ports, "join_first_produced": true
    }));
    true
}

/// Best-effort conversion of an exported n8n workflow. Returns the workflow
/// document plus a report of mapped nodes and what still needs attention.
pub fn convert_n8n(source: &Value) -> Result<Value> {
    convert_n8n_with(source, &Models::default())
}

/// `convert_n8n`, with the model providers its AI nodes may point at.
pub fn convert_n8n_with(source: &Value, models: &Models) -> Result<Value> {
    let nodes = source
        .get("nodes")
        .and_then(Value::as_array)
        .filter(|nodes| !nodes.is_empty() && nodes.len() <= 200)
        .ok_or_else(|| Error::Invalid("n8n export must contain 1 to 200 nodes".into()))?;
    let name = source
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Imported n8n workflow");
    // The time zone the workflow was given in its settings, if it was.
    let zone = source.pointer("/settings/timezone").and_then(Value::as_str);
    let mut pending = Vec::new();
    let mut mapped = Vec::new();
    // Original name -> (first id, last id, port of each output).
    let mut pieces: BTreeMap<&str, (String, String, Vec<String>)> = BTreeMap::new();
    let mut taken = BTreeSet::new();
    let mut converted = Vec::new();
    let mut edges = Vec::new();
    let mut has_parent = BTreeSet::new();
    let mut dropped = BTreeSet::new();
    let mut placeholders = 0;
    let mut error_routes = BTreeMap::new();
    let mut item_settings = Vec::new();
    let mut compatible_item_switches = true;
    // What n8n connected under its AI nodes (a model, tools, a memory) is
    // read with the node it belongs to and has no place of its own.
    let attached = ai::Attached::read(source, nodes);
    let mut folded = BTreeSet::new();
    let chat = nodes.iter().any(|node| {
        node.get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.ends_with(".chatTrigger"))
    });
    for (index, source_node) in nodes.iter().enumerate() {
        let original = source_node
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("node");
        let kind = source_node
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let mut id = slug(original);
        if taken.contains(&id) {
            id = format!("{}-{index}", id.chars().take(56).collect::<String>());
        }
        if attached.is_sub(original) {
            dropped.insert(original.to_owned());
            folded.insert(original.to_owned());
            continue;
        }
        let piece = match ai::convert(
            kind,
            &id,
            source_node,
            &attached,
            models,
            chat,
            &mut pending,
        ) {
            Some(piece) => Some(piece),
            None => node(kind, &id, source_node, zone, &mut pending),
        };
        let Some(piece) = piece else {
            dropped.insert(original.to_owned());
            continue;
        };
        placeholders += usize::from(piece.placeholder);
        // A node switched off in n8n stays switched off, where a node of its
        // kind can be: otherwise it would run here, so the report says so.
        let off = source_node.get("disabled") == Some(&json!(true));
        let settings = node_settings(source_node, original, kind, &mut pending);
        let once = source_node.get("executeOnce") == Some(&json!(true));
        let always = source_node.get("alwaysOutputData") == Some(&json!(true));
        let imported_switch = kind.rsplit('.').next() == Some("switch");
        if imported_switch {
            compatible_item_switches &=
                item_switch_compatible(source_node.get("parameters").unwrap_or(&Value::Null));
        }
        let compatible_settings = !piece.placeholder
            && !off
            && piece.nodes.iter().all(|node| {
                matches!(node["kind"].as_str(), Some("set" | "condition" | "http"))
                    || node["transform"]["operation"] == "template"
                    || (imported_switch && !always && node["kind"] == "switch")
            });
        let mut ids = Vec::new();
        let native_start = converted.len();
        for (step, mut value) in piece.nodes.into_iter().enumerate() {
            let root = matches!(value["kind"].as_str(), Some("manual" | "trigger"));
            if step == 0
                && let Some((note, shown)) = &settings.note
            {
                value["notes"] = json!(note);
                if *shown {
                    value["notes_in_flow"] = json!(true);
                }
            }
            if !root {
                if let Some(retry) = &settings.retry {
                    value["retry"] = retry.clone();
                }
                if settings.carry_on {
                    value["on_error"] = json!("continue");
                }
            }
            if off {
                let written = serde_json::from_value(value["kind"].clone()).ok();
                if written.is_some_and(crate::workflow_disabled::can_deactivate) {
                    value["disabled"] = json!(true);
                } else if step == 0 {
                    pending.push(json!({ "node": original, "type": kind,
                        "reason": "this node was deactivated in n8n and a node of its kind cannot be deactivated here: it will run" }));
                }
            }
            let mut own = id.clone();
            if step > 0 {
                let stem: String = id.chars().take(52).collect();
                own = (step + 1..)
                    .map(|number| format!("{stem}-{number}"))
                    .find(|candidate| !taken.contains(candidate))
                    .unwrap_or_default();
                value["id"] = json!(own);
            }
            taken.insert(own.clone());
            if let Some(previous) = ids.last() {
                edges.push(
                    json!({ "from": previous, "from_port": "main", "to": own, "to_port": "main" }),
                );
                has_parent.insert(own.clone());
            }
            ids.push(own);
            converted.push(value);
        }
        let first = ids.first().cloned().unwrap_or_default();
        let last = ids.last().cloned().unwrap_or_default();
        if once || always {
            item_settings.push(ImportedItemSettings {
                original,
                kind,
                stages: compatible_settings.then(|| (first.clone(), last.clone())),
                once,
                always,
            });
        }
        let head = converted.iter().find(|value| value["id"] == json!(first));
        let mut entry = json!({ "node": original, "type": kind, "id": first,
            "kind": head.map_or(Value::Null, |value| value["kind"].clone()), "placeholder": piece.placeholder });
        if ids.len() > 1 {
            entry["nodes"] = json!(ids);
        }
        if settings.route_error {
            let direct = ids.len() == 1
                && !piece.placeholder
                && head.is_some_and(|node| {
                    !matches!(node["kind"].as_str(), Some("manual" | "trigger" | "join"))
                });
            let expanded = ids.len() > 1
                && !off
                && !piece.placeholder
                && converted[native_start..].iter().all(|node| {
                    node["kind"] == "set" || node["transform"]["operation"] == "template"
                });
            error_routes.insert(
                original,
                (last.clone(), kind, direct, expanded.then(|| ids.clone())),
            );
        }
        mapped.push(entry);
        pieces.insert(original, (first, last, piece.ports));
    }
    let joins: BTreeSet<String> = converted
        .iter()
        .filter(|node| node["kind"] == "join")
        .filter_map(|node| node["id"].as_str().map(str::to_owned))
        .collect();
    let mut join_inputs = BTreeSet::new();
    // Reddington steps have one predecessor: keep the first edge into each node.
    for source_node in nodes {
        let from = source_node
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("node");
        let Some((_, from_id, ports)) = pieces.get(from) else {
            continue;
        };
        for (index, targets) in outputs(source, from).into_iter().enumerate() {
            let port = if error_routes.contains_key(from) && index == ports.len().max(1) {
                "error"
            } else {
                ports.get(index).map_or("main", String::as_str)
            };
            let mut found = Vec::new();
            for target in targets {
                reach(source, target, &dropped, &mut BTreeSet::new(), &mut found);
            }
            for (to, input) in found {
                let Some((to_id, ..)) = pieces.get(to) else {
                    continue;
                };
                // Each input of a Merge takes one connection of its own.
                if joins.contains(to_id) {
                    if to_id == from_id || !join_inputs.insert((to_id.clone(), input)) {
                        pending.push(json!({ "node": to, "type": "connection",
                            "reason": format!("extra connection from `{from}` into input {} of the merge dropped; an input takes one connection", input + 1) }));
                        continue;
                    }
                    has_parent.insert(to_id.clone());
                    edges.push(json!({ "from": from_id, "from_port": port, "to": to_id, "to_port": join_port(input) }));
                    continue;
                }
                if to_id == from_id || !has_parent.insert(to_id.clone()) {
                    pending.push(json!({ "node": to, "type": "connection",
                        "reason": format!("extra incoming connection from `{from}` dropped; use a join node to merge branches") }));
                    continue;
                }
                edges.push(
                    json!({ "from": from_id, "from_port": port, "to": to_id, "to_port": "main" }),
                );
            }
        }
    }
    let passed = settle_joins(&mut converted, &mut edges, &mut pending);
    placeholders += passed;
    // A merge left without any connection starts at the root like any other.
    has_parent.retain(|id| !joins.contains(id) || edges.iter().any(|edge| edge["to"] == json!(id)));
    for entry in mapped.iter_mut() {
        let settled = converted.iter().find(|node| node["id"] == entry["id"]);
        if let Some(node) = settled.filter(|node| entry["kind"] == "join" && node["kind"] != "join")
        {
            entry["kind"] = node["kind"].clone();
            entry["placeholder"] = json!(true);
        }
    }
    // One trigger root: anything else without a parent hangs off it.
    let trigger = converted
        .iter()
        .find(|node| node["kind"] == "trigger")
        .and_then(|node| node["id"].as_str().map(str::to_owned));
    let root = match trigger {
        Some(id) => id,
        None => {
            converted.insert(0, json!({ "id": "start", "kind": "trigger", "trigger": { "trigger_type": "manual" } }));
            pending.push(json!({ "node": "start", "type": "trigger", "reason": "no trigger found; a manual trigger was added" }));
            "start".into()
        }
    };
    let mut orphans = Vec::new();
    converted.retain(|node| {
        let id = node["id"].as_str().unwrap_or("");
        if id == root || has_parent.contains(id) {
            return true;
        }
        if node["kind"] == "trigger" {
            orphans.push(id.to_owned());
            return false;
        }
        edges.push(json!({ "from": root, "from_port": "main", "to": id, "to_port": "main" }));
        true
    });
    for orphan in &orphans {
        // What an extra trigger started now starts at the root.
        for edge in edges
            .iter_mut()
            .filter(|edge| edge["from"] == json!(orphan))
        {
            edge["from"] = json!(root);
        }
        pending.push(json!({ "node": orphan, "type": "trigger", "reason": "additional trigger dropped; a workflow has one root" }));
    }
    let known: BTreeSet<&str> = converted
        .iter()
        .filter_map(|node| node["id"].as_str())
        .collect();
    edges.retain(|edge| {
        known.contains(edge["from"].as_str().unwrap_or(""))
            && known.contains(edge["to"].as_str().unwrap_or(""))
    });
    let mut unresolved_error = false;
    for (original, (id, kind, direct, stages)) in error_routes {
        let wired = edges
            .iter()
            .any(|edge| edge["from"] == id && edge["from_port"] == "error");
        if direct
            && wired
            && let Some(node) = converted.iter_mut().find(|node| node["id"] == id)
        {
            node["on_error"] = json!("route_error");
        } else if !(wired
            && stages.is_some_and(|stages| {
                route_expanded_error(&stages, &mut converted, &mut edges, &mut taken)
            }))
        {
            unresolved_error = true;
            pending.push(json!({ "node": original, "type": kind,
                "reason": "this node sent its errors to a second output in n8n; it needs a directly mapped node with an error branch (On error: Route error branch)" }));
        }
    }
    let mut workflow = json!({
        "schema_version": needed_schema(&converted),
        "id": slug(name),
        "name": name.chars().take(120).collect::<String>(),
        "permission_mode": "plan",
        "nodes": converted,
        "edges": edges,
    });
    // The time one execution may take, where the n8n workflow's settings give one.
    if let Some(seconds) = source
        .pointer("/settings/executionTimeout")
        .and_then(Value::as_f64)
        .filter(|seconds| *seconds >= 1.0)
    {
        let most = f64::from(crate::run_limits::MAX_SECONDS);
        workflow["limits"] = json!({ "max_seconds": seconds.min(most) as u32 });
        if seconds > most {
            pending.push(
                json!({ "node": "(workflow settings)", "type": "executionTimeout",
                "reason": "timeout above 7 days lowered to 7 days" }),
            );
        }
    }
    // "Do not save" for successful or failed executions. Here a run is always
    // listed; what it carried can be dropped a minute after it ends, which
    // is the nearest setting, and the report says so.
    let mut keep = serde_json::Map::new();
    for (setting, field) in [
        ("saveDataSuccessExecution", "success_minutes"),
        ("saveDataErrorExecution", "failure_minutes"),
    ] {
        if source.pointer(&format!("/settings/{setting}")) == Some(&json!("none")) {
            keep.insert(field.into(), json!(1));
            pending.push(json!({ "node": "(workflow settings)", "type": setting,
                "reason": "n8n does not save these executions; here the run stays listed and its data is removed one minute after it ends" }));
        }
    }
    if !keep.is_empty() {
        workflow["run_keep"] = Value::Object(keep);
    }
    // The zone the workflow reads its clock in. Each schedule, date step and
    // `$now` above was already written with it; the setting keeps what is
    // added to the workflow later on the same clock.
    match zone {
        Some(zone) if crate::workflow_zone::validate(zone).is_ok() => {
            workflow["time_zone"] = json!(zone);
        }
        Some("DEFAULT") => pending.push(json!({ "node": "(workflow settings)", "type": "timezone",
            "reason": "the workflow follows the time zone of its n8n instance, which the export does not carry; here it reads its clock in UTC until a time zone is set" })),
        Some(zone) => pending.push(json!({ "node": "(workflow settings)", "type": "timezone",
            "reason": format!("time zone `{}` cannot be read here; the workflow reads its clock in UTC",
                zone.chars().take(64).collect::<String>()) })),
        None => {}
    }
    let direct_graph = compatible_item_switches
        && placeholders == 0
        && orphans.is_empty()
        && !unresolved_error
        && dropped.iter().all(|node| folded.contains(node));
    apply_item_settings(&mut workflow, &item_settings, direct_graph, &mut pending);
    let validation = serde_json::from_value::<Workflow>(workflow.clone())
        .map_err(|error| error.to_string())
        .and_then(|parsed| {
            parsed
                .validate_manual()
                .map_err(|error| format!("{error:?}"))
        });
    Ok(json!({
        "workflow": workflow,
        "report": {
            "source_nodes": nodes.len(),
            "mapped": mapped,
            "converted": mapped.len() - placeholders,
            "placeholders": placeholders,
            "pending": pending,
            "dropped": dropped.difference(&folded).collect::<Vec<_>>(),
            "attached": folded,
            "valid": validation.is_ok(),
            "validation_error": validation.err(),
            "note": "Best-effort conversion: review every pending item. The workflow is imported in plan mode.",
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n8n(kind: &str, name: &str, parameters: Value) -> Value {
        json!({ "name": name, "type": format!("n8n-nodes-base.{kind}"), "parameters": parameters })
    }

    fn wire(from: &str, outputs: &[&[&str]]) -> (String, Value) {
        let main: Vec<Vec<Value>> = outputs
            .iter()
            .map(|targets| {
                targets
                    .iter()
                    .map(|to| json!({ "node": to, "type": "main", "index": 0 }))
                    .collect()
            })
            .collect();
        (from.to_owned(), json!({ "main": main }))
    }

    fn export(nodes: Vec<Value>, wires: Vec<(String, Value)>) -> Value {
        json!({ "name": "Converted", "nodes": nodes, "connections": Value::Object(wires.into_iter().collect()) })
    }

    #[test]
    fn pagination_of_an_http_node_is_named_and_not_guessed() {
        let converted = convert_n8n(&export(
            vec![
                n8n("manualTrigger", "Go", json!({})),
                n8n(
                    "httpRequest",
                    "Fetch",
                    json!({
                        "url": "https://api.example.com/items",
                        "options": { "pagination": { "pagination": {
                            "paginationMode": "responseContainsNextURL",
                            "nextURL": "={{ $response.body.next }}"
                        } } }
                    }),
                ),
            ],
            vec![wire("Go", &[&["Fetch"]])],
        ))
        .unwrap();
        let http = &find(&converted, "fetch")["http"];
        assert_eq!(http["url"], json!("https://api.example.com/items"));
        assert!(http.get("pagination").is_none(), "{http}");
        let pending = converted["report"]["pending"].to_string();
        assert!(pending.contains("pagination is not converted"), "{pending}");
    }

    #[test]
    fn the_execution_timeout_becomes_the_time_ceiling() {
        let flow = |timeout: Value| {
            let mut source = export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    n8n("noOp", "Pass", json!({})),
                ],
                vec![wire("Go", &[&["Pass"]])],
            );
            source["settings"] = json!({ "executionTimeout": timeout });
            convert_n8n(&source).unwrap()
        };
        let timed = flow(json!(3600));
        assert_eq!(timed["workflow"]["limits"], json!({ "max_seconds": 3600 }));
        assert_eq!(timed["report"]["valid"], json!(true), "{}", timed["report"]);
        // n8n writes -1 for "no timeout"; that, zero and text set nothing.
        for none in [json!(-1), json!(0), json!("3600"), Value::Null] {
            assert!(
                flow(none.clone())["workflow"].get("limits").is_none(),
                "{none}"
            );
        }
        // Longer than this system allows: lowered, and said so.
        let long = flow(json!(2_592_000));
        assert_eq!(
            long["workflow"]["limits"],
            json!({ "max_seconds": 604_800 })
        );
        assert_eq!(long["report"]["valid"], json!(true));
        assert!(
            long["report"]["pending"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["type"] == json!("executionTimeout"))
        );
        // No settings at all: no ceiling.
        let plain =
            convert_n8n(&export(vec![n8n("manualTrigger", "Go", json!({}))], vec![])).unwrap();
        assert!(plain["workflow"].get("limits").is_none());
    }

    #[test]
    fn executions_that_are_not_saved_keep_their_data_for_a_minute() {
        let flow = |settings: Value| {
            let mut source = export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    n8n("noOp", "Pass", json!({})),
                ],
                vec![wire("Go", &[&["Pass"]])],
            );
            source["settings"] = settings;
            convert_n8n(&source).unwrap()
        };
        let quiet =
            flow(json!({ "saveDataSuccessExecution": "none", "saveDataErrorExecution": "all" }));
        assert_eq!(
            quiet["workflow"]["run_keep"],
            json!({ "success_minutes": 1 })
        );
        assert_eq!(quiet["report"]["valid"], json!(true), "{}", quiet["report"]);
        let said = quiet["report"]["pending"].to_string();
        assert!(
            said.contains("saveDataSuccessExecution") && said.contains("one minute"),
            "{said}"
        );
        assert!(!said.contains("saveDataErrorExecution"), "{said}");
        let neither =
            flow(json!({ "saveDataSuccessExecution": "none", "saveDataErrorExecution": "none" }));
        assert_eq!(
            neither["workflow"]["run_keep"],
            json!({ "success_minutes": 1, "failure_minutes": 1 })
        );
        // Saved, the instance default or anything else: no setting here.
        for kept in [
            json!({ "saveDataSuccessExecution": "all" }),
            json!({ "saveDataSuccessExecution": "DEFAULT" }),
            json!({ "saveDataSuccessExecution": true }),
            json!({ "saveManualExecutions": false }),
            json!({}),
        ] {
            assert!(
                flow(kept.clone())["workflow"].get("run_keep").is_none(),
                "{kept}"
            );
        }
    }

    fn find<'a>(converted: &'a Value, id: &str) -> &'a Value {
        converted["workflow"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|node| node["id"] == json!(id))
            .unwrap_or_else(|| panic!("no node {id} in {}", converted["workflow"]["nodes"]))
    }

    fn edge(converted: &Value, from: &str, port: &str, to: &str) -> bool {
        converted["workflow"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .any(|edge| {
                edge["from"] == json!(from)
                    && edge["from_port"] == json!(port)
                    && edge["to"] == json!(to)
            })
    }

    fn reasons(converted: &Value) -> String {
        converted["report"]["pending"].to_string()
    }

    #[test]
    fn expressions_that_read_one_item_become_placeholders() {
        let read = |text: &str| read_expression(&json!(text));
        assert_eq!(read("plain"), Expr::Literal("plain".into()));
        assert_eq!(read("=plain"), Expr::Literal("plain".into()));
        assert_eq!(
            read("={{ $json.order.id }}"),
            Expr::Path(vec!["order".into(), "id".into()])
        );
        assert_eq!(
            read("={{$json[\"order\"]['id']}}"),
            Expr::Path(vec!["order".into(), "id".into()])
        );
        assert_eq!(
            read("=Order {{ $json.id }} for {{ $json.customer.name }}!"),
            Expr::Template("Order {{input.id}} for {{input.customer.name}}!".into())
        );
        // Functions the runtime has, a position in a list, and the clock.
        for (source, written) in [
            ("={{ $json.name.toUpperCase() }}", "{{input.name | upper}}"),
            (
                "={{ $json.name.trim().toLowerCase() }}",
                "{{input.name | trim | lower}}",
            ),
            ("={{ $json.items.length }}", "{{input.items | length}}"),
            (
                "={{ $json.tags.join(', ') }}",
                "{{input.tags | join: \", \"}}",
            ),
            ("={{ $json.tags.join() }}", "{{input.tags | join: \",\"}}"),
            (
                "={{ $json.csv.split(\";\").length }}",
                "{{input.csv | split: \";\" | length}}",
            ),
            (
                "={{ $json.name.replaceAll('-', ' ') }}",
                "{{input.name | replace: \"-\", \" \"}}",
            ),
            ("={{ $json.items[0].name }}", "{{input.items.0.name}}"),
            (
                "={{ $json.items.last().toString() }}",
                "{{input.items | last}}",
            ),
            ("={{ $json.length.unit }}", "{{input.length.unit}}"),
            ("={{ $json.length }}", "{{input.length}}"),
            ("={{ $now }}", "{{$now}}"),
            ("={{ $now.toISO() }}", "{{$now}}"),
            (
                "={{ $now.toFormat('yyyy-MM-dd') }}",
                "{{$now | date: \"yyyy-MM-dd\"}}",
            ),
            (
                "=Sent {{ $now }} to {{ $json.email.toLowerCase() }}",
                "Sent {{$now}} to {{input.email | lower}}",
            ),
        ] {
            let read = read(source);
            if source.starts_with("={{ $json.length") {
                // A field that happens to be called `length`.
                assert_eq!(read.template().as_deref(), Some(written), "{source}");
                assert!(read.path().is_some(), "{source}");
            } else {
                assert_eq!(read, Expr::Template(written.into()), "{source}");
                assert_eq!(read.path(), None, "{source}");
            }
        }
        for unread in [
            "={{ $json.name.toFixed(2) }}",
            "={{ $json.name.replace('a', 'b') }}",
            "={{ $json.name.split('') }}",
            "={{ $json.name.join(sep) }}",
            "={{ $json.name.join('a', 'b', 'c') }}",
            "={{ $json.name.join('a',) }}",
            "={{ $json.name.join('it\\'s') }}",
            "={{ $json.name.split('|') }}",
            "={{ $json.name.split('}') }}",
            "={{ $json.name.trim().first }}",
            "={{ $json.name.trim()[0] }}",
            "={{ $json.items[-1] }}",
            "={{ $json.items[12345] }}",
            "={{ $json[0] }}",
            "={{ $json.trim() }}",
            "={{ $now.plus({days: 1}) }}",
            "={{ $now.toFormat('DDD') }}",
            "={{ $now.year }}",
            "={{ $today }}",
            "={{ $nowhere }}",
            "={{ $json.a.b.c.d.e.f.g.h.i }}",
            "={{ $('Fetch').item.json.id }}",
            "={{ $json.a + $json.b }}",
            "={{ $json['two words'] }}",
            "={{ $json }}",
            "=Hello {{ $node.Fetch.json.id }}",
            "=open {{ $json.a",
        ] {
            assert_eq!(read(unread), Expr::Unknown, "{unread}");
        }
        assert_eq!(read_expression(&json!(7)), Expr::Unknown);
        // A value shaped like a credential is never written into a template.
        let key = format!("sk-{}", "a1B2".repeat(6));
        assert_eq!(Expr::Literal(format!("Bearer {key}")).template(), None);
        assert_eq!(Expr::Literal("{{input.raw}}".into()).template(), None);
    }

    #[test]
    fn n8n_exports_convert_to_a_valid_plan_mode_workflow_with_a_report() {
        let export = export(
            vec![
                n8n("manualTrigger", "When clicking", json!({})),
                n8n(
                    "httpRequest",
                    "Fetch lead",
                    json!({"method": "POST", "url": "https://crm.example.com/leads"}),
                ),
                n8n(
                    "set",
                    "Tag",
                    json!({"assignments": {"assignments": [
                    {"name": "stage", "value": "new"}, {"name": "owner", "value": "={{ $json.owner }}"}]}}),
                ),
                n8n("wait", "Pause", json!({"amount": 2, "unit": "minutes"})),
                n8n("slack", "Slack", json!({})),
                n8n("stickyNote", "Note", json!({})),
            ],
            vec![
                wire("When clicking", &[&["Fetch lead"]]),
                wire("Fetch lead", &[&["Tag"]]),
                wire("Tag", &[&["Pause", "Slack"]]),
                wire("Pause", &[&["Slack"]]),
            ],
        );
        let converted = convert_n8n(&export).unwrap();
        let report = &converted["report"];
        assert_eq!(report["valid"], json!(true), "{report}");
        assert_eq!(report["dropped"], json!(["Note"]));
        assert_eq!(report["mapped"].as_array().unwrap().len(), 5);
        assert_eq!(
            (&report["converted"], &report["placeholders"]),
            (&json!(4), &json!(1))
        );
        assert_eq!(converted["workflow"]["permission_mode"], json!("plan"));
        assert_eq!(converted["workflow"]["schema_version"], json!(26));
        assert_eq!(
            find(&converted, "fetch-lead")["http"]["method"],
            json!("POST")
        );
        assert_eq!(find(&converted, "tag")["fields"], json!({"stage": "new"}));
        // The field read from the item is a step of its own, after the fixed values.
        assert_eq!(
            find(&converted, "tag-2")["transform"],
            json!({"operation": "template", "template": "{{input.owner}}", "output_field": "owner"})
        );
        assert!(
            edge(&converted, "tag", "main", "tag-2") && edge(&converted, "tag-2", "main", "pause")
        );
        assert_eq!(find(&converted, "pause")["wait_ms"], json!(120_000));
        let reasons = reasons(&converted);
        assert!(
            reasons.contains("no direct equivalent")
                && reasons.contains("extra incoming connection")
        );
        assert!(convert_n8n(&json!({"nodes": []})).is_err());
    }

    #[test]
    fn webhooks_schedules_and_answers_are_converted() {
        let hook = export(
            vec![
                n8n(
                    "webhook",
                    "Order in",
                    json!({"path": "/orders/new/", "httpMethod": "POST",
                    "responseMode": "responseNode", "authentication": "headerAuth"}),
                ),
                n8n(
                    "if",
                    "Has total",
                    json!({"conditions": {"combinator": "and", "conditions": [
                    {"leftValue": "={{ $json.order.total }}", "rightValue": "0",
                     "operator": {"type": "number", "operation": "gt"}}]}}),
                ),
                n8n(
                    "respondToWebhook",
                    "Created",
                    json!({"respondWith": "json", "responseBody": "={{ $json.order }}",
                    "options": {"responseCode": 201, "responseHeaders": {"entries": [
                        {"name": "X-Order", "value": "={{ $json.order.id }}"},
                        {"name": "Set-Cookie", "value": "session=1"}]}}}),
                ),
                n8n(
                    "stopAndError",
                    "No total",
                    json!({"errorMessage": "=order {{ $json.order.id }} has no total"}),
                ),
                n8n(
                    "respondToWebhook",
                    "Go",
                    json!({"respondWith": "redirect", "redirectURL": "={{ $json.next }}"}),
                ),
                n8n("noOp", "Nothing", json!({})),
            ],
            vec![
                wire("Order in", &[&["Has total"]]),
                wire("Has total", &[&["Nothing"], &["No total"]]),
                wire("Nothing", &[&["Created"]]),
                wire("Created", &[&["Go"]]),
            ],
        );
        let converted = convert_n8n(&hook).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(converted["workflow"]["schema_version"], json!(29));
        assert_eq!(
            find(&converted, "order-in")["trigger"],
            json!({"trigger_type": "webhook", "path": "orders/new", "method": "POST", "response_mode": "respond_node"})
        );
        assert_eq!(
            find(&converted, "has-total")["predicate"],
            json!({"op": "gt", "path": ["order", "total"], "value": 0})
        );
        // The true output goes through the dropped no-op to the answer; the false output stops.
        assert!(
            edge(&converted, "has-total", "true", "created"),
            "{}",
            converted["workflow"]["edges"]
        );
        assert!(edge(&converted, "has-total", "false", "no-total"));
        assert_eq!(
            find(&converted, "created")["transform"],
            json!({"operation": "respond", "value_path": ["order"], "status_code": 201,
                   "headers": {"X-Order": "{{input.order.id}}"}})
        );
        assert_eq!(
            find(&converted, "no-total")["transform"],
            json!({"operation": "stop_error", "template": "order {{input.order.id}} has no total"})
        );
        assert_eq!(
            find(&converted, "go")["transform"],
            json!({"operation": "respond", "status_code": 307, "headers": {"Location": "{{input.next}}"}})
        );
        let reasons = reasons(&converted);
        for expected in [
            "authentication is not converted",
            "`Set-Cookie` cannot be set",
            "under `webhook`",
        ] {
            assert!(reasons.contains(expected), "{expected}: {reasons}");
        }

        // Response modes and a path that has to be rewritten.
        let mode = |parameters: Value| {
            let converted =
                convert_n8n(&export(vec![n8n("webhook", "In", parameters)], vec![])).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            (
                find(&converted, "in")["trigger"].clone(),
                converted["workflow"]["schema_version"].clone(),
            )
        };
        assert_eq!(
            mode(json!({"path": "a"})),
            (
                json!({"trigger_type": "webhook", "path": "a", "method": "GET", "response_mode": "immediately"}),
                json!(29)
            )
        );
        // n8n's streaming answer is the stream answer here.
        assert_eq!(
            mode(json!({"path": "chat", "httpMethod": "POST", "responseMode": "streaming"})),
            (
                json!({"trigger_type": "webhook", "path": "chat", "method": "POST", "response_mode": "stream"}),
                json!(29)
            )
        );
        assert_eq!(
            mode(json!({"path": "hook/:id", "httpMethod": "HEAD", "responseMode": "lastNode"})),
            (
                json!({"trigger_type": "webhook", "path": "hook-id", "method": "POST"}),
                json!(26)
            )
        );

        let every = |rule: Value| {
            let node = n8n(
                "scheduleTrigger",
                "Tick",
                json!({"rule": {"interval": [rule]}}),
            );
            let converted = convert_n8n(&export(vec![node], vec![])).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            find(&converted, "tick")["trigger"].clone()
        };
        let scheduled =
            |expression: &str| json!({"trigger_type": "schedule", "schedule": expression});
        assert_eq!(
            every(json!({"field": "minutes", "minutesInterval": 15})),
            scheduled("@every 15m")
        );
        assert_eq!(
            every(json!({"field": "hours", "triggerAtMinute": 30})),
            scheduled("30 * * * *")
        );
        assert_eq!(
            every(json!({"field": "hours", "hoursInterval": 6})),
            scheduled("@every 6h")
        );
        assert_eq!(every(json!({"triggerAtHour": 9})), scheduled("0 9 * * *"));
        assert_eq!(
            every(
                json!({"field": "weeks", "triggerAtDay": [1, 3], "triggerAtHour": 8, "triggerAtMinute": 5})
            ),
            scheduled("5 8 * * 1,3")
        );
        assert_eq!(
            every(json!({"field": "months", "triggerAtDayOfMonth": 15})),
            scheduled("0 0 15 * *")
        );
        assert_eq!(
            every(json!({"field": "cronExpression", "expression": "0 */10 * * * *"})),
            scheduled("*/10 * * * *")
        );
        assert_eq!(
            every(json!({"field": "cronExpression", "expression": "15 6 * * 1-5"})),
            scheduled("15 6 * * 1-5")
        );
        // A seconds field that is not 0 is kept, since six fields are read.
        assert_eq!(
            every(json!({"field": "cronExpression", "expression": "*/5 * * * * *"})),
            scheduled("*/5 * * * * *")
        );
        assert_eq!(
            every(json!({"field": "cronExpression", "expression": "30 0 9 * * MON-FRI"})),
            scheduled("30 0 9 * * MON-FRI")
        );
        for unread in [
            json!({"field": "cronExpression", "expression": "60 * * * * *"}),
            json!({"field": "cronExpression", "expression": "0 * * * * * *"}),
            json!({"field": "weeks", "weeksInterval": 2}),
            json!({"field": "minutes", "minutesInterval": 0}),
        ] {
            assert_eq!(every(unread), json!({"trigger_type": "manual"}));
        }
    }

    #[test]
    fn conditions_and_switches_keep_their_branches() {
        let branch = |operator: Value, right: Value| {
            let node = n8n(
                "if",
                "Check",
                json!({"conditions": {"conditions": [
                {"leftValue": "={{ $json.status }}", "rightValue": right, "operator": operator}]}}),
            );
            let converted = convert_n8n(&export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    node,
                    n8n("set", "Yes", json!({})),
                    n8n("set", "No", json!({})),
                ],
                vec![
                    wire("Go", &[&["Check"]]),
                    wire("Check", &[&["Yes"], &["No"]]),
                ],
            ))
            .unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            let yes = if edge(&converted, "check", "true", "yes") {
                "true"
            } else {
                "other"
            };
            (
                find(&converted, "check")["predicate"].clone(),
                yes,
                edge(&converted, "check", "false", "yes"),
            )
        };
        let text = |operation: &str| json!({"type": "string", "operation": operation});
        let number = |operation: &str| json!({"type": "number", "operation": operation});
        let path = json!(["status"]);
        assert_eq!(
            branch(text("equals"), json!("paid")),
            (
                json!({"op": "eq", "path": path, "value": "paid"}),
                "true",
                false
            )
        );
        // A negated comparison is the same test with its outputs swapped.
        assert_eq!(
            branch(text("notEquals"), json!("paid")),
            (
                json!({"op": "eq", "path": path, "value": "paid"}),
                "other",
                true
            )
        );
        assert_eq!(
            branch(text("notExists"), json!("")),
            (json!({"op": "exists", "path": path}), "other", true)
        );
        assert_eq!(
            branch(number("equals"), json!("3")),
            (json!({"op": "eq", "path": path, "value": 3}), "true", false)
        );
        assert_eq!(
            branch(number("gte"), json!(10)),
            (json!({"op": "gt", "path": path, "value": 9}), "true", false)
        );
        assert_eq!(
            branch(number("lte"), json!("10")),
            (
                json!({"op": "lt", "path": path, "value": 11}),
                "true",
                false
            )
        );
        assert_eq!(
            branch(
                json!({"type": "boolean", "operation": "true", "singleValue": true}),
                json!("")
            ),
            (
                json!({"op": "eq", "path": path, "value": true}),
                "true",
                false
            )
        );

        // A test that does not compare one field with a fixed value keeps the node a placeholder.
        let kept = |conditions: Value| {
            let converted = convert_n8n(&export(
                vec![n8n("if", "Check", json!({"conditions": conditions}))],
                vec![],
            ))
            .unwrap();
            assert_eq!(converted["report"]["valid"], json!(true));
            assert_eq!(converted["report"]["placeholders"], json!(1));
            find(&converted, "check")["fields"].clone()
        };
        let one = |left: &str, right: Value, operation: &str| json!({"leftValue": left, "rightValue": right, "operator": {"type": "number", "operation": operation}});
        for conditions in [
            json!({"conditions": [one("={{ $json.a }}", json!(1), "gt"), one("={{ $json.b }}", json!(1.5), "gt")]}),
            json!({"conditions": [one("={{ $json.a }}", json!("={{ $json.b }}"), "gt")]}),
            json!({"conditions": [one("={{ $json.a.length }}", json!(1), "gt")]}),
            json!({"conditions": [one("={{ $json.a }}", json!(1.5), "gt")]}),
            json!({"conditions": [one("={{ $json.a }}", json!(1), "regex")]}),
        ] {
            assert_eq!(kept(conditions), json!({"converted_from": "if"}));
        }
        // The older shape of an If node.
        let old = n8n(
            "if",
            "Check",
            json!({"conditions": {"number": [
            {"value1": "={{ $json.total }}", "operation": "larger", "value2": 100}]}}),
        );
        let converted = convert_n8n(&export(vec![old], vec![])).unwrap();
        assert_eq!(
            find(&converted, "check")["predicate"],
            json!({"op": "gt", "path": ["total"], "value": 100})
        );

        let rule = |value: &str| {
            json!({"conditions": {"conditions": [
            {"leftValue": "={{ $json.kind }}", "rightValue": value, "operator": {"type": "string", "operation": "equals"}}]}})
        };
        let routed = convert_n8n(&export(
            vec![
                n8n("manualTrigger", "Go", json!({})),
                n8n("switch", "Route", json!({"rules": {"values": [rule("a"), rule("b")]}, "options": {"fallbackOutput": "extra"}})),
                n8n("set", "A", json!({})),
                n8n("set", "B", json!({})),
                n8n("set", "Rest", json!({})),
            ],
            vec![wire("Go", &[&["Route"]]), wire("Route", &[&["A"], &["B"], &["Rest"]])],
        ))
        .unwrap();
        assert_eq!(
            routed["report"]["valid"],
            json!(true),
            "{}",
            routed["report"]
        );
        assert_eq!(
            find(&routed, "route")["switch"],
            json!({"rules": [
                {"branch": "case-0", "path": ["kind"], "op": "equals", "value": "a"},
                {"branch": "case-1", "path": ["kind"], "op": "equals", "value": "b"}], "default_branch": "default"})
        );
        assert!(edge(&routed, "route", "case-0", "a") && edge(&routed, "route", "case-1", "b"));
        assert!(edge(&routed, "route", "default", "rest"));
    }

    #[test]
    fn shapes_seen_in_real_exports_are_read() {
        // An If that tests `contains` is a switch with one rule; its outputs keep their order.
        let contains = |operation: &str, case: bool| {
            let node = n8n(
                "if",
                "Check",
                json!({"conditions": {"options": {"caseSensitive": case}, "combinator": "and", "conditions": [
                    {"id": "x", "leftValue": "={{ $json.classType }}", "rightValue": "C",
                     "operator": {"type": "string", "operation": operation}}]}, "options": {}}),
            );
            convert_n8n(&export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    node,
                    n8n("set", "Yes", json!({})),
                    n8n("set", "No", json!({})),
                ],
                vec![
                    wire("Go", &[&["Check"]]),
                    wire("Check", &[&["Yes"], &["No"]]),
                ],
            ))
            .unwrap()
        };
        let plain = contains("contains", true);
        assert_eq!(plain["report"]["valid"], json!(true), "{}", plain["report"]);
        assert_eq!(
            find(&plain, "check")["switch"],
            json!({"rules": [{"branch": "yes", "path": ["classType"], "op": "contains", "value": "C"}], "default_branch": "no"})
        );
        assert!(edge(&plain, "check", "yes", "yes") && edge(&plain, "check", "no", "no"));
        assert!(!reasons(&plain).contains("upper and lower case"));
        let negated = contains("notContains", false);
        assert!(edge(&negated, "check", "no", "yes") && edge(&negated, "check", "yes", "no"));
        assert!(reasons(&negated).contains("upper and lower case"));

        // A Set node of the versions that keep the value under a key named after its type.
        let set = n8n(
            "set",
            "Fields",
            json!({"fields": {"values": [
            {"name": "row", "stringValue": "={{ $json.row_number }}"}, {"name": "kind", "stringValue": "lead"},
            {"name": "count", "numberValue": 3}, {"name": "open", "booleanValue": true}, {"name": "empty"}]}, "options": {}}),
        );
        let converted = convert_n8n(&export(vec![set], vec![])).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(
            find(&converted, "fields")["fields"],
            json!({"kind": "lead", "count": 3, "open": true})
        );
        assert_eq!(
            find(&converted, "fields-2")["transform"]["template"],
            json!("{{input.row_number}}")
        );

        // What a second trigger started is kept, under the one root.
        let two = convert_n8n(&export(
            vec![
                n8n("manualTrigger", "Go", json!({})),
                n8n(
                    "scheduleTrigger",
                    "Nightly",
                    json!({"rule": {"interval": [{"triggerAtHour": 2}]}}),
                ),
                n8n("set", "A", json!({})),
                n8n("set", "B", json!({})),
            ],
            vec![wire("Go", &[&["A"]]), wire("Nightly", &[&["B"]])],
        ))
        .unwrap();
        assert_eq!(two["report"]["valid"], json!(true), "{}", two["report"]);
        assert!(
            edge(&two, "go", "main", "a") && edge(&two, "go", "main", "b"),
            "{}",
            two["workflow"]["edges"]
        );
        assert!(reasons(&two).contains("additional trigger dropped"));

        for (pattern, known) in [
            ("yyyy-MM-dd'T'HH:mm:ssZZ", true),
            ("dd/MM/yyyy", true),
            ("EEEE, d MMMM yyyy 'at' h:mm a", true),
            ("X", true),
            ("x", true),
            ("DDD", false),
            ("MMMMM", false),
            ("yyyy-MM-dd'T", false),
            ("", false),
            ("LLL dd", false),
            ("ccc", false),
        ] {
            assert_eq!(known_date_format(pattern), known, "{pattern}");
        }
    }

    #[test]
    fn data_nodes_become_transform_operations() {
        let nodes = vec![
            n8n("manualTrigger", "Go", json!({})),
            n8n(
                "sort",
                "Sort",
                json!({"sortFieldsUi": {"sortField": [{"fieldName": "total", "order": "descending"}]}}),
            ),
            n8n(
                "limit",
                "Limit",
                json!({"maxItems": 3, "keep": "lastItems"}),
            ),
            n8n(
                "removeDuplicates",
                "Unique",
                json!({"compare": "selectedFields", "fieldsToCompare": "email, name"}),
            ),
            n8n(
                "summarize",
                "Totals",
                json!({"fieldsToSummarize": {"values": [
                {"aggregation": "sum", "field": "total"}, {"aggregation": "countUnique", "field": "customer"}]},
                "fieldsToSplitBy": "region"}),
            ),
            n8n("splitOut", "Lines", json!({"fieldToSplitOut": "lines"})),
            n8n(
                "filter",
                "Paid",
                json!({"conditions": {"conditions": [
                {"leftValue": "={{ $json.status }}", "rightValue": "paid", "operator": {"type": "string", "operation": "equals"}}]}}),
            ),
            n8n("dateTime", "Now", json!({})),
            n8n(
                "dateTime",
                "Due",
                json!({"operation": "subtractFromDate", "magnitude": "={{ $json.placed }}",
                "timeUnit": "quarters", "duration": 2, "outputFieldName": "due"}),
            ),
            n8n(
                "dateTime",
                "Pretty",
                json!({"operation": "formatDate", "date": "={{ $json.placed }}",
                "format": "custom", "customFormat": "dd/MM/yyyy"}),
            ),
            n8n(
                "dateTime",
                "Age",
                json!({"operation": "getTimeBetweenDates", "startDate": "={{ $json.placed }}",
                "endDate": "={{ $json.shipped }}", "units": ["hour"]}),
            ),
            n8n(
                "dateTime",
                "Month",
                json!({"operation": "extractDate", "date": "={{ $json.placed }}", "part": "month"}),
            ),
            n8n(
                "dateTime",
                "Floor",
                json!({"operation": "roundDate", "date": "={{ $json.placed }}", "toNearest": "day"}),
            ),
            n8n(
                "crypto",
                "Digest",
                json!({"type": "SHA256", "value": "={{ $json.email }}", "dataPropertyName": "digest"}),
            ),
            n8n(
                "crypto",
                "Sign",
                json!({"action": "hmac", "type": "SHA512", "value": "={{ $json.body }}",
                "secret": "my-signing-secret", "encoding": "base64"}),
            ),
            n8n("crypto", "Id", json!({"action": "generate"})),
        ];
        let names: Vec<String> = nodes
            .iter()
            .map(|node| node["name"].as_str().unwrap().to_owned())
            .collect();
        let wires = names
            .windows(2)
            .map(|pair| wire(&pair[0], &[&[&pair[1]]]))
            .collect();
        let converted = convert_n8n(&export(nodes, wires)).unwrap();
        let report = &converted["report"];
        assert_eq!(report["valid"], json!(true), "{report}");
        assert_eq!(report["placeholders"], json!(0), "{report}");
        assert_eq!(converted["workflow"]["schema_version"], json!(28));
        let expected = [
            (
                "sort",
                json!({"operation": "sort", "array_path": ["items"], "field": "total", "order": "desc"}),
            ),
            (
                "limit",
                json!({"operation": "limit", "array_path": ["items"], "count": 3, "from": "last"}),
            ),
            (
                "unique",
                json!({"operation": "dedupe", "array_path": ["items"], "keys": ["email", "name"]}),
            ),
            (
                "totals",
                json!({"operation": "summarize", "array_path": ["items"], "group_by": "region", "aggregations": [
                {"function": "sum", "field": "total", "as": "sum_total"},
                {"function": "count_unique", "field": "customer", "as": "count_unique_customer"}]}),
            ),
            (
                "lines",
                json!({"operation": "split_out", "array_path": ["items"], "field": "lines"}),
            ),
            (
                "paid",
                json!({"operation": "filter_array", "array_path": ["items"], "field": "status", "matcher": "equals", "value": "paid"}),
            ),
            (
                "now",
                json!({"operation": "date_now", "output_field": "currentDate"}),
            ),
            (
                "due",
                json!({"operation": "date_add", "value_path": ["placed"], "amount": -6, "unit": "month", "output_field": "due"}),
            ),
            (
                "pretty",
                json!({"operation": "date_format", "value_path": ["placed"], "format": "dd/MM/yyyy", "output_field": "formattedDate"}),
            ),
            (
                "age",
                json!({"operation": "date_diff", "value_path": ["placed"], "other_path": ["shipped"], "unit": "hour", "output_field": "timeDifference"}),
            ),
            (
                "month",
                json!({"operation": "date_extract", "value_path": ["placed"], "part": "month", "output_field": "datePart"}),
            ),
            (
                "floor",
                json!({"operation": "date_round", "value_path": ["placed"], "unit": "day", "rounding": "down", "output_field": "roundedDate"}),
            ),
            (
                "digest",
                json!({"operation": "hash", "value_path": ["email"], "algorithm": "sha256", "encoding": "hex", "output_field": "digest"}),
            ),
            (
                "sign",
                json!({"operation": "hash", "value_path": ["body"], "algorithm": "sha512", "encoding": "base64",
                            "output_field": "data", "key_env": "N8N_HMAC_KEY"}),
            ),
            ("id", json!({"operation": "uuid", "output_field": "data"})),
        ];
        for (id, binding) in expected {
            assert_eq!(find(&converted, id)["transform"], binding, "{id}");
        }
        // The secret typed into the export is nowhere in what was written.
        assert!(!converted.to_string().contains("my-signing-secret"));
        let noted = reasons(&converted);
        for expected in [
            "point List path at the field",
            "HMAC secret was not copied",
            "no time zone is applied",
        ] {
            assert!(noted.contains(expected), "{expected}");
        }

        // What has no equivalent stays a placeholder, with the reason.
        let kept = [
            n8n("crypto", "Old", json!({"value": "={{ $json.email }}"})),
            n8n(
                "crypto",
                "Fixed",
                json!({"type": "SHA256", "value": "fixed text"}),
            ),
            n8n(
                "dateTime",
                "Named",
                json!({"operation": "formatDate", "date": "={{ $json.placed }}", "format": "custom", "customFormat": "DDD 'at' t"}),
            ),
            n8n(
                "dateTime",
                "Two",
                json!({"operation": "getTimeBetweenDates", "startDate": "={{ $json.a }}",
                "endDate": "={{ $json.b }}", "units": ["day", "hour"]}),
            ),
            n8n(
                "summarize",
                "Joined",
                json!({"fieldsToSummarize": {"values": [{"aggregation": "concatenate", "field": "name"}]}}),
            ),
            n8n(
                "removeDuplicates",
                "Except",
                json!({"compare": "allFieldsExcept", "fieldsToExclude": "id"}),
            ),
            n8n("merge", "Merge", json!({})),
            n8n("compareDatasets", "Compare", json!({})),
        ];
        let count = kept.len();
        let converted = convert_n8n(&export(kept.to_vec(), vec![])).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(
            converted["report"]["placeholders"],
            json!(count),
            "{}",
            converted["report"]
        );
        assert!(reasons(&converted).contains("MD5 is not available here"));
    }

    #[test]
    fn a_send_email_node_becomes_a_message_that_is_shown_until_the_server_is_named() {
        let mail = n8n(
            "emailSend",
            "Tell the client",
            json!({
                "fromEmail": "Shop <shop@example.com>", "toEmail": "=ops@example.com, {{ $json.client.email }}",
                "subject": "=Order {{ $json.order.id }} paid", "emailFormat": "both",
                "text": "=Hello {{ $json.client.name }},\nyour order is paid.", "html": "<b>paid</b>",
                "options": {"ccEmail": "Ana Boss <boss@example.com>; second@example.com", "bccEmail": "audit@example.com",
                            "replyTo": "help@example.com", "attachments": "invoice", "allowUnauthorizedCerts": true,
                            "appendAttribution": false}}),
        );
        let converted = convert_n8n(&export(vec![mail], vec![])).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        let node = find(&converted, "tell-the-client");
        assert_eq!(
            node["notify"],
            json!({"channel": "email", "severity": "info", "dry_run": true, "smtp_url_env": "N8N_SMTP_URL",
                   "email_from": "shop@example.com", "email_to": "ops@example.com, {{input.client.email}}",
                   "email_cc": "boss@example.com, second@example.com", "email_bcc": "audit@example.com",
                   "email_reply_to": "help@example.com", "title": "Order {{input.order.id}} paid",
                   "message": "Hello {{input.client.name}},\nyour order is paid."})
        );
        let said = reasons(&converted);
        for part in [
            "names written beside addresses",
            "HTML form of the message is not converted",
            "attachments are not converted",
            "the certificate is always checked",
            "set the variable N8N_SMTP_URL",
            "shown and not sent",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        // Nothing of the export's account is in what was converted.
        assert!(
            !converted.to_string().contains("credentials"),
            "{converted}"
        );

        // The older shape (copies beside the other fields, text only) and a plain one say less.
        let old = n8n(
            "emailSend",
            "Old",
            json!({"fromEmail": "shop@example.com", "toEmail": "ops@example.com",
            "ccEmail": "boss@example.com", "subject": "Hi", "text": "Paid."}),
        );
        let converted = convert_n8n(&export(vec![old], vec![])).unwrap();
        let node = find(&converted, "old");
        assert_eq!(node["notify"]["email_cc"], json!("boss@example.com"));
        assert_eq!(node["notify"]["message"], json!("Paid."));
        assert!(
            node["notify"].get("email_bcc").is_none()
                && node["notify"].get("email_reply_to").is_none()
        );
        let said = reasons(&converted);
        assert!(
            !said.contains("HTML")
                && !said.contains("names written")
                && said.contains("N8N_SMTP_URL"),
            "{said}"
        );
    }

    #[test]
    fn what_a_send_email_node_cannot_carry_is_named_and_never_guessed() {
        // HTML only, a sender read from the item, an address that is none, no subject.
        let html = n8n(
            "emailSend",
            "Fancy",
            json!({"fromEmail": "={{ $json.sender }}", "toEmail": "not an address",
            "emailFormat": "html", "html": "<h1>Paid</h1>", "options": {"replyTo": "a@example.com, b@example.com"}}),
        );
        let converted = convert_n8n(&export(vec![html], vec![])).unwrap();
        let node = find(&converted, "fancy");
        assert_eq!(node["kind"], json!("notify"));
        for absent in ["email_from", "email_to", "email_reply_to"] {
            assert!(node["notify"].get(absent).is_none(), "{absent}: {node}");
        }
        assert_eq!(node["notify"]["title"], json!("Fancy"));
        assert_eq!(node["notify"]["message"], json!("Write this message."));
        assert!(!node.to_string().contains("<h1>"), "{node}");
        let said = reasons(&converted);
        for part in [
            "`fromEmail` is not one plain address",
            "addresses of `toEmail` could not be converted",
            "`replyTo` is not one plain address",
            "the subject could not be converted",
            "HTML form of the message is not converted",
            "the text of the message could not be converted",
        ] {
            assert!(said.contains(part), "{part}: {said}");
        }
        // Since version 2 a node that names no format sends HTML.
        let bare = n8n(
            "emailSend",
            "Bare",
            json!({"fromEmail": "shop@example.com", "toEmail": "ops@example.com",
            "subject": "Hi", "html": "<p>Paid</p>"}),
        );
        let converted = convert_n8n(&export(vec![bare], vec![])).unwrap();
        assert_eq!(
            find(&converted, "bare")["notify"]["message"],
            json!("Write this message.")
        );
        assert!(reasons(&converted).contains("HTML form"));
        // A written credential is not carried into an address line.
        let key = format!("sk-{}", "c3D4".repeat(6));
        let leaky = n8n(
            "emailSend",
            "Leaky",
            json!({"fromEmail": "shop@example.com", "toEmail": "ops@example.com",
            "subject": format!("key {key}"), "text": format!("the key is {key}")}),
        );
        let converted = convert_n8n(&export(vec![leaky], vec![])).unwrap();
        assert!(!converted.to_string().contains(&key), "{converted}");
        // Send and wait for an answer is another feature, and is not turned into a plain message.
        let wait = n8n(
            "emailSend",
            "Ask",
            json!({"operation": "sendAndWait", "fromEmail": "shop@example.com",
            "toEmail": "ops@example.com", "subject": "Approve?", "message": "ok?"}),
        );
        let converted = convert_n8n(&export(vec![wait], vec![])).unwrap();
        assert_eq!(find(&converted, "ask")["kind"], json!("set"));
        assert!(reasons(&converted).contains("waited for an answer by e-mail"));
    }

    #[test]
    fn requests_keep_their_parts_and_never_their_credentials() {
        let key = format!("sk-{}", "c3D4".repeat(6));
        let request = n8n(
            "httpRequest",
            "Call",
            json!({
            "method": "POST", "url": "=https://api.example.com/orders/{{ $json.order.id }}",
            "authentication": "genericCredentialType",
            "sendQuery": true, "queryParameters": {"parameters": [
                {"name": "expand", "value": "lines"}, {"name": "since", "value": "={{ $now.minus(1) }}"}]},
            "sendHeaders": true, "headerParameters": {"parameters": [
                {"name": "Accept", "value": "application/json"},
                {"name": "Authorization", "value": format!("Bearer {key}")},
                {"name": "X-Api-Key", "value": "plain-looking"}]},
            "sendBody": true, "bodyParameters": {"parameters": [{"name": "status", "value": "={{ $json.status }}"}]}}),
        );
        let fields = n8n(
            "set",
            "Fields",
            json!({"assignments": {"assignments": [
            {"name": "token", "value": key.clone()}, {"name": "note", "value": "kept"}, {"name": "n", "value": 3},
            {"name": "bad name", "value": "x"}, {"name": "upper", "value": "={{ $json.name.toFixed(2) }}"}]}}),
        );
        let converted = convert_n8n(&export(vec![request, fields], vec![])).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(
            find(&converted, "call")["http"],
            json!({"method": "POST", "url": "https://api.example.com/orders/{{input.order.id}}", "timeout_ms": 15000,
                   "query_params": {"expand": "lines"}, "headers": {"Accept": "application/json"},
                   "body_json": {"status": "{{input.status}}"}})
        );
        assert_eq!(
            find(&converted, "fields")["fields"],
            json!({"note": "kept", "n": 3})
        );
        let written = converted.to_string();
        assert!(!written.contains(&key) && !written.contains("plain-looking"));
        let reasons = reasons(&converted);
        for expected in [
            "attach a credential profile",
            "3 query, header or body value(s) were not copied",
            "1 value(s) shaped like a credential were not copied",
            "2 field(s) use an expression or a name",
        ] {
            assert!(reasons.contains(expected), "{expected}: {reasons}");
        }
        // A URL that cannot be read is replaced, never guessed.
        let unread = n8n(
            "httpRequest",
            "Call",
            json!({"url": "={{ $json.base + '/x' }}"}),
        );
        let converted = convert_n8n(&export(vec![unread], vec![])).unwrap();
        assert_eq!(
            find(&converted, "call")["http"]["url"],
            json!("https://example.invalid/replace-me")
        );
    }

    #[test]
    fn many_expression_fields_become_a_chain_with_unique_ids() {
        let assignments: Vec<Value> = (0..10)
            .map(|index| json!({"name": format!("f{index}"), "value": format!("={{{{ $json.v{index} }}}}")}))
            .collect();
        let converted = convert_n8n(&export(
            vec![
                n8n("manualTrigger", "Go", json!({})),
                n8n(
                    "set",
                    "Fill",
                    json!({"assignments": {"assignments": assignments}}),
                ),
                n8n(
                    "set",
                    "Fill 2",
                    json!({"assignments": {"assignments": [{"name": "a", "value": "b"}]}}),
                ),
                n8n("set", "After", json!({})),
            ],
            vec![
                wire("Go", &[&["Fill"]]),
                wire("Fill", &[&["Fill 2"]]),
                wire("Fill 2", &[&["After"]]),
            ],
        ))
        .unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        let ids: Vec<&str> = converted["workflow"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| node["id"].as_str().unwrap())
            .collect();
        let unique: BTreeSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len(), "{ids:?}");
        // Eight template steps for the first node; the other two fields are reported.
        assert_eq!(
            ids.iter().filter(|id| id.starts_with("fill")).count(),
            9,
            "{ids:?}"
        );
        assert_eq!(
            find(&converted, "fill")["transform"]["output_field"],
            json!("f0")
        );
        assert!(reasons(&converted).contains("2 field(s) use an expression"));
        // The chain's last step is the one wired to what followed the n8n node.
        let last = converted["report"]["mapped"][1]["nodes"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            edge(&converted, &last, "main", "fill-2")
                || edge(&converted, &last, "main", "fill-2-2"),
            "{}",
            converted["workflow"]["edges"]
        );
    }

    #[test]
    fn credentials_written_into_a_request_are_not_copied() {
        let export = export(
            vec![
                n8n("manualTrigger", "Start", json!({})),
                n8n(
                    "httpRequest",
                    "Call",
                    json!({
                        "method": "POST",
                        "url": "https://user:hunter2pass@api.example.com/v1/items?page=2&access_token=abc123def456&sort=new",
                        "sendQuery": true,
                        "queryParameters": {"parameters": [
                            {"name": "api_key", "value": "live-0123456789"},
                            {"name": "limit", "value": "10"},
                            {"name": "token", "value": "={{ $json.token }}"}]},
                        "sendBody": true,
                        "jsonBody": "{\"client_secret\": \"s3cr3t-value-000\", \"name\": \"x\"}"
                    }),
                ),
            ],
            vec![wire("Start", &[&["Call"]])],
        );
        let converted = convert_n8n(&export).unwrap();
        let written = converted["workflow"].to_string();
        for secret in [
            "hunter2pass",
            "abc123def456",
            "live-0123456789",
            "s3cr3t-value-000",
        ] {
            assert!(!written.contains(secret), "{secret} in {written}");
        }
        let http = &find(&converted, "call")["http"];
        assert_eq!(
            http["url"],
            json!("https://api.example.com/v1/items?page=2&sort=new")
        );
        assert_eq!(http["query_params"]["limit"], json!("10"));
        // A value read from the run is not a stored credential.
        assert_eq!(http["query_params"]["token"], json!("{{input.token}}"));
        assert_eq!(http["body_json"], json!({"name": "x"}));
        assert!(
            converted["report"]
                .to_string()
                .contains("attach a credential profile")
        );

        assert_eq!(without_written_credentials("https://a.example/x?b=1"), None);
        assert_eq!(
            without_written_credentials("https://a.example/x?key=abc#top").as_deref(),
            Some("https://a.example/x#top")
        );
        assert!(!written_credential("keyword", "rust"));
        assert!(!written_credential("monkey", "banana"));
        assert!(written_credential("X-Api-Key", "abc"));
    }

    #[test]
    fn a_form_page_becomes_a_form_answered_in_the_studio() {
        let asked = json!({"values": [
            {"fieldLabel": "Full name", "requiredField": true},
            {"fieldLabel": "Notes", "fieldType": "textarea"},
            {"fieldLabel": "Amount (EUR)", "fieldType": "number", "requiredField": true},
            {"fieldLabel": "Due date", "fieldType": "date"},
            {"fieldLabel": "E-mail", "fieldType": "email", "requiredField": true},
            {"fieldLabel": "Plan", "fieldType": "dropdown", "multiselect": true,
             "fieldOptions": {"values": [{"option": "Basic"}, {"option": "Pro"}, {"option": "Basic"}, {"option": " "}]}},
            {"fieldLabel": "Plan", "fieldType": "radio",
             "fieldOptions": {"values": [{"option": "Monthly"}, {"option": "Yearly"}]}},
            {"fieldLabel": "Password", "fieldType": "password"},
            {"fieldLabel": "Contract", "fieldType": "file"},
            {"fieldLabel": "campaign", "fieldType": "hiddenField"},
            {"fieldLabel": "Empty choice", "fieldType": "dropdown", "fieldOptions": {"values": []}},
        ]});
        let export = export(
            vec![
                n8n("manualTrigger", "Start", json!({})),
                n8n(
                    "wait",
                    "Ask the customer",
                    json!({"resume": "form", "formTitle": "Your order", "formDescription": "Tell us where to send it.", "formFields": asked}),
                ),
                n8n(
                    "form",
                    "Second page",
                    json!({"formFields": {"values": [{"fieldLabel": "Street"}]}}),
                ),
                n8n(
                    "form",
                    "Thanks",
                    json!({"operation": "completion", "completionTitle": "Done"}),
                ),
                n8n(
                    "wait",
                    "Only secrets",
                    json!({"resume": "form", "formFields": {"values": [{"fieldLabel": "PIN", "fieldType": "password"}]}}),
                ),
                n8n(
                    "wait",
                    "Written by an expression",
                    json!({"resume": "form", "formTitle": "={{ $json.title }}", "formDescription": "Hello {{ $json.name }}", "formFields": {"values": [{"fieldLabel": "City"}]}}),
                ),
            ],
            vec![
                wire("Start", &[&["Ask the customer"]]),
                wire("Ask the customer", &[&["Second page"]]),
                wire("Second page", &[&["Thanks"]]),
                wire("Thanks", &[&["Only secrets"]]),
                wire("Only secrets", &[&["Written by an expression"]]),
            ],
        );
        let converted = convert_n8n(&export).unwrap();
        let page = find(&converted, "ask-the-customer");
        assert_eq!(page["kind"], json!("human_input"));
        assert_eq!(
            page["human_input"],
            json!({
                "title": "Your order",
                "instructions": "Tell us where to send it.",
                "fields": [
                    {"key": "full_name", "label": "Full name", "field_type": "text", "required": true},
                    {"key": "notes", "label": "Notes", "field_type": "textarea", "required": false},
                    {"key": "amount_eur", "label": "Amount (EUR)", "field_type": "number", "required": true},
                    {"key": "due_date", "label": "Due date", "field_type": "date", "required": false},
                    {"key": "e_mail", "label": "E-mail", "field_type": "email", "required": true},
                    {"key": "plan", "label": "Plan", "field_type": "select", "required": false, "options": ["Basic", "Pro"]},
                    {"key": "plan_2", "label": "Plan", "field_type": "select", "required": false, "options": ["Monthly", "Yearly"]},
                ],
            })
        );
        // The converted document is one the runtime takes.
        let workflow: Workflow = serde_json::from_value(converted["workflow"].clone()).unwrap();
        workflow.validate_manual().unwrap();
        let said = |node: &str| -> Vec<String> {
            converted["report"]["pending"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["node"] == node)
                .map(|item| item["reason"].as_str().unwrap().to_owned())
                .collect()
        };
        let report = said("Ask the customer").join(" | ");
        assert!(report.contains("by these keys and not by their labels: full_name, notes, amount_eur, due_date, e_mail, plan, plan_2"), "{report}");
        assert!(
            report.contains("answered in the Studio and not on a public page"),
            "{report}"
        );
        assert!(report.contains("4 form field(s) were left out"), "{report}");
        assert!(
            report.contains("a dropdown that took several choices takes one here"),
            "{report}"
        );
        assert!(!report.contains("1 second wait"), "{report}");

        // The next page of a form is a form too; its closing page asks nothing.
        let second = find(&converted, "second-page");
        assert_eq!(second["kind"], json!("human_input"));
        assert_eq!(second["human_input"]["title"], json!("Second page"));
        assert_eq!(
            second["human_input"]["instructions"],
            json!("Fill in the form to continue.")
        );
        assert_eq!(second["human_input"]["fields"][0]["key"], json!("street"));
        assert_eq!(find(&converted, "thanks")["kind"], json!("set"));

        // Nothing that can be asked: the short wait it was before, and said why.
        let secrets = find(&converted, "only-secrets");
        assert_eq!(
            (secrets["kind"].clone(), secrets["wait_ms"].clone()),
            (json!("wait"), json!(1_000))
        );
        assert!(
            said("Only secrets")
                .join(" ")
                .contains("fields could not be converted")
        );

        // A title or description that was computed is not copied as text.
        let computed = find(&converted, "written-by-an-expression")["human_input"].clone();
        assert_eq!(computed["title"], json!("Written by an expression"));
        assert_eq!(
            computed["instructions"],
            json!("Fill in the form to continue.")
        );
        assert!(!converted["workflow"].to_string().contains("$json"));
    }

    #[test]
    fn a_form_trigger_says_which_input_schema_to_publish_with() {
        let export = export(
            vec![
                n8n(
                    "formTrigger",
                    "Order form",
                    json!({"formTitle": "Order", "formFields": {"values": [
                        {"fieldLabel": "Quantity", "fieldType": "number", "requiredField": true},
                        {"fieldLabel": "Size", "fieldType": "dropdown", "fieldOptions": {"values": [{"option": "S"}, {"option": "M"}]}},
                        {"fieldLabel": "Card", "fieldType": "password"},
                    ]}}),
                ),
                n8n("set", "Keep", json!({})),
            ],
            vec![wire("Order form", &[&["Keep"]])],
        );
        let converted = convert_n8n(&export).unwrap();
        assert_eq!(
            find(&converted, "order-form")["trigger"]["trigger_type"],
            json!("manual")
        );
        let report = reasons(&converted);
        let schema = json!({"fields": [
            {"name": "quantity", "label": "Quantity", "type": "number", "required": true},
            {"name": "size", "label": "Size", "type": "select", "required": false, "options": ["S", "M"]},
        ]});
        let quoted = serde_json::to_string(&schema.to_string()).unwrap();
        assert!(report.contains(&quoted[1..quoted.len() - 1]), "{report}");
        assert!(
            report.contains("publish the workflow as a form app with this input schema"),
            "{report}"
        );
        assert!(report.contains("1 form field(s) were left out"), "{report}");
        assert!(!report.contains("Card"), "{report}");

        // No field that can be asked: no schema, and the same advice.
        let bare = export_of_one_trigger("formTrigger", json!({}));
        let report = reasons(&convert_n8n(&bare).unwrap());
        assert!(
            report.contains("describe its fields in the app's input schema"),
            "{report}"
        );
        // More questions than a form here asks: sixteen are kept, in their
        // order, and the report counts the rest.
        let many: Vec<Value> = (1..=19)
            .map(|number| json!({"fieldLabel": format!("Question {number}")}))
            .collect();
        let long = export_of_one_trigger(
            "wait",
            json!({"resume": "form", "formFields": {"values": many}}),
        );
        let converted = convert_n8n(&long).unwrap();
        let asked = find(&converted, "begin")["human_input"]["fields"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(asked.len(), 16);
        assert_eq!(asked[0]["key"], "question_1");
        assert_eq!(asked[15]["key"], "question_16");
        let report = reasons(&converted);
        assert!(report.contains("3 form field(s) were left out"), "{report}");
        // A cron trigger keeps the note it had.
        let cron = export_of_one_trigger("cron", json!({}));
        let report = reasons(&convert_n8n(&cron).unwrap());
        assert!(
            report.contains("recreate the webhook or schedule in the Trigger Inspector"),
            "{report}"
        );
    }

    fn export_of_one_trigger(kind: &str, parameters: Value) -> Value {
        export(
            vec![
                n8n(kind, "Begin", parameters),
                n8n("set", "Keep", json!({})),
            ],
            vec![wire("Begin", &[&["Keep"]])],
        )
    }

    #[test]
    fn waits_and_whole_number_tests_that_change_are_reported() {
        let export = export(
            vec![
                n8n("manualTrigger", "Start", json!({})),
                n8n("wait", "Three days", json!({"amount": 3, "unit": "days"})),
                n8n("wait", "For a call", json!({"resume": "webhook"})),
                n8n(
                    "wait",
                    "For a call in time",
                    json!({"resume": "webhook", "limitWaitTime": true, "resumeAmount": 2, "resumeUnit": "minutes"}),
                ),
                n8n(
                    "wait",
                    "For a call by a date",
                    json!({"resume": "webhook", "limitWaitTime": true, "limitType": "atSpecifiedTime",
                           "maxDateAndTime": "2027-01-01T00:00:00Z"}),
                ),
                n8n(
                    "wait",
                    "For a call in a week",
                    json!({"resume": "webhook", "limitWaitTime": true, "resumeAmount": 7, "resumeUnit": "days"}),
                ),
                n8n("wait", "Short", json!({"amount": 5, "unit": "seconds"})),
                n8n(
                    "if",
                    "Big",
                    json!({"conditions": {"number": [
                    {"value1": "={{ $json.total }}", "operation": "largerEqual", "value2": 5}]}}),
                ),
            ],
            vec![
                wire("Start", &[&["Three days"]]),
                wire("Three days", &[&["For a call"]]),
                wire("For a call", &[&["For a call in time"]]),
                wire("For a call in time", &[&["For a call by a date"]]),
                wire("For a call by a date", &[&["For a call in a week"]]),
                wire("For a call in a week", &[&["Short"]]),
                wire("Short", &[&["Big"]]),
            ],
        );
        let converted = convert_n8n(&export).unwrap();
        assert_eq!(find(&converted, "three-days")["wait_ms"], json!(86_400_000));
        // A wait for a call lasts as long as n8n's own limit, when that is a
        // length of time a wait node allows, and the longest wait otherwise.
        assert_eq!(find(&converted, "for-a-call")["wait_ms"], json!(86_400_000));
        assert_eq!(
            find(&converted, "for-a-call-in-time")["wait_ms"],
            json!(120_000)
        );
        assert_eq!(
            find(&converted, "for-a-call-by-a-date")["wait_ms"],
            json!(86_400_000)
        );
        assert_eq!(
            find(&converted, "for-a-call-in-a-week")["wait_ms"],
            json!(86_400_000)
        );
        assert_eq!(find(&converted, "short")["wait_ms"], json!(5_000));
        let reasons = |node: &str| -> Vec<String> {
            converted["report"]["pending"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| item["node"] == node)
                .map(|item| item["reason"].as_str().unwrap().to_owned())
                .collect()
        };
        assert!(
            reasons("Three days")
                .iter()
                .any(|reason| reason.contains("shortened"))
        );
        assert!(
            reasons("For a call")
                .iter()
                .any(|reason| reason.contains("/waits/{this node's id}/resume ends early"))
        );
        let at_longest = |node: &str| {
            reasons(node)
                .iter()
                .any(|reason| reason.contains("24 hours"))
        };
        assert!(at_longest("For a call"));
        assert!(at_longest("For a call by a date"));
        assert!(at_longest("For a call in a week"));
        assert!(!at_longest("For a call in time"));
        assert_eq!(reasons("For a call in time").len(), 1);
        assert!(reasons("Short").is_empty());
        assert!(
            reasons("Big")
                .iter()
                .any(|reason| reason.contains("values with decimals"))
        );
    }

    #[test]
    fn a_webhooks_address_and_origin_lists_are_converted() {
        let hook = export(
            vec![n8n(
                "webhook",
                "Order in",
                json!({"path": "orders", "httpMethod": "POST", "authentication": "jwtAuth",
                "options": {"ipWhitelist": "203.0.113.7, 10.0.0.0/8", "allowedOrigins": "https://shop.example", "rawBody": true}}),
            )],
            vec![],
        );
        let converted = convert_n8n(&hook).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(converted["workflow"]["schema_version"], json!(30));
        assert_eq!(
            find(&converted, "order-in")["trigger"]["options"],
            json!({"allowed_ips": ["203.0.113.7", "10.0.0.0/8"], "allowed_origins": ["https://shop.example"], "raw_body": true})
        );
        let report = converted["report"].to_string();
        assert!(report.contains("choose JWT sign-in"), "{report}");
        // A list that cannot be read is left out and said so; the webhook is still converted.
        let odd = export(
            vec![n8n(
                "webhook",
                "Order in",
                json!({"path": "orders", "options": {"ipWhitelist": "office-network"}}),
            )],
            vec![],
        );
        let converted = convert_n8n(&odd).unwrap();
        assert_eq!(find(&converted, "order-in")["trigger"].get("options"), None);
        assert!(
            converted["report"]
                .to_string()
                .contains("could not be read")
        );
    }

    #[test]
    fn what_a_node_has_under_settings_is_carried_or_named() {
        let set = |name: &str| {
            n8n(
                "set",
                name,
                json!({"assignments": {"assignments": [{"name": "a", "value": "1", "type": "string"}]}}),
            )
        };
        let mut flow = export(
            vec![
                n8n("manualTrigger", "Start", json!({})),
                set("Mark"),
                set("Tag"),
                set("Loud"),
                set("Plain"),
            ],
            vec![
                wire("Start", &[&["Mark"]]),
                wire("Mark", &[&["Tag"]]),
                wire("Tag", &[&["Loud"]]),
                wire("Loud", &[&["Plain"]]),
            ],
        );
        let key = format!("sk-{}", "a1b2c3d4e5f6a7b8c9d0e1f2");
        for node in flow["nodes"].as_array_mut().unwrap() {
            let extra = match node["name"].as_str().unwrap() {
                // A trigger keeps its note and is not retried.
                "Start" => {
                    json!({"notes": "Run by hand.", "retryOnFail": true, "continueOnFail": true})
                }
                "Mark" => {
                    json!({"notes": "  Marks the order.\nAsk Ana first.  ", "notesInFlow": true,
                    "retryOnFail": true, "maxTries": 5, "waitBetweenTries": 2000, "onError": "continueRegularOutput"})
                }
                // n8n's own defaults: three tries, a second apart.
                "Tag" => {
                    json!({"retryOnFail": true, "continueOnFail": true, "notes": format!("key {key}"),
                    "alwaysOutputData": true})
                }
                "Loud" => json!({"retryOnFail": true, "maxTries": 9, "waitBetweenTries": 60000,
                    "onError": "continueErrorOutput", "executeOnce": true, "notes": "x".repeat(2_500)}),
                _ => {
                    json!({"retryOnFail": false, "maxTries": 5, "onError": "stopWorkflow", "notes": " "})
                }
            };
            node.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
        }
        let converted = convert_n8n(&flow).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        // A note needs the schema that brought it.
        assert_eq!(converted["workflow"]["schema_version"], json!(31));

        let start = find(&converted, "start");
        assert_eq!(start["notes"], json!("Run by hand."));
        assert!(start.get("retry").is_none() && start.get("on_error").is_none());

        let mark = find(&converted, "mark");
        assert_eq!(mark["notes"], json!("Marks the order.\nAsk Ana first."));
        assert_eq!(mark["notes_in_flow"], json!(true));
        assert_eq!(mark["retry"], json!({"max_retries": 4, "backoff_ms": 2000}));
        assert_eq!(mark["on_error"], json!("continue"));

        let tag = find(&converted, "tag");
        assert_eq!(tag["retry"], json!({"max_retries": 2, "backoff_ms": 1000}));
        assert_eq!(tag["on_error"], json!("continue"));
        assert!(tag.get("notes").is_none() && tag.get("notes_in_flow").is_none());

        let loud = find(&converted, "loud");
        assert_eq!(loud["retry"], json!({"max_retries": 4, "backoff_ms": 5000}));
        assert!(loud.get("on_error").is_none());
        assert_eq!(loud["notes"].as_str().unwrap().chars().count(), 2_000);

        let plain = find(&converted, "plain");
        for key in ["retry", "on_error", "notes", "notes_in_flow"] {
            assert!(plain.get(key).is_none(), "{key}");
        }

        let pending = converted["report"]["pending"].to_string();
        for said in [
            "looks like it holds a credential and was left out",
            "Retry On Fail asked for 9 tries 60000 ms apart; here a node is tried 5 times at most, 5000 ms apart at most",
            "sent its errors to a second output",
            "Execute Once made this node run for the first item only",
            "note was cut to 2000 characters",
        ] {
            assert!(pending.contains(said), "{said}: {pending}");
        }
        // The credential in the note is nowhere in what came out.
        assert!(!converted.to_string().contains(&key));
        // What was carried as it was is not reported.
        assert!(
            !pending.contains("\"Mark\"") && !pending.contains("\"Plain\""),
            "{pending}"
        );
    }

    #[test]
    fn a_node_deactivated_in_n8n_stays_deactivated() {
        let mut flow = export(
            vec![
                n8n("manualTrigger", "Start", json!({})),
                n8n(
                    "set",
                    "Mark",
                    json!({"assignments": {"assignments": [{"name": "a", "value": "1", "type": "string"}]}}),
                ),
                n8n(
                    "if",
                    "Check",
                    json!({"conditions": {"combinator": "and", "conditions": [
                    {"leftValue": "={{ $json.a }}", "rightValue": "1", "operator": {"type": "string", "operation": "equals"}}]}}),
                ),
            ],
            vec![wire("Start", &[&["Mark"]]), wire("Mark", &[&["Check"]])],
        );
        for node in flow["nodes"].as_array_mut().unwrap() {
            if node["name"] != "Start" {
                node["disabled"] = json!(true);
            }
        }
        let converted = convert_n8n(&flow).unwrap();
        assert_eq!(
            converted["report"]["valid"],
            json!(true),
            "{}",
            converted["report"]
        );
        assert_eq!(converted["workflow"]["schema_version"], json!(31));
        assert_eq!(find(&converted, "mark")["disabled"], json!(true));
        // A condition chooses between two outputs: it cannot be skipped, and the report says it will run.
        assert_eq!(find(&converted, "check").get("disabled"), None);
        assert!(
            converted["report"]["pending"]
                .to_string()
                .contains("it will run"),
            "{}",
            converted["report"]
        );
    }

    #[test]
    fn a_schedule_keeps_the_time_zone_of_its_workflow() {
        let scheduled = |rule: Value, zone: Option<&str>| {
            let node = n8n(
                "scheduleTrigger",
                "Tick",
                json!({"rule": {"interval": [rule]}}),
            );
            let mut source = export(vec![node], vec![]);
            if let Some(zone) = zone {
                source["settings"] = json!({ "timezone": zone });
            }
            let converted = convert_n8n(&source).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            (
                find(&converted, "tick")["trigger"]["schedule"].clone(),
                reasons(&converted),
            )
        };
        let daily = json!({"field": "days", "triggerAtHour": 9});
        let (schedule, noted) = scheduled(daily.clone(), Some("America/Sao_Paulo"));
        assert_eq!(schedule, json!("TZ=America/Sao_Paulo 0 9 * * *"));
        assert!(
            noted.contains("in the time zone of the n8n workflow"),
            "{noted}"
        );
        assert!(!noted.contains("no time zone is applied"), "{noted}");
        // A cron line with names, as n8n accepts it.
        let (schedule, _) = scheduled(
            json!({"field": "cronExpression", "expression": "0 30 8 * * MON-FRI"}),
            Some("Europe/Lisbon"),
        );
        assert_eq!(schedule, json!("TZ=Europe/Lisbon 30 8 * * MON-FRI"));
        // No zone in the export, a zone this system does not know, or the
        // instance's default: UTC, and the report says to check.
        for zone in [
            None,
            Some("Nowhere/Missing"),
            Some("DEFAULT"),
            Some("../etc/passwd"),
        ] {
            let (schedule, noted) = scheduled(daily.clone(), zone);
            assert_eq!(schedule, json!("0 9 * * *"), "{zone:?}");
            assert!(noted.contains("no time zone is applied"), "{zone:?}");
        }
        // An interval has no time of day to move.
        let (schedule, _) = scheduled(
            json!({"field": "minutes", "minutesInterval": 15}),
            Some("America/Sao_Paulo"),
        );
        assert_eq!(schedule, json!("@every 15m"));
    }

    #[test]
    fn the_time_zone_of_the_workflow_is_kept_as_its_setting() {
        let converted = |zone: Option<&str>| {
            let mut source = export(vec![n8n("manualTrigger", "Go", json!({}))], vec![]);
            if let Some(zone) = zone {
                source["settings"] = json!({ "timezone": zone });
            }
            let converted = convert_n8n(&source).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            (
                converted["workflow"]["time_zone"].clone(),
                reasons(&converted),
            )
        };
        let (zone, noted) = converted(Some("America/Sao_Paulo"));
        assert_eq!(zone, json!("America/Sao_Paulo"));
        assert!(!noted.contains("reads its clock in UTC"), "{noted}");
        // Without one the workflow has none, and nothing is said.
        let (zone, noted) = converted(None);
        assert_eq!(zone, Value::Null);
        assert!(!noted.contains("clock"), "{noted}");
        // The instance's default is not in the export; a name this system
        // cannot read is not written. Both are said.
        let (zone, noted) = converted(Some("DEFAULT"));
        assert_eq!(zone, Value::Null);
        assert!(noted.contains("time zone of its n8n instance"), "{noted}");
        for unread in ["Nowhere/Missing", "../etc/passwd"] {
            let (zone, noted) = converted(Some(unread));
            assert_eq!(zone, Value::Null, "{unread}");
            assert!(noted.contains("cannot be read here"), "{unread}: {noted}");
        }
    }

    #[test]
    fn a_date_step_keeps_the_time_zone_of_its_workflow() {
        let dated = |parameters: Value, zone: Option<&str>| {
            let mut source = export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    n8n("dateTime", "When", parameters),
                ],
                vec![wire("Go", &[&["When"]])],
            );
            if let Some(zone) = zone {
                source["settings"] = json!({ "timezone": zone });
            }
            let converted = convert_n8n(&source).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            (
                find(&converted, "when")["transform"].clone(),
                reasons(&converted),
            )
        };
        let format =
            json!({"operation": "formatDate", "date": "={{ $json.at }}", "format": "yyyy-MM-dd"});
        let (binding, noted) = dated(format.clone(), Some("America/Sao_Paulo"));
        assert_eq!(binding["utc_offset"], json!("America/Sao_Paulo"));
        assert!(
            noted.contains("in the time zone of the n8n workflow"),
            "{noted}"
        );
        assert!(!noted.contains("no time zone is applied"), "{noted}");
        for zone in [None, Some("DEFAULT"), Some("Nowhere/Missing")] {
            let (binding, noted) = dated(format.clone(), zone);
            assert!(binding.get("utc_offset").is_none(), "{zone:?}");
            assert!(noted.contains("no time zone is applied"), "{zone:?}");
        }
        // The time between two dates is the same in every zone.
        let between = json!({"operation": "getTimeBetweenDates", "startDate": "={{ $json.a }}",
            "endDate": "={{ $json.b }}", "units": ["day"]});
        let (binding, _) = dated(between, Some("America/Sao_Paulo"));
        assert_eq!(binding["operation"], json!("date_diff"));
        assert!(binding.get("utc_offset").is_none());
        let calendar = json!({"operation": "getTimeBetweenDates", "startDate": "={{ $json.a }}",
            "endDate": "={{ $json.b }}", "units": ["month"]});
        let (binding, _) = dated(calendar, Some("America/Sao_Paulo"));
        assert_eq!(binding["operation"], json!("date_diff"));
        assert_eq!(binding["utc_offset"], json!("America/Sao_Paulo"));
    }

    #[test]
    fn a_condition_with_several_tests_stays_one_condition() {
        let branch = |parameters: Value| {
            let source = export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    n8n("if", "Check", parameters),
                    n8n("set", "Yes", json!({})),
                    n8n("set", "No", json!({})),
                ],
                vec![
                    wire("Go", &[&["Check"]]),
                    wire("Check", &[&["Yes"], &["No"]]),
                ],
            );
            convert_n8n(&source).unwrap()
        };
        let test = |left: &str, operation: &str, right: Value, kind: &str| json!({ "leftValue": left, "rightValue": right, "operator": { "type": kind, "operation": operation } });
        let both = branch(json!({ "conditions": { "combinator": "and", "conditions": [
            test("={{ $json.state }}", "equals", json!("paid"), "string"),
            test("={{ $json.total }}", "gte", json!(100), "number"),
            test("={{ $json.email }}", "notContains", json!("@test."), "string"),
            test("={{ $json.name }}", "startsWith", json!("Ana"), "string"),
            test("={{ $json.note }}", "notEmpty", json!(""), "string"),
            test("={{ $json.coupon }}", "notExists", json!(""), "string"),
        ] } }));
        assert_eq!(both["report"]["valid"], json!(true), "{}", both["report"]);
        assert_eq!(
            both["workflow"]["schema_version"],
            json!(crate::workflow_conditions::TESTS_VERSION)
        );
        assert_eq!(
            find(&both, "check")["predicate"],
            json!({ "op": "all", "tests": [
                { "op": "eq", "path": ["state"], "value": "paid" },
                { "op": "gt", "path": ["total"], "value": 99 },
                { "op": "not_contains", "path": ["email"], "value": "@test." },
                { "op": "starts_with", "path": ["name"], "value": "Ana" },
                { "op": "not_empty", "path": ["note"] },
                { "op": "missing", "path": ["coupon"] },
            ] })
        );
        assert!(
            edge(&both, "check", "true", "yes") && edge(&both, "check", "false", "no"),
            "{}",
            both["workflow"]["edges"]
        );
        assert!(
            !reasons(&both).contains("rebuild it on a condition node"),
            "{}",
            reasons(&both)
        );

        // "Any" in both shapes n8n has written.
        let either = branch(json!({ "conditions": { "combinator": "or", "conditions": [
            test("={{ $json.a }}", "equals", json!("x"), "string"),
            test("={{ $json.b }}", "endsWith", json!(".pdf"), "string"),
        ] } }));
        assert_eq!(find(&either, "check")["predicate"]["op"], json!("any"));
        let older = branch(json!({ "combineOperation": "any", "conditions": {
            "string": [{ "value1": "={{ $json.a }}", "operation": "isEmpty" }],
            "number": [{ "value1": "={{ $json.n }}", "operation": "larger", "value2": 3 }],
        } }));
        let tests = find(&older, "check")["predicate"].clone();
        assert_eq!(tests["op"], json!("any"));
        assert_eq!(tests["tests"].as_array().unwrap().len(), 2);

        // One comparison the first four can say keeps its old form and schema.
        let plain = branch(json!({ "conditions": { "conditions": [
            test("={{ $json.state }}", "notEquals", json!("paid"), "string"),
        ] } }));
        assert_eq!(
            find(&plain, "check")["predicate"],
            json!({ "op": "eq", "path": ["state"], "value": "paid" })
        );
        assert!(edge(&plain, "check", "false", "yes"));
        assert!(
            plain["workflow"]["schema_version"].as_u64().unwrap()
                < u64::from(crate::workflow_conditions::TESTS_VERSION)
        );
        // One later comparison is a condition of its own.
        let later = branch(json!({ "conditions": { "conditions": [
            test("={{ $json.name }}", "startsWith", json!("Ana"), "string"),
        ] } }));
        assert_eq!(
            find(&later, "check")["predicate"],
            json!({ "op": "starts_with", "path": ["name"], "value": "Ana" })
        );

        // A test this runtime cannot say keeps the whole node a placeholder.
        for bad in [
            test("={{ $json.a }}", "regex", json!("^a"), "string"),
            test(
                "={{ $json.a }}",
                "equals",
                json!("={{ $json.b }}"),
                "string",
            ),
            test("={{ $json.a + 1 }}", "equals", json!("x"), "string"),
            test("={{ $json.a }}", "startsWith", json!(""), "string"),
        ] {
            let mixed = branch(json!({ "conditions": { "combinator": "and", "conditions": [
                test("={{ $json.state }}", "equals", json!("paid"), "string"), bad,
            ] } }));
            assert!(find(&mixed, "check").get("predicate").is_none(), "{bad}");
            assert!(
                reasons(&mixed).contains("rebuild it on a condition node"),
                "{bad}"
            );
        }
        let many = (0..=crate::workflow_conditions::MAX_TESTS)
            .map(|_| test("={{ $json.a }}", "equals", json!("x"), "string"))
            .collect::<Vec<_>>();
        let over = branch(json!({ "conditions": { "conditions": many } }));
        assert!(find(&over, "check").get("predicate").is_none());
    }

    /// A connection into a numbered input of its target.
    fn into(from: &str, outputs: &[&[(&str, usize)]]) -> (String, Value) {
        let main: Vec<Vec<Value>> = outputs
            .iter()
            .map(|targets| {
                targets
                    .iter()
                    .map(|(to, index)| json!({ "node": to, "type": "main", "index": index }))
                    .collect()
            })
            .collect();
        (from.to_owned(), json!({ "main": main }))
    }

    fn port(converted: &Value, from: &str, to: &str) -> Option<String> {
        converted["workflow"]["edges"]
            .as_array()
            .unwrap()
            .iter()
            .find(|edge| edge["from"] == json!(from) && edge["to"] == json!(to))
            .and_then(|edge| edge["to_port"].as_str().map(str::to_owned))
    }

    #[test]
    fn a_merge_becomes_a_join_of_its_branches() {
        let test = json!({ "conditions": { "conditions": [{ "leftValue": "={{ $json.paid }}", "rightValue": "",
            "operator": { "type": "boolean", "operation": "true", "singleValue": true } }] } });
        let nodes = |extra: Vec<Value>| {
            let mut nodes = vec![
                n8n("manualTrigger", "Go", json!({})),
                n8n("if", "Check", test.clone()),
                n8n("set", "Yes", json!({})),
                n8n("set", "No", json!({})),
                n8n("merge", "Merge", json!({})),
                n8n("set", "After", json!({})),
            ];
            nodes.extend(extra);
            nodes
        };
        let branches = convert_n8n(&export(
            nodes(vec![]),
            vec![
                wire("Go", &[&["Check"]]),
                wire("Check", &[&["Yes"], &["No"]]),
                into("Yes", &[&[("Merge", 0)]]),
                into("No", &[&[("Merge", 1)]]),
                wire("Merge", &[&["After"]]),
            ],
        ))
        .unwrap();
        assert_eq!(
            branches["report"]["valid"],
            json!(true),
            "{}",
            branches["report"]
        );
        assert_eq!(
            find(&branches, "merge"),
            &json!({ "id": "merge", "kind": "join", "inputs": ["input1", "input2"] })
        );
        assert_eq!(port(&branches, "yes", "merge").as_deref(), Some("input1"));
        assert_eq!(port(&branches, "no", "merge").as_deref(), Some("input2"));
        assert_eq!(port(&branches, "merge", "after").as_deref(), Some("main"));
        assert_eq!(branches["report"]["placeholders"], json!(0));
        let noted = reasons(&branches);
        assert!(
            noted.contains("hands on what each produced under `inputs`"),
            "{noted}"
        );
        assert!(!noted.contains("dropped"), "{noted}");

        // Three inputs, one of them reached through a node that is left out.
        let three = convert_n8n(&export(
            nodes(vec![
                n8n("set", "Third", json!({})),
                n8n("noOp", "Skip", json!({})),
            ]),
            vec![
                wire("Go", &[&["Check", "Third"]]),
                wire("Check", &[&["Yes"], &["No"]]),
                into("Yes", &[&[("Merge", 0)]]),
                into("No", &[&[("Merge", 2)]]),
                wire("Third", &[&["Skip"]]),
                into("Skip", &[&[("Merge", 1)]]),
                wire("Merge", &[&["After"]]),
            ],
        ))
        .unwrap();
        assert_eq!(three["report"]["valid"], json!(true), "{}", three["report"]);
        assert_eq!(
            find(&three, "merge")["inputs"],
            json!(["input1", "input2", "input3"])
        );
        assert_eq!(port(&three, "third", "merge").as_deref(), Some("input2"));
        assert_eq!(port(&three, "no", "merge").as_deref(), Some("input3"));

        // One connected input: what arrives passes through.
        let single = convert_n8n(&export(
            nodes(vec![]),
            vec![
                wire("Go", &[&["Check"]]),
                wire("Check", &[&["Yes"], &["No"]]),
                into("Yes", &[&[("Merge", 0)]]),
                into("No", &[&[("Merge", 0)]]),
                wire("Merge", &[&["After"]]),
            ],
        ))
        .unwrap();
        assert_eq!(
            single["report"]["valid"],
            json!(true),
            "{}",
            single["report"]
        );
        assert_eq!(
            find(&single, "merge"),
            &json!({ "id": "merge", "kind": "set", "fields": { "converted_from": "merge" } })
        );
        assert_eq!(port(&single, "yes", "merge").as_deref(), Some("main"));
        assert_eq!(port(&single, "no", "merge"), None);
        assert_eq!(single["report"]["placeholders"], json!(1));
        let entry = single["report"]["mapped"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["id"] == json!("merge"))
            .unwrap();
        assert_eq!(
            (&entry["kind"], &entry["placeholder"]),
            (&json!("set"), &json!(true))
        );
        let noted = reasons(&single);
        assert!(
            noted.contains("into input 1 of the merge dropped"),
            "{noted}"
        );
        assert!(
            noted.contains("fewer than two inputs of this merge are connected"),
            "{noted}"
        );

        // A connection that comes back from after the merge would be a loop.
        let looped = convert_n8n(&export(
            nodes(vec![]),
            vec![
                wire("Go", &[&["Yes"]]),
                into("Yes", &[&[("Merge", 0)]]),
                wire("Merge", &[&["After"]]),
                into("After", &[&[("Merge", 1)]]),
            ],
        ))
        .unwrap();
        assert_eq!(
            looped["report"]["valid"],
            json!(true),
            "{}",
            looped["report"]
        );
        assert_eq!(find(&looped, "merge")["kind"], json!("set"));
        assert_eq!(port(&looped, "after", "merge"), None);
        assert!(
            reasons(&looped).contains("a workflow here has no loops"),
            "{}",
            reasons(&looped)
        );

        // Both inputs from one node, and a merge nothing is connected to.
        let twice = convert_n8n(&export(
            nodes(vec![n8n("merge", "Alone", json!({}))]),
            vec![
                wire("Go", &[&["Yes"]]),
                into("Yes", &[&[("Merge", 0), ("Merge", 1)]]),
                wire("Merge", &[&["After"]]),
            ],
        ))
        .unwrap();
        assert_eq!(twice["report"]["valid"], json!(true), "{}", twice["report"]);
        assert_eq!(find(&twice, "merge")["inputs"], json!(["input1", "input2"]));
        assert_eq!(find(&twice, "alone")["kind"], json!("set"));
        assert_eq!(port(&twice, "go", "alone").as_deref(), Some("main"));
    }

    #[test]
    fn the_clock_is_read_in_the_time_zone_of_the_workflow() {
        let stamped = |zone: Option<&str>| {
            let mut source = export(
                vec![
                    n8n("manualTrigger", "Go", json!({})),
                    n8n(
                        "set",
                        "Card",
                        json!({"assignments": {"assignments": [
                            {"name": "day", "value": "={{ $now.toFormat('yyyy-MM-dd') }}"},
                            {"name": "sent", "value": "=Sent {{ $now }} to {{ $json.email }}, again {{ $now }}"}]}}),
                    ),
                ],
                vec![wire("Go", &[&["Card"]])],
            );
            if let Some(zone) = zone {
                source["settings"] = json!({ "timezone": zone });
            }
            let converted = convert_n8n(&source).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            let templates = converted["workflow"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|node| node["transform"]["template"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            (templates, reasons(&converted))
        };
        let (templates, noted) = stamped(Some("America/Sao_Paulo"));
        assert_eq!(
            templates,
            [
                "{{$now | date_in: \"America/Sao_Paulo\" | date: \"yyyy-MM-dd\"}}",
                "Sent {{$now | date_in: \"America/Sao_Paulo\"}} to {{input.email}}, again {{$now | date_in: \"America/Sao_Paulo\"}}",
            ]
        );
        assert!(
            noted.contains("read in the time zone of the n8n workflow"),
            "{noted}"
        );
        assert!(!noted.contains("written in UTC here"), "{noted}");
        // A zone this system does not know, or one that could not be written
        // inside a token, leaves the clock in UTC and says so.
        for zone in [
            None,
            Some("DEFAULT"),
            Some("Nowhere/Missing"),
            Some("UTC\" | upper"),
        ] {
            let (templates, noted) = stamped(zone);
            assert_eq!(templates[0], "{{$now | date: \"yyyy-MM-dd\"}}", "{zone:?}");
            assert!(noted.contains("written in UTC here"), "{zone:?}");
        }
        // A token that is already full is left alone rather than broken.
        let mut full = json!({"a": "{{$now | upper | upper | upper | upper | upper | upper | upper | upper}} {{$nowhere}}"});
        on_the_clock_of(&mut full, "UTC");
        assert_eq!(
            full["a"],
            json!(
                "{{$now | upper | upper | upper | upper | upper | upper | upper | upper}} {{$nowhere}}"
            )
        );
    }

    fn ai(kind: &str, name: &str, parameters: Value) -> Value {
        json!({ "name": name, "type": format!("@n8n/n8n-nodes-langchain.{kind}"), "parameters": parameters })
    }

    /// A connection from a node under an AI node to that node.
    fn under(from: &str, kind: &str, parent: &str) -> (String, Value) {
        let mut outputs = Map::new();
        outputs.insert(
            kind.to_owned(),
            json!([[{ "node": parent, "type": kind, "index": 0 }]]),
        );
        (from.to_owned(), Value::Object(outputs))
    }

    fn chat_agent() -> Value {
        export(
            vec![
                ai("chatTrigger", "Chat", json!({})),
                ai(
                    "agent",
                    "Helper",
                    json!({"promptType": "auto", "options": {"systemMessage": "You answer about orders."}}),
                ),
                ai(
                    "lmChatOpenAi",
                    "OpenAI Chat Model",
                    json!({"model": {"__rl": true, "value": "fixture-cloud-instruct", "mode": "list"}}),
                ),
                ai("toolHttpRequest", "Look up order", json!({})),
                ai("memoryBufferWindow", "Window", json!({})),
                n8n(
                    "set",
                    "Answer",
                    json!({"assignments": {"assignments": [{"name": "answer", "value": "={{ $json.output }}"}]}}),
                ),
            ],
            vec![
                wire("Chat", &[&["Helper"]]),
                wire("Helper", &[&["Answer"]]),
                under("OpenAI Chat Model", "ai_languageModel", "Helper"),
                under("Look up order", "ai_tool", "Helper"),
                under("Window", "ai_memory", "Helper"),
            ],
        )
    }

    #[test]
    fn an_agent_with_what_is_connected_under_it_becomes_an_llm_node() {
        let converted = convert_n8n(&chat_agent()).unwrap();
        let report = &converted["report"];
        assert_eq!(report["valid"], json!(true), "{report}");
        assert_eq!(report["placeholders"], json!(0), "{report}");
        // The model, the tool and the memory are read with the agent.
        assert_eq!(
            report["attached"],
            json!(["Look up order", "OpenAI Chat Model", "Window"])
        );
        assert_eq!(report["dropped"], json!([]));
        assert_eq!(report["mapped"].as_array().unwrap().len(), 3);
        assert_eq!(
            find(&converted, "helper"),
            &json!({"id": "helper", "kind": "llm", "model": {
                "provider_id": PLACE_PROVIDER,
                "prompt": "You answer about orders.\n\n{{input.prompt}}",
                "output_field": "output"}})
        );
        assert!(edge(&converted, "chat", "main", "helper"));
        assert!(edge(&converted, "helper", "main", "answer"));
        assert_eq!(converted["workflow"]["nodes"].as_array().unwrap().len(), 3);
        // The step after it still finds the reply where n8n wrote it.
        assert_eq!(
            find(&converted, "answer")["transform"]["template"],
            json!("{{input.output}}")
        );
        let noted = reasons(&converted);
        let fallback_notice = format!(
            "n8n used the model `fixture-cloud-instruct` (lmChatOpenAi); no provider here serves it: `{PLACE_PROVIDER}` was written as its place"
        );
        for expected in [
            fallback_notice.as_str(),
            "the system message was written at the start of the prompt",
            "the reply is written to `output`, where n8n wrote it",
            "1 tool(s) connected in n8n (Look up order) are not called by an llm node",
            "the chat memory connected in n8n is not carried over",
            "The message arrives as `prompt` here (n8n: `chatInput`)",
        ] {
            assert!(noted.contains(expected), "{expected}: {noted}");
        }

        // A provider here that serves the model is written; one asked for wins.
        let known = Models {
            chosen: None,
            known: vec![
                ("local".into(), "fixture-small-local".into()),
                ("openai-main".into(), "fixture-cloud-instruct".into()),
            ],
        };
        let matched = convert_n8n_with(&chat_agent(), &known).unwrap();
        assert_eq!(
            find(&matched, "helper")["model"]["provider_id"],
            json!("openai-main")
        );
        assert!(
            reasons(&matched)
                .contains("the provider `openai-main`, which serves that model here, was written")
        );
        let asked = Models {
            chosen: Some("local".into()),
            ..known
        };
        let chosen = convert_n8n_with(&chat_agent(), &asked).unwrap();
        assert_eq!(
            find(&chosen, "helper")["model"]["provider_id"],
            json!("local")
        );
        assert!(reasons(&chosen).contains("the provider `local` was written, as asked"));
    }

    #[test]
    fn chains_and_model_messages_are_read_and_the_rest_says_why_not() {
        let one = |node: Value, wires: Vec<(String, Value)>, more: Vec<Value>| {
            let mut nodes = vec![n8n("manualTrigger", "Go", json!({})), node];
            nodes.extend(more);
            let mut all = vec![wire("Go", &[&["Ask"]])];
            all.extend(wires);
            let converted = convert_n8n(&export(nodes, all)).unwrap();
            assert_eq!(
                converted["report"]["valid"],
                json!(true),
                "{}",
                converted["report"]
            );
            (find(&converted, "ask").clone(), reasons(&converted))
        };
        // A chain: its own prompt, its system messages first, the reply in `text`.
        let (chain, noted) = one(
            ai(
                "chainLlm",
                "Ask",
                json!({"promptType": "define", "text": "=Summarise {{ $json.text }}",
                    "messages": {"messageValues": [
                        {"message": "Be brief."},
                        {"type": "AIMessagePromptTemplate", "message": "Sure."}]}}),
            ),
            vec![under("Model", "ai_languageModel", "Ask")],
            vec![ai(
                "lmChatOllama",
                "Model",
                json!({"model": "fixture-local.1:tag"}),
            )],
        );
        assert_eq!(
            chain["model"],
            json!({"provider_id": PLACE_PROVIDER, "prompt": "Be brief.\n\nSummarise {{input.text}}", "output_field": "text"})
        );
        assert!(
            noted.contains("`fixture-local.1:tag` (lmChatOllama)"),
            "{noted}"
        );
        assert!(
            noted.contains("a message of the chain was left out"),
            "{noted}"
        );
        // An agent outside a chat, taking its prompt from the item, as older exports do.
        let (agent, noted) = one(
            ai("agent", "Ask", json!({"text": "={{ $json.question }}"})),
            vec![],
            vec![],
        );
        assert_eq!(agent["model"]["prompt"], json!("{{input.question}}"));
        assert!(noted.contains("no model was connected in n8n"), "{noted}");
        let (agent, _) = one(
            ai("agent", "Ask", json!({"promptType": "auto"})),
            vec![],
            vec![],
        );
        assert_eq!(agent["model"]["prompt"], json!("{{input.chatInput}}"));
        let (agent, _) = one(
            ai("agent", "Ask", json!({"promptType": "guardrails"})),
            vec![],
            vec![],
        );
        assert_eq!(agent["model"]["prompt"], json!("{{input.guardrailsInput}}"));
        // An export leaves out the prompt n8n fills in by itself, and its
        // name changed with the version of the chain.
        for (version, field) in [
            (1.0, "input"),
            (1.2, "chat_input"),
            (1.3, "chatInput"),
            (1.7, "chatInput"),
        ] {
            let mut chain = ai("chainLlm", "Ask", json!({}));
            chain["typeVersion"] = json!(version);
            let (chain, _) = one(chain, vec![], vec![]);
            assert_eq!(
                chain["model"]["prompt"],
                json!(format!("{{{{input.{field}}}}}")),
                "{version}"
            );
        }
        // OpenAI's own node names its model itself.
        let (message, noted) = one(
            ai(
                "openAi",
                "Ask",
                json!({"modelId": {"value": "fixture-cloud-translate"}, "messages": {"values": [
                    {"role": "system", "content": "Answer in Portuguese."},
                    {"content": "=Translate {{ $json.text }}"},
                    {"role": "assistant", "content": "Claro."}]}}),
            ),
            vec![],
            vec![],
        );
        assert_eq!(
            message["model"],
            json!({"provider_id": PLACE_PROVIDER, "prompt": "Answer in Portuguese.\n\nTranslate {{input.text}}", "output_field": "content"})
        );
        assert!(
            noted.contains("`fixture-cloud-translate` (openAi)")
                && noted.contains("n8n had it under `message.content`"),
            "{noted}"
        );

        // What is not written says why.
        for (node, reason) in [
            (
                ai(
                    "agent",
                    "Ask",
                    json!({"promptType": "define", "text": "={{ $json.a + $json.b }}"}),
                ),
                "its prompt is empty or an expression this converter does not read",
            ),
            (
                ai("agent", "Ask", json!({"promptType": "define"})),
                "its prompt is empty or an expression this converter does not read",
            ),
            (
                ai(
                    "agent",
                    "Ask",
                    json!({"promptType": "define", "text": "x".repeat(5_000)}),
                ),
                "longer than the 4,096 characters",
            ),
            (
                ai(
                    "openAi",
                    "Ask",
                    json!({"resource": "image", "operation": "generate"}),
                ),
                "only the AI Agent, the Basic LLM Chain and OpenAI's message-a-model node are converted",
            ),
            (
                ai("chainRetrievalQa", "Ask", json!({})),
                "only the AI Agent, the Basic LLM Chain and OpenAI's message-a-model node are converted",
            ),
        ] {
            let (kept, noted) = one(node, vec![], vec![]);
            assert_eq!(kept["kind"], json!("set"), "{reason}");
            assert!(noted.contains(reason), "{reason}: {noted}");
        }
        // A key pasted into a prompt is not written into the workflow.
        let key = format!("sk-{}", "a1B2".repeat(12));
        let (kept, noted) = one(
            ai(
                "agent",
                "Ask",
                json!({"promptType": "define", "text": format!("Use {key}")}),
            ),
            vec![],
            vec![],
        );
        assert_eq!(kept["kind"], json!("set"));
        assert!(!noted.contains(&key) && !kept.to_string().contains(&key));
    }
}
