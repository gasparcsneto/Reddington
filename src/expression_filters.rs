//! Functions for template tokens: `{{input.name | trim | upper}}`.
//!
//! A token is a value followed by functions, each after a `|`. A function
//! takes the value on its left and, after a colon, fixed arguments:
//! `{{input.total | times: 1.2 | round: 2}}`. Binary arithmetic also accepts a
//! numeric input field, e.g. `{{input.price | times: input.quantity}}`.
//! The conditional, default and integer-sized filters accept scalar input
//! fields; replace, split, join and pluck accept exact text input fields as arguments.
//! Date filters accept exact input fields for their existing argument positions.
//! Everything here is plain deterministic code over supplied JSON values:
//! no evaluation of user code, no external access, and bounded work/output.
//!
//! A token whose function is unknown, gets the wrong kind of value or fails
//! (a division by zero, a text that is not a date) is left in the text as it
//! was written, the way an unknown token always was, so the mistake is seen.
use crate::datetime;
use crate::model_providers::contains_secret_material;
use serde_json::{Map, Number, Value, json};

/// Functions in one token.
pub const MAX_CALLS: usize = 8;
/// Arguments of one function.
const MAX_ARGS: usize = 3;
/// Bytes of a text a function may produce (the limit of a rendered template).
const MAX_TEXT: usize = 16 * 1024;
/// Items of a list a function may produce.
const MAX_ITEMS: usize = 1_000;

/// One function of a token, as written.
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Argument>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Argument {
    Literal(Value),
    /// Path within the current input. Only binary arithmetic accepts it.
    NumericInput(String),
    /// Exact scalar input value; each accepting function validates its type.
    ScalarInput(String),
    /// Exact bounded string input, accepted by replace, split, join and pluck.
    TextInput(String),
}

/// What the Studio lists for people to pick from.
pub struct Described {
    pub name: &'static str,
    pub group: &'static str,
    pub usage: &'static str,
    pub about: &'static str,
}

pub const CATALOG: [Described; 38] = [
    Described {
        name: "upper",
        group: "Text",
        usage: "upper",
        about: "UPPER CASE",
    },
    Described {
        name: "lower",
        group: "Text",
        usage: "lower",
        about: "lower case",
    },
    Described {
        name: "capitalize",
        group: "Text",
        usage: "capitalize",
        about: "First letter in upper case",
    },
    Described {
        name: "trim",
        group: "Text",
        usage: "trim",
        about: "Without spaces at both ends",
    },
    Described {
        name: "replace",
        group: "Text",
        usage: "replace: \"from\", \"to\"",
        about: "Every `from` becomes `to`; either may be a text input.path",
    },
    Described {
        name: "truncate",
        group: "Text",
        usage: "truncate: 80",
        about: "At most that many characters; count may be an integer input.path",
    },
    Described {
        name: "slice",
        group: "Text",
        usage: "slice: 0, 10",
        about: "Part of a text or list: start, then count; either may be an integer input.path (negative start counts from the end)",
    },
    Described {
        name: "split",
        group: "Text",
        usage: "split: \",\"",
        about: "A text cut into a list; separator may be a text input.path",
    },
    Described {
        name: "url_encode",
        group: "Text",
        usage: "url_encode",
        about: "Safe to put in a URL",
    },
    Described {
        name: "length",
        group: "Text",
        usage: "length",
        about: "Characters of a text, items of a list, fields of an object",
    },
    Described {
        name: "default",
        group: "Text",
        usage: "default: \"n/a\"",
        about: "The given value when missing or empty; a scalar input.path is also accepted",
    },
    Described {
        name: "if_equal",
        group: "Text",
        usage: "if_equal: \"yes\", \"accepted\", \"other\"",
        about: "Exact scalar JSON equality; operands may be literals or input paths",
    },
    Described {
        name: "bool_and",
        group: "Logic",
        usage: "bool_and: true",
        about: "Both operands must be JSON booleans; second may be an input.path",
    },
    Described {
        name: "bool_or",
        group: "Logic",
        usage: "bool_or: false",
        about: "Either operand is true; both must be JSON booleans; second may be an input.path",
    },
    Described {
        name: "bool_not",
        group: "Logic",
        usage: "bool_not",
        about: "Invert a JSON boolean; no coercion",
    },
    Described {
        name: "json",
        group: "Text",
        usage: "json",
        about: "The value written as JSON",
    },
    Described {
        name: "first",
        group: "List",
        usage: "first",
        about: "First item of a list",
    },
    Described {
        name: "last",
        group: "List",
        usage: "last",
        about: "Last item of a list",
    },
    Described {
        name: "join",
        group: "List",
        usage: "join: \", \"",
        about: "A list written as one text; separator may be a text input.path",
    },
    Described {
        name: "reverse",
        group: "List",
        usage: "reverse",
        about: "A list or text back to front",
    },
    Described {
        name: "sum",
        group: "List",
        usage: "sum",
        about: "The numbers of a list added up",
    },
    Described {
        name: "min",
        group: "List",
        usage: "min",
        about: "Smallest number of a list",
    },
    Described {
        name: "max",
        group: "List",
        usage: "max",
        about: "Largest number of a list",
    },
    Described {
        name: "pluck",
        group: "List",
        usage: "pluck: \"name\"",
        about: "One exact field of every list item; field name may be a text input.path",
    },
    Described {
        name: "keys",
        group: "List",
        usage: "keys",
        about: "The field names of an object",
    },
    Described {
        name: "number",
        group: "Number",
        usage: "number",
        about: "A text read as a number",
    },
    Described {
        name: "plus",
        group: "Number",
        usage: "plus: 1",
        about: "Addition; the second operand may be an input field",
    },
    Described {
        name: "minus",
        group: "Number",
        usage: "minus: 1",
        about: "Subtraction; the second operand may be an input field",
    },
    Described {
        name: "times",
        group: "Number",
        usage: "times: 2",
        about: "Multiplication; the second operand may be an input field",
    },
    Described {
        name: "divided_by",
        group: "Number",
        usage: "divided_by: 2",
        about: "Division; the second operand may be an input field",
    },
    Described {
        name: "modulo",
        group: "Number",
        usage: "modulo: 2",
        about: "Remainder; the second operand may be an input field",
    },
    Described {
        name: "round",
        group: "Number",
        usage: "round: 2",
        about: "Rounded to that many decimal places (none: a whole number); count may be an integer input.path",
    },
    Described {
        name: "floor",
        group: "Number",
        usage: "floor",
        about: "Rounded down",
    },
    Described {
        name: "ceil",
        group: "Number",
        usage: "ceil",
        about: "Rounded up",
    },
    Described {
        name: "abs",
        group: "Number",
        usage: "abs",
        about: "Without its sign",
    },
    Described {
        name: "date",
        group: "Date",
        usage: "date: \"yyyy-MM-dd\"",
        about: "A date written in that format (none: ISO 8601); format may be a text input.path",
    },
    Described {
        name: "date_add",
        group: "Date",
        usage: "date_add: 7, \"day\"",
        about: "A date moved by an amount of second, minute, hour, day, week, month or year; a time zone as a third value keeps the time of day on its clock. Amount, unit and zone may be input paths",
    },
    Described {
        name: "date_in",
        group: "Date",
        usage: "date_in: \"America/Sao_Paulo\"",
        about: "The same moment on the clock of a time zone or offset; zone may be a text input.path; put it before date to format local time",
    },
];

/// Where the first `|` outside quotes is, if the token has functions at all.
fn first_pipe(raw: &str) -> Option<usize> {
    let mut quote = None;
    for (index, character) in raw.char_indices() {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), close) if open == close => quote = None,
            (None, '|') => return Some(index),
            _ => {}
        }
    }
    None
}

/// Cuts `text` at every `separator` that is outside quotes.
fn cut(text: &str, separator: char) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let (mut quote, mut start) = (None, 0);
    for (index, character) in text.char_indices() {
        match (quote, character) {
            (None, '"' | '\'') => quote = Some(character),
            (Some(open), close) if open == close => quote = None,
            (None, found) if found == separator => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    // A quote left open is a mistake in the token.
    quote.is_none().then(|| {
        parts.push(&text[start..]);
        parts
    })
}

fn argument(text: &str) -> Option<Value> {
    let text = text.trim();
    for quote in ['"', '\''] {
        if text.len() >= 2 && text.starts_with(quote) && text.ends_with(quote) {
            let inner = &text[1..text.len() - 1];
            return (!inner.contains(quote)).then(|| json!(inner));
        }
    }
    match text {
        "true" => return Some(json!(true)),
        "false" => return Some(json!(false)),
        "null" => return Some(Value::Null),
        _ => {}
    }
    let digits = text.strip_prefix('-').unwrap_or(text);
    let plain = !digits.is_empty()
        && digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.')
        && digits.bytes().filter(|byte| *byte == b'.').count() <= 1
        && !digits.starts_with('.')
        && !digits.ends_with('.');
    if !plain {
        return None;
    }
    if let Ok(whole) = text.parse::<i64>() {
        return Some(json!(whole));
    }
    text.parse::<f64>().ok().and_then(number)
}

fn binary_arithmetic(name: &str) -> bool {
    matches!(name, "plus" | "minus" | "times" | "divided_by" | "modulo")
}

fn date_operands(name: &str) -> bool {
    matches!(name, "date" | "date_add" | "date_in")
}

fn scalar_operands(name: &str) -> bool {
    date_operands(name)
        || matches!(name, "bool_and" | "bool_or")
        || matches!(
            name,
            "if_equal" | "default" | "truncate" | "slice" | "round"
        )
}

fn text_operands(name: &str) -> bool {
    matches!(name, "replace" | "split" | "join" | "pluck")
}

fn parsed_argument(text: &str, name: &str) -> Option<Argument> {
    if (binary_arithmetic(name) || scalar_operands(name) || text_operands(name))
        && let Some(path) = text.trim().strip_prefix("input.")
        && path.len() <= 256
        && path.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        })
    {
        return Some(if binary_arithmetic(name) {
            Argument::NumericInput(path.to_owned())
        } else if scalar_operands(name) {
            Argument::ScalarInput(path.to_owned())
        } else {
            Argument::TextInput(path.to_owned())
        });
    }
    argument(text).map(Argument::Literal)
}

/// Splits a token into the value it starts with and its functions. `None`
/// when the token has no function; `Some(Err(()))` when it has functions that
/// cannot be read.
#[allow(clippy::result_unit_err)]
pub fn split(raw: &str) -> Option<Result<(&str, Vec<Call>), ()>> {
    let pipe = first_pipe(raw)?;
    let head = raw[..pipe].trim();
    let read = || -> Option<Vec<Call>> {
        let parts = cut(&raw[pipe + 1..], '|')?;
        if head.is_empty() || parts.len() > MAX_CALLS {
            return None;
        }
        parts
            .into_iter()
            .map(|part| {
                let (name, rest) = match part.split_once(':') {
                    Some((name, rest)) => (name.trim(), Some(rest)),
                    None => (part.trim(), None),
                };
                let known = !name.is_empty()
                    && name.len() <= 24
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'_');
                if !known {
                    return None;
                }
                let args = match rest {
                    Some(rest) => cut(rest, ',')?
                        .into_iter()
                        .map(|text| parsed_argument(text, name))
                        .collect::<Option<Vec<_>>>()?,
                    None => Vec::new(),
                };
                (args.len() <= MAX_ARGS).then(|| Call {
                    name: name.to_owned(),
                    args,
                })
            })
            .collect()
    };
    Some(read().map(|calls| (head, calls)).ok_or(()))
}

/// A whole number stays a whole number; anything not finite is no number.
fn number(value: f64) -> Option<Value> {
    if !value.is_finite() {
        return None;
    }
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        return Some(json!(value as i64));
    }
    Number::from_f64(value).map(Value::Number)
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn float_of(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

fn whole_arg(args: &[Value], index: usize) -> Option<i64> {
    args.get(index).and_then(Value::as_i64)
}

fn text_arg(args: &[Value], index: usize) -> Option<&str> {
    args.get(index).and_then(Value::as_str)
}

fn bounded(text: String) -> Option<Value> {
    (text.len() <= MAX_TEXT).then_some(Value::String(text))
}

fn arithmetic(value: &Value, args: &[Value], name: &str) -> Option<Value> {
    if args.len() != 1 {
        return None;
    }
    if let (Some(left), Some(right)) = (value.as_i64(), args[0].as_i64()) {
        // Whole numbers stay whole, and a result too large for one is refused
        // rather than rounded. Only a division with a remainder is a fraction.
        let whole = match name {
            "plus" => left.checked_add(right),
            "minus" => left.checked_sub(right),
            "times" => left.checked_mul(right),
            "modulo" => left.checked_rem_euclid(right),
            "divided_by" if left.checked_rem(right).is_none() => None,
            "divided_by" if left.checked_rem(right) == Some(0) => left.checked_div(right),
            "divided_by" => return number(left as f64 / right as f64),
            _ => None,
        };
        return whole.map(|whole| json!(whole));
    }
    let (left, right) = (float_of(value)?, float_of(&args[0])?);
    number(match name {
        "plus" => left + right,
        "minus" => left - right,
        "times" => left * right,
        "divided_by" if right != 0.0 => left / right,
        _ => return None,
    })
}

fn rounded(value: &Value, args: &[Value], name: &str) -> Option<Value> {
    let source = float_of(value)?;
    let places = match (name, args) {
        ("round", [places]) => places.as_i64().filter(|places| (0..=10).contains(places))?,
        (_, []) => 0,
        _ => return None,
    };
    let scale = 10f64.powi(places as i32);
    let scaled = source * scale;
    number(
        match name {
            "round" => scaled.round(),
            "floor" => scaled.floor(),
            "ceil" => scaled.ceil(),
            _ => return None,
        } / scale,
    )
}

fn slice(value: &Value, args: &[Value]) -> Option<Value> {
    let start = whole_arg(args, 0)?;
    let count = match args.len() {
        1 => None,
        2 => Some(usize::try_from(whole_arg(args, 1)?).ok()?),
        _ => return None,
    };
    let window = |len: usize| {
        let from = if start < 0 {
            len.saturating_sub(usize::try_from(start.unsigned_abs()).unwrap_or(usize::MAX))
        } else {
            usize::try_from(start).unwrap_or(usize::MAX).min(len)
        };
        (
            from,
            count.map_or(len, |count| from.saturating_add(count).min(len)),
        )
    };
    match value {
        Value::Array(items) => {
            let (from, to) = window(items.len());
            Some(Value::Array(items[from..to].to_vec()))
        }
        other => {
            let characters: Vec<char> = text_of(other)?.chars().collect();
            let (from, to) = window(characters.len());
            Some(Value::String(characters[from..to].iter().collect()))
        }
    }
}

fn numbers(value: &Value) -> Option<Vec<f64>> {
    value.as_array()?.iter().map(float_of).collect()
}

fn url_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn date(value: &Value, args: &[Value], name: &str) -> Option<Value> {
    let moment = datetime::parse(value)?;
    match (name, args) {
        ("date", []) => Some(json!(datetime::to_iso(moment))),
        ("date", [Value::String(pattern)]) if !pattern.is_empty() && pattern.len() <= 64 => {
            bounded(datetime::format(moment, pattern))
        }
        ("date_add", [amount, Value::String(unit)]) => {
            let unit = serde_json::from_value(json!(unit)).ok()?;
            let moved = datetime::add(moment, amount.as_i64()?, unit)?;
            Some(json!(datetime::to_iso(moved)))
        }
        ("date_add", [amount, Value::String(unit), Value::String(name)]) => {
            let unit = serde_json::from_value(json!(unit)).ok()?;
            let moved = datetime::add_in(moment, amount.as_i64()?, unit, &zone(name)?)?;
            Some(json!(datetime::to_iso(moved)))
        }
        ("date_in", [Value::String(name)]) => {
            Some(json!(datetime::to_iso(moment.in_zone(&zone(name)?))))
        }
        _ => None,
    }
}

/// A time zone named in a function: an offset (`-03:00`) or a zone name
/// (`America/Sao_Paulo`). `None` when there is no such zone on this machine.
fn zone(name: &str) -> Option<crate::schedule_zone::Zone> {
    (!name.is_empty() && name.len() <= 64)
        .then(|| crate::schedule_zone::zone(name).ok())
        .flatten()
}

fn call(value: Value, name: &str, args: &[Value]) -> Option<Value> {
    let none = args.is_empty();
    match name {
        "default" if args.len() == 1 => Some(match &value {
            Value::Null => args[0].clone(),
            Value::String(text) if text.is_empty() => args[0].clone(),
            _ => value,
        }),
        "if_equal" if args.len() == 3 => {
            if value.is_array()
                || value.is_object()
                || args
                    .iter()
                    .any(|arg| arg.is_array() || arg.is_object() || holds_secret(arg))
            {
                return None;
            }
            let chosen = &args[if value == args[0] { 1 } else { 2 }];
            match chosen {
                Value::String(text) => bounded(text.clone()),
                _ => Some(chosen.clone()),
            }
        }
        "bool_and" | "bool_or" if args.len() == 1 => {
            let left = value.as_bool()?;
            let right = args[0].as_bool()?;
            Some(json!(if name == "bool_and" {
                left && right
            } else {
                left || right
            }))
        }
        "bool_not" if none => Some(json!(!value.as_bool()?)),
        "upper" if none => bounded(text_of(&value)?.to_uppercase()),
        "lower" if none => bounded(text_of(&value)?.to_lowercase()),
        "trim" if none => Some(json!(text_of(&value)?.trim())),
        "capitalize" if none => {
            let text = text_of(&value)?;
            let mut characters = text.chars();
            bounded(match characters.next() {
                Some(first) => first.to_uppercase().chain(characters).collect(),
                None => String::new(),
            })
        }
        "replace" if args.len() == 2 => {
            let (from, to) = (text_arg(args, 0)?, text_arg(args, 1)?);
            let text = text_of(&value)?;
            if from.is_empty() || text.matches(from).count().saturating_mul(to.len()) > MAX_TEXT {
                return None;
            }
            bounded(text.replace(from, to))
        }
        "truncate" if args.len() == 1 => {
            let keep = usize::try_from(whole_arg(args, 0)?).ok()?;
            Some(json!(
                text_of(&value)?.chars().take(keep).collect::<String>()
            ))
        }
        "slice" => slice(&value, args),
        "split" if args.len() == 1 => {
            let separator = text_arg(args, 0)?;
            let text = text_of(&value)?;
            if separator.is_empty() {
                return None;
            }
            let parts: Vec<Value> = text.split(separator).map(|part| json!(part)).collect();
            (parts.len() <= MAX_ITEMS).then_some(Value::Array(parts))
        }
        "url_encode" if none => bounded(url_encode(&text_of(&value)?)),
        "length" if none => Some(json!(match &value {
            Value::Array(items) => items.len(),
            Value::Object(fields) => fields.len(),
            Value::Null => 0,
            other => text_of(other)?.chars().count(),
        })),
        "json" if none => bounded(value.to_string()),
        "first" if none => Some(value.as_array()?.first().cloned().unwrap_or(Value::Null)),
        "last" if none => Some(value.as_array()?.last().cloned().unwrap_or(Value::Null)),
        "join" if args.len() <= 1 => {
            let separator = if none { ", " } else { text_arg(args, 0)? };
            let parts: Vec<String> = value
                .as_array()?
                .iter()
                .map(|item| match item {
                    Value::Null => Some(String::new()),
                    Value::Array(_) | Value::Object(_) => Some(item.to_string()),
                    other => text_of(other),
                })
                .collect::<Option<_>>()?;
            let size: usize = parts.iter().map(String::len).sum::<usize>()
                + separator.len().saturating_mul(parts.len());
            (size <= MAX_TEXT).then(|| json!(parts.join(separator)))
        }
        "reverse" if none => Some(match &value {
            Value::Array(items) => Value::Array(items.iter().rev().cloned().collect()),
            other => json!(text_of(other)?.chars().rev().collect::<String>()),
        }),
        "sum" if none => number(numbers(&value)?.into_iter().sum()),
        "min" if none => number(numbers(&value)?.into_iter().reduce(f64::min)?),
        "max" if none => number(numbers(&value)?.into_iter().reduce(f64::max)?),
        "pluck" if args.len() == 1 => {
            let field = text_arg(args, 0)?;
            Some(Value::Array(
                value
                    .as_array()?
                    .iter()
                    .map(|item| item.get(field).cloned().unwrap_or(Value::Null))
                    .collect(),
            ))
        }
        "keys" if none => Some(Value::Array(
            value.as_object()?.keys().map(|key| json!(key)).collect(),
        )),
        "number" if none => match &value {
            Value::Number(_) => Some(value),
            Value::String(text) => argument(text).filter(Value::is_number),
            _ => None,
        },
        "plus" | "minus" | "times" | "divided_by" | "modulo" => arithmetic(&value, args, name),
        "round" | "floor" | "ceil" => rounded(&value, args, name),
        "abs" if none => match value.as_i64() {
            Some(whole) => whole.checked_abs().map(|whole| json!(whole)),
            None => number(float_of(&value)?.abs()),
        },
        "date" | "date_add" | "date_in" => date(&value, args, name),
        _ => None,
    }
}

fn holds_secret(value: &Value) -> bool {
    match value {
        Value::String(text) => contains_secret_material(text),
        Value::Array(items) => items.iter().any(holds_secret),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| contains_secret_material(key) || holds_secret(value)),
        _ => false,
    }
}

/// Runs the functions over a value. `None` when one of them does not apply.
///
/// A value that holds something shaped like a key is refused: a function
/// could cut or rewrite it into a text the checks on outputs no longer know.
pub fn apply(value: Value, calls: &[Call]) -> Option<Value> {
    apply_with(value, calls, |_| None)
}

/// Resolve references exactly once from the supplied input; never interpret
/// a value as another expression or convert numeric-looking text.
pub fn apply_with(
    value: Value,
    calls: &[Call],
    mut lookup: impl FnMut(&str) -> Option<Value>,
) -> Option<Value> {
    if calls.len() > MAX_CALLS || holds_secret(&value) {
        return None;
    }
    calls.iter().try_fold(value, |value, current| {
        if current.args.len() > MAX_ARGS {
            return None;
        }
        let args = current
            .args
            .iter()
            .map(|argument| match argument {
                Argument::Literal(value) => Some(value.clone()),
                Argument::NumericInput(path) if binary_arithmetic(&current.name) => {
                    if path
                        .split('.')
                        .any(crate::workspace_vars::looks_like_secret_key)
                    {
                        return None;
                    }
                    let number = lookup(path)?;
                    float_of(&number)?;
                    Some(number)
                }
                Argument::ScalarInput(path) if scalar_operands(&current.name) => {
                    if path
                        .split('.')
                        .any(crate::workspace_vars::looks_like_secret_key)
                    {
                        return None;
                    }
                    let value = lookup(path)?;
                    if current.name == "default"
                        && value.as_str().is_some_and(|text| text.len() > MAX_TEXT)
                    {
                        return None;
                    }
                    if date_operands(&current.name)
                        && value.as_str().is_some_and(|text| text.len() > 64)
                    {
                        return None;
                    }
                    (!value.is_array() && !value.is_object()).then_some(value)
                }
                Argument::TextInput(path) if text_operands(&current.name) => {
                    if path
                        .split('.')
                        .any(crate::workspace_vars::looks_like_secret_key)
                    {
                        return None;
                    }
                    if current.name == "pluck" && value.as_array()?.len() > MAX_ITEMS {
                        return None;
                    }
                    let value = lookup(path)?;
                    let text = value.as_str()?;
                    if current.name == "pluck"
                        && (text.is_empty()
                            || text.len() > 256
                            || text.chars().any(char::is_control)
                            || crate::workspace_vars::looks_like_secret_key(text))
                    {
                        return None;
                    }
                    (text.len() <= MAX_TEXT).then_some(value)
                }
                Argument::NumericInput(_) | Argument::ScalarInput(_) | Argument::TextInput(_) => {
                    None
                }
            })
            .collect::<Option<Vec<_>>>()?;
        if args.iter().any(holds_secret) {
            return None;
        }
        let result = call(value, &current.name, &args)?;
        (!holds_secret(&result)).then_some(result)
    })
}

/// The catalog as the API gives it.
pub fn catalog() -> Value {
    Value::Array(
        CATALOG
            .iter()
            .map(|item| {
                let mut entry = Map::new();
                entry.insert("name".into(), json!(item.name));
                entry.insert("group".into(), json!(item.group));
                entry.insert("usage".into(), json!(item.usage));
                entry.insert("about".into(), json!(item.about));
                Value::Object(entry)
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(value: Value, functions: &str) -> Option<Value> {
        let token = format!("x | {functions}");
        let (_, calls) = split(&token)?.ok()?;
        apply(value, &calls)
    }

    #[test]
    fn every_argument_and_intermediate_result_is_checked_for_secret_shapes() {
        let secret = format!("{}{}", "sk-", "example".repeat(4));
        assert!(run(Value::Null, &format!("default: '{secret}' | slice: 3")).is_none());
        assert!(
            run(
                json!("prefix"),
                "replace: 'prefix', 'sk-' | replace: '-', '-example' | slice: 3"
            )
            .is_none()
        );
        let key = serde_json::Map::from_iter([(secret, json!("value"))]);
        assert!(run(Value::Object(key), "keys | first | slice: 3").is_none());
    }

    #[test]
    fn conditional_uses_exact_scalar_equality_and_literal_results() {
        assert_eq!(
            run(json!("yes"), "if_equal: 'yes', 'accepted', 'other'"),
            Some(json!("accepted"))
        );
        assert_eq!(
            run(json!("1"), "if_equal: 1, true, false"),
            Some(json!(false))
        );
        assert_eq!(run(json!(1), "if_equal: 1, true, false"), Some(json!(true)));
        assert_eq!(
            run(Value::Null, "if_equal: null, 7, 0 | plus: 3"),
            Some(json!(10))
        );
        assert_eq!(
            run(json!(false), "if_equal: false, null, 'other'"),
            Some(Value::Null)
        );
        assert!(run(json!([1]), "if_equal: 1, 'yes', 'no'").is_none());
        assert!(run(json!(1), "if_equal: 1, 'yes'").is_none());
        assert!(run(json!(1), "if_equal: input.b, 'yes', 'no'").is_none());
        let secret = format!("{}{}", "sk-", "example".repeat(4));
        assert!(run(json!(1), &format!("if_equal: 1, 'yes', '{secret}'")).is_none());
    }

    #[test]
    fn conditional_reads_scalar_input_fields_once_and_checks_all_branches() {
        let (_, calls) = split("input.a | if_equal: input.b, input.yes, input.no")
            .unwrap()
            .unwrap();
        assert_eq!(
            calls[0].args,
            vec![
                Argument::ScalarInput("b".into()),
                Argument::ScalarInput("yes".into()),
                Argument::ScalarInput("no".into()),
            ]
        );
        let answer = |path: &str| match path {
            "b" => Some(json!(1)),
            "yes" => Some(json!("{{input.other}}")),
            "no" => Some(json!(false)),
            _ => None,
        };
        assert_eq!(
            apply_with(json!(1), &calls, answer),
            Some(json!("{{input.other}}"))
        );
        assert_eq!(apply_with(json!("1"), &calls, answer), Some(json!(false)));
        assert!(apply(json!(1), &calls).is_none());
        assert!(
            apply_with(json!(1), &calls, |path| {
                if path == "no" {
                    Some(json!(format!("{}{}", "sk-", "example".repeat(4))))
                } else {
                    answer(path)
                }
            })
            .is_none()
        );
        assert!(
            apply_with(json!(1), &calls, |path| {
                if path == "no" {
                    Some(json!({"nested": "not scalar"}))
                } else {
                    answer(path)
                }
            })
            .is_none()
        );
        assert!(
            apply_with(json!(1), &calls, |path| {
                answer(path).filter(|_| path != "no")
            })
            .is_none()
        );
        let (_, sensitive) = split("input.a | if_equal: input.auth.password, 'yes', 'no'")
            .unwrap()
            .unwrap();
        assert!(apply_with(json!(1), &sensitive, |_| Some(json!(1))).is_none());
        assert_eq!(
            run(json!("input.b"), "if_equal: 'input.b', 'yes', 'no'"),
            Some(json!("yes"))
        );
        for token in [
            "input.a | if_equal: vars.b, 'yes', 'no'",
            "input.a | if_equal: input.b(), 'yes', 'no'",
            "input.a | if_equal: input.b + 1, 'yes', 'no'",
        ] {
            assert!(split(token).unwrap().is_err(), "{token}");
        }
    }

    #[test]
    fn boolean_composition_is_exact_and_checks_both_operands() {
        for (left, right) in [(false, false), (false, true), (true, false), (true, true)] {
            let (_, and) = split("input.a | bool_and: input.b").unwrap().unwrap();
            let (_, or) = split("input.a | bool_or: input.b").unwrap().unwrap();
            assert_eq!(
                apply_with(json!(left), &and, |_| Some(json!(right))),
                Some(json!(left && right))
            );
            assert_eq!(
                apply_with(json!(left), &or, |_| Some(json!(right))),
                Some(json!(left || right))
            );
            assert_eq!(run(json!(left), "bool_not"), Some(json!(!left)));
        }
        let (_, calls) =
            split("input.a | if_equal: 'yes', true, false | bool_and: input.b | bool_not")
                .unwrap()
                .unwrap();
        assert_eq!(
            apply_with(json!("yes"), &calls, |_| Some(json!(true))),
            Some(json!(false))
        );
        for invalid in [Value::Null, json!(1), json!("true"), json!([true])] {
            assert!(run(invalid.clone(), "bool_not").is_none());
            let (_, and) = split("input.a | bool_and: input.b").unwrap().unwrap();
            assert!(apply_with(json!(false), &and, |_| Some(invalid.clone())).is_none());
        }
        let (_, or) = split("input.a | bool_or: input.b").unwrap().unwrap();
        assert!(apply_with(json!(true), &or, |_| None).is_none());
        let (_, refused) = split("input.a | bool_or: input.auth.password")
            .unwrap()
            .unwrap();
        assert!(apply_with(json!(true), &refused, |_| panic!("must not read")).is_none());
        assert!(run(json!(true), "bool_and: 'false'").is_none());
        assert!(run(json!(true), "bool_not: false").is_none());
        assert_eq!(run(json!(true), "bool_and: false"), Some(json!(false)));
    }

    #[test]
    fn numeric_input_arguments_are_resolved_without_evaluation() {
        let (_, calls) = split("input.a | times: input.rows.0.quantity | plus: 2")
            .unwrap()
            .unwrap();
        assert_eq!(
            calls[0].args,
            vec![Argument::NumericInput("rows.0.quantity".into())]
        );
        assert_eq!(
            apply_with(json!(3), &calls, |path| {
                (path == "rows.0.quantity").then(|| json!(4))
            }),
            Some(json!(14))
        );
        assert!(apply(json!(3), &calls).is_none());
        for value in [json!("4"), json!(true), Value::Null, json!([4])] {
            assert!(apply_with(json!(3), &calls, |_| Some(value.clone())).is_none());
        }
        for token in [
            "input.a | plus: vars.B",
            "input.a | plus: input.x()",
            "input.a | plus: input.",
            "input.a | plus: input.b + 1",
        ] {
            assert!(split(token).unwrap().is_err(), "{token}");
        }
        let (_, zero) = split("input.a | divided_by: input.b").unwrap().unwrap();
        assert!(apply_with(json!(3), &zero, |_| Some(json!(0))).is_none());
        let (_, overflow) = split("input.a | plus: input.b").unwrap().unwrap();
        assert!(apply_with(json!(i64::MAX), &overflow, |_| Some(json!(1))).is_none());
    }

    #[test]
    fn numeric_arguments_refuse_sensitive_path_segments_before_lookup() {
        for name in ["plus", "minus", "times", "divided_by", "modulo"] {
            for path in ["auth.password", "API_KEY", "rows.0.token_count"] {
                let token = format!("input.a | {name}: input.{path}");
                let (_, calls) = split(&token).unwrap().unwrap();
                assert!(apply_with(json!(7), &calls, |_| panic!("must not read")).is_none());
            }
        }
        let (_, safe) = split("input.a | plus: input.rows.0.quantity")
            .unwrap()
            .unwrap();
        assert_eq!(
            apply_with(json!(7), &safe, |_| Some(json!(2))),
            Some(json!(9))
        );
    }

    #[test]
    fn scalar_fallback_and_integer_sized_arguments_read_input_once() {
        fn field(value: Value, functions: &str, argument: Value) -> Option<Value> {
            let token = format!("input.x | {functions}");
            let (_, calls) = split(&token)?.ok()?;
            apply_with(value, &calls, |_| Some(argument.clone()))
        }
        assert_eq!(
            field(json!(""), "default: input.x", json!("{{input.other}}")),
            Some(json!("{{input.other}}"))
        );
        assert_eq!(
            field(Value::Null, "default: input.x", json!(false)),
            Some(json!(false))
        );
        assert_eq!(
            field(json!("present"), "default: input.x", json!(2)),
            Some(json!("present"))
        );
        assert_eq!(
            field(json!("ação"), "truncate: input.x", json!(3)),
            Some(json!("açã"))
        );
        assert_eq!(
            field(json!([1, 2, 3]), "slice: input.x, 1", json!(-2)),
            Some(json!([2]))
        );
        assert_eq!(
            field(json!(12.375), "round: input.x", json!(2)),
            Some(json!(12.38))
        );
        for argument in [json!("2"), json!(2.0), json!(false), Value::Null] {
            assert!(field(json!(12.375), "round: input.x", argument).is_none());
        }
        assert!(field(json!("abc"), "truncate: input.x", json!(-1)).is_none());
        assert!(field(json!(""), "default: input.x", json!([1])).is_none());
        assert!(
            field(
                json!(""),
                "default: input.x",
                json!("x".repeat(MAX_TEXT + 1))
            )
            .is_none()
        );
        let (_, calls) = split("input.x | default: input.auth.password")
            .unwrap()
            .unwrap();
        assert!(apply_with(Value::Null, &calls, |_| panic!("must not read")).is_none());
        let (_, missing) = split("input.x | default: input.absent").unwrap().unwrap();
        assert!(apply_with(json!("present"), &missing, |_| None).is_none());
        assert_eq!(run(json!(""), "default: 'input.x'"), Some(json!("input.x")));
    }

    #[test]
    fn text_operands_are_exact_bounded_strings_and_not_reinterpreted() {
        let (_, calls) = split("input.a | replace: input.from, input.to")
            .unwrap()
            .unwrap();
        assert_eq!(
            calls[0].args,
            vec![
                Argument::TextInput("from".into()),
                Argument::TextInput("to".into()),
            ]
        );
        let lookup = |path: &str| match path {
            "from" => Some(json!("old")),
            "to" => Some(json!("{{input.other}}")),
            _ => None,
        };
        assert_eq!(
            apply_with(json!("old old"), &calls, lookup),
            Some(json!("{{input.other}} {{input.other}}"))
        );
        for invalid in [
            json!(1),
            Value::Null,
            json!(true),
            json!(["old"]),
            json!("x".repeat(MAX_TEXT + 1)),
            json!(format!("sk-{}", "example".repeat(4))),
        ] {
            assert!(
                apply_with(json!("old"), &calls, |path| {
                    if path == "to" {
                        Some(invalid.clone())
                    } else {
                        lookup(path)
                    }
                })
                .is_none()
            );
        }
        assert!(apply(json!("old"), &calls).is_none());
        let (_, separators) = split("input.a | split: input.sep | join: input.glue")
            .unwrap()
            .unwrap();
        assert_eq!(
            apply_with(json!("a/b/c"), &separators, |path| match path {
                "sep" => Some(json!("/")),
                "glue" => Some(json!(" & ")),
                _ => None,
            }),
            Some(json!("a & b & c"))
        );
        let (_, sensitive) = split("input.a | replace: 'old', input.auth.password")
            .unwrap()
            .unwrap();
        let refused = apply_with(json!("old"), &sensitive, |_| panic!("must not read"));
        assert!(refused.is_none());
        assert_eq!(
            run(json!("input.from"), "replace: 'input.from', 'literal'"),
            Some(json!("literal"))
        );
        for token in [
            "input.a | replace: vars.b, 'x'",
            "input.a | split: input.b()",
            "input.a | join: input.b + 1",
            "input.a | upper: input.b",
        ] {
            assert!(split(token).unwrap().is_err(), "{token}");
        }
    }

    #[test]
    fn tokens_are_split_into_a_value_and_its_functions() {
        assert!(split("input.name").is_none());
        assert!(split("input.name.upper").is_none());
        let (head, calls) = split(" input.name | trim | replace: \"a|b\", 'c, d' | slice: -3, 2 ")
            .unwrap()
            .unwrap();
        assert_eq!(head, "input.name");
        assert_eq!(calls.len(), 3);
        assert_eq!(
            calls[0],
            Call {
                name: "trim".into(),
                args: vec![]
            }
        );
        assert_eq!(
            calls[1].args,
            vec![
                Argument::Literal(json!("a|b")),
                Argument::Literal(json!("c, d"))
            ]
        );
        assert_eq!(
            calls[2].args,
            vec![Argument::Literal(json!(-3)), Argument::Literal(json!(2))]
        );
        assert_eq!(
            split("x | default: 1.5 | default: true | default: null")
                .unwrap()
                .unwrap()
                .1[0]
                .args,
            vec![Argument::Literal(json!(1.5))]
        );
        for unreadable in [
            "| upper",
            "x |",
            "x | Upper",
            "x | up per",
            "x | upper()",
            "x | replace: \"a, \"b\"",
            "x | default: name",
            "x | default: 1e9",
            "x | default: 1.",
            "x | default: .5",
            "x | default: 1.2.3",
            "x | default: --1",
            "x | default: \"it's \"quoted\"\"",
            "x | slice: 1, 2, 3, 4",
            "x | a | b | c | d | e | f | g | h | i",
            "x | a-b",
        ] {
            assert_eq!(split(unreadable), Some(Err(())), "{unreadable}");
        }
    }

    #[test]
    fn text_functions_work_on_characters_not_bytes() {
        assert_eq!(
            run(json!("  Olá Mundo "), "trim | upper"),
            Some(json!("OLÁ MUNDO"))
        );
        assert_eq!(
            run(json!("ÁGUA"), "lower | capitalize"),
            Some(json!("Água"))
        );
        assert_eq!(run(json!("ação"), "length"), Some(json!(4)));
        assert_eq!(
            run(json!("ação e reação"), "truncate: 4"),
            Some(json!("ação"))
        );
        assert_eq!(
            run(json!("ação e reação"), "slice: -6"),
            Some(json!("reação"))
        );
        assert_eq!(run(json!("ação"), "slice: 1, 2"), Some(json!("çã")));
        assert_eq!(run(json!("ação"), "slice: 9, 2"), Some(json!("")));
        assert_eq!(run(json!("ação"), "reverse"), Some(json!("oãça")));
        assert_eq!(
            run(json!("a-b-c"), "replace: \"-\", \" / \""),
            Some(json!("a / b / c"))
        );
        assert_eq!(
            run(json!("a,b,,c"), "split: \",\""),
            Some(json!(["a", "b", "", "c"]))
        );
        assert_eq!(
            run(json!("a b&c=d/é"), "url_encode"),
            Some(json!("a%20b%26c%3Dd%2F%C3%A9"))
        );
        assert_eq!(run(json!(42), "upper"), Some(json!("42")));
        assert_eq!(
            run(json!({"a": [1, "x"]}), "json"),
            Some(json!("{\"a\":[1,\"x\"]}"))
        );
        // What does not apply is refused, not guessed.
        for refused in [
            "upper: 1",
            "replace: \"\", \"x\"",
            "truncate: -1",
            "split: \"\"",
            "nothing",
        ] {
            assert_eq!(run(json!("text"), refused), None, "{refused}");
        }
        assert_eq!(run(json!(["a"]), "upper"), None);
        assert_eq!(run(Value::Null, "upper"), None);
    }

    #[test]
    fn a_missing_or_empty_value_takes_the_default() {
        assert_eq!(run(Value::Null, "default: \"n/a\""), Some(json!("n/a")));
        assert_eq!(run(json!(""), "default: 0"), Some(json!(0)));
        assert_eq!(run(json!("x"), "default: \"n/a\""), Some(json!("x")));
        assert_eq!(run(json!(0), "default: 5"), Some(json!(0)));
        assert_eq!(run(json!(false), "default: true"), Some(json!(false)));
        assert_eq!(
            run(Value::Null, "default: \"a b\" | upper"),
            Some(json!("A B"))
        );
        assert_eq!(run(Value::Null, "length"), Some(json!(0)));
    }

    #[test]
    fn list_functions_read_lists() {
        let orders = json!([{"sku": "a", "price": 5}, {"sku": "b", "price": 20.5}, {"sku": "c"}]);
        assert_eq!(run(orders.clone(), "length"), Some(json!(3)));
        assert_eq!(
            run(orders.clone(), "first | json"),
            Some(json!("{\"price\":5,\"sku\":\"a\"}"))
        );
        assert_eq!(
            run(orders.clone(), "pluck: \"sku\" | join: \"+\""),
            Some(json!("a+b+c"))
        );
        assert_eq!(
            run(orders.clone(), "pluck: \"sku\" | reverse | join"),
            Some(json!("c, b, a"))
        );
        assert_eq!(
            run(orders.clone(), "pluck: \"price\" | slice: 0, 2 | sum"),
            Some(json!(25.5))
        );
        assert_eq!(
            run(orders.clone(), "pluck: \"price\" | sum"),
            None,
            "a missing price is no number"
        );
        assert_eq!(run(orders.clone(), "last | keys"), Some(json!(["sku"])));
        assert_eq!(run(json!([3, 1, 2]), "max"), Some(json!(3)));
        assert_eq!(run(json!([3, 1.5, 2]), "min"), Some(json!(1.5)));
        assert_eq!(run(json!([]), "sum"), Some(json!(0)));
        assert_eq!(run(json!([]), "min"), None);
        assert_eq!(run(json!([]), "first"), Some(Value::Null));
        assert_eq!(
            run(json!([1, null, true, [2], {"a": 1}]), "join: \"|\""),
            Some(json!("1||true|[2]|{\"a\":1}"))
        );
        assert_eq!(run(json!("text"), "first"), None);
        assert_eq!(run(json!({"b": 1, "a": 2}), "length"), Some(json!(2)));
    }

    #[test]
    fn pluck_reads_one_safe_exact_field_name_from_input() {
        let rows = json!([
            {"sku": "a", "x.y": 4, "password": "ordinary"},
            {"sku": "b", "x": {"y": 8}, "password": "ordinary"},
            {"sku": "{{input.other}}"}
        ]);
        let (_, calls) = split("input.items | pluck: input.field").unwrap().unwrap();
        assert_eq!(
            apply_with(rows.clone(), &calls, |_| Some(json!("sku"))),
            Some(json!(["a", "b", "{{input.other}}"]))
        );
        assert_eq!(
            apply_with(rows.clone(), &calls, |_| Some(json!("x.y"))),
            Some(json!([4, null, null]))
        );
        for invalid in [
            Value::Null,
            json!(1),
            json!(["sku"]),
            json!(""),
            json!("x".repeat(257)),
            json!("sku\n"),
            json!("password"),
            json!("API_KEY"),
        ] {
            assert!(apply_with(rows.clone(), &calls, |_| Some(invalid.clone())).is_none());
        }
        assert!(apply_with(rows.clone(), &calls, |_| None).is_none());
        let (_, refused) = split("input.items | pluck: input.auth.password")
            .unwrap()
            .unwrap();
        assert!(apply_with(rows.clone(), &refused, |_| panic!("must not read")).is_none());
        let crowded = Value::Array(vec![json!({"sku": "a"}); MAX_ITEMS + 1]);
        assert!(apply_with(crowded, &calls, |_| panic!("must not read")).is_none());
        assert_eq!(
            run(rows, "pluck: 'sku'"),
            Some(json!(["a", "b", "{{input.other}}"]))
        );
    }

    #[test]
    fn numbers_stay_whole_when_they_can_and_never_overflow_silently() {
        assert_eq!(run(json!(7), "plus: 3"), Some(json!(10)));
        assert_eq!(run(json!(7), "minus: 10"), Some(json!(-3)));
        assert_eq!(run(json!(7), "times: 3"), Some(json!(21)));
        assert_eq!(run(json!(8), "divided_by: 2"), Some(json!(4)));
        assert_eq!(run(json!(7), "divided_by: 2"), Some(json!(3.5)));
        assert_eq!(run(json!(7), "modulo: 3"), Some(json!(1)));
        assert_eq!(run(json!(-7), "modulo: 3"), Some(json!(2)));
        assert_eq!(run(json!(19.99), "times: 3 | round: 2"), Some(json!(59.97)));
        assert_eq!(run(json!(2.5), "plus: 0.5"), Some(json!(3)));
        assert_eq!(run(json!(2.4), "round"), Some(json!(2)));
        assert_eq!(run(json!(2.4), "ceil"), Some(json!(3)));
        assert_eq!(run(json!(-2.4), "floor"), Some(json!(-3)));
        assert_eq!(run(json!(-2.4), "abs"), Some(json!(2.4)));
        assert_eq!(run(json!(-3), "abs"), Some(json!(3)));
        assert_eq!(
            run(json!(" 12.50 "), "trim | number | times: 2"),
            Some(json!(25))
        );
        assert_eq!(
            run(json!("12"), "plus: 1"),
            None,
            "a text is not added to; `number` reads it first"
        );
        assert_eq!(run(json!("1e9"), "number"), None);
        assert_eq!(run(json!("abc"), "number"), None);
        for refused in [
            "divided_by: 0",
            "modulo: 0",
            "plus",
            "plus: \"1\"",
            "round: 11",
            "round: -1",
            "modulo: 1.5",
        ] {
            assert_eq!(run(json!(7), refused), None, "{refused}");
        }
        assert_eq!(run(json!(i64::MAX), "plus: 1"), None);
        assert_eq!(run(json!(i64::MAX), "times: 2"), None);
        assert_eq!(run(json!(i64::MIN), "abs"), None);
        assert_eq!(run(json!(i64::MIN), "divided_by: -1"), None);
        assert_eq!(run(json!(i64::MIN), "divided_by: 1"), Some(json!(i64::MIN)));
        let (_, division) = split("input.a | divided_by: input.b").unwrap().unwrap();
        assert!(apply_with(json!(i64::MIN), &division, |_| Some(json!(-1))).is_none());
        assert_eq!(run(json!(1e308), "times: 10"), None);
    }

    #[test]
    fn dates_are_formatted_and_moved() {
        assert_eq!(
            run(json!("2026-03-09T14:05:00Z"), "date: \"dd/MM/yyyy HH:mm\""),
            Some(json!("09/03/2026 14:05"))
        );
        assert_eq!(
            run(json!(1_773_065_100), "date"),
            Some(json!("2026-03-09T14:05:00Z"))
        );
        assert_eq!(
            run(
                json!("2026-01-31T00:00:00Z"),
                "date_add: 1, \"month\" | date: \"yyyy-MM-dd\""
            ),
            Some(json!("2026-02-28"))
        );
        assert_eq!(
            run(
                json!("2026-03-09T14:05:00Z"),
                "date_add: -7, \"day\" | date: \"EEEE\""
            ),
            Some(json!("Monday"))
        );
        assert_eq!(run(json!("next tuesday"), "date"), None);
        assert_eq!(run(json!("2026-03-09"), "date: \"\""), None);
        assert_eq!(run(json!("2026-03-09"), "date_add: 1, \"fortnight\""), None);
        assert_eq!(run(json!("2026-03-09"), "date_add: 1.5, \"day\""), None);
    }

    #[test]
    fn date_arguments_read_exact_bounded_input_fields() {
        let (_, calls) = split(
            "input.stamp | date_add: input.amount, input.unit, input.zone | date: input.format",
        )
        .unwrap()
        .unwrap();
        let lookup = |path: &str| match path {
            "amount" => Some(json!(1)),
            "unit" => Some(json!("day")),
            "zone" => Some(json!("-03:00")),
            "format" => Some(json!("yyyy-MM-dd HH:mm ZZ")),
            _ => None,
        };
        let stamp = json!("2026-03-09T14:05:00Z");
        assert_eq!(
            apply_with(stamp.clone(), &calls, lookup),
            Some(json!("2026-03-10 11:05 -03:00"))
        );
        for invalid in [json!("1"), json!(1.0), json!(true), Value::Null] {
            assert!(
                apply_with(stamp.clone(), &calls, |path| {
                    if path == "amount" {
                        Some(invalid.clone())
                    } else {
                        lookup(path)
                    }
                })
                .is_none()
            );
        }
        let (_, zone_calls) = split("input.stamp | date_in: input.zone").unwrap().unwrap();
        assert_eq!(
            apply_with(stamp.clone(), &zone_calls, lookup),
            Some(json!("2026-03-09T11:05:00-03:00"))
        );
        for invalid in [
            json!(1),
            json!(["-03:00"]),
            json!("Nowhere/Missing"),
            json!("x".repeat(65)),
        ] {
            assert!(apply_with(stamp.clone(), &zone_calls, |_| Some(invalid.clone())).is_none());
        }
        let (_, refused) = split("input.stamp | date: input.auth.password")
            .unwrap()
            .unwrap();
        assert!(apply_with(stamp.clone(), &refused, |_| panic!("must not read")).is_none());
        let (_, format) = split("input.stamp | date: input.format").unwrap().unwrap();
        assert!(apply_with(stamp.clone(), &format, |_| None).is_none());
        assert!(apply_with(stamp.clone(), &format, |_| Some(json!(""))).is_none());
        assert!(apply_with(stamp.clone(), &format, |_| Some(json!("x".repeat(65)))).is_none());
        assert_eq!(
            apply_with(stamp, &format, |_| Some(json!("'{{input.other}}'"))),
            Some(json!("{{input.other}}"))
        );
    }

    #[test]
    fn work_and_output_are_bounded_and_keys_are_not_rewritten() {
        let long = "a".repeat(MAX_TEXT);
        assert_eq!(run(json!(long), "replace: \"a\", \"bb\""), None);
        assert!(run(json!(long), "upper").is_some());
        assert_eq!(run(json!("ß".repeat(MAX_TEXT / 2 + 1)), "upper"), None);
        assert_eq!(run(json!(",".repeat(MAX_ITEMS)), "split: \",\""), None);
        assert_eq!(run(json!(vec!["a".repeat(100); 200]), "join"), None);
        let key = format!("sk-{}", "aB3d".repeat(8));
        for functions in [
            "slice: 3",
            "upper",
            "replace: \"sk-\", \"\"",
            "length",
            "default: 1",
        ] {
            assert_eq!(run(json!(key), functions), None, "{functions}");
            assert_eq!(run(json!({"nested": [key.clone()]}), "json"), None);
        }
        // The catalog names exactly the functions that exist.
        for item in &CATALOG {
            let (_, calls) = split(&format!("x | {}", item.usage)).unwrap().unwrap();
            assert_eq!(calls[0].name, item.name);
            let known = [
                json!("2026-03-09"),
                json!(7.5),
                json!(7),
                json!(true),
                json!(["a", "b"]),
                json!([1, 2]),
                json!({"a": 1}),
                json!("text"),
            ]
            .into_iter()
            .any(|value| apply(value, &calls).is_some());
            assert!(known, "{} applies to nothing", item.name);
        }
        let mut names: Vec<&str> = CATALOG.iter().map(|item| item.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), CATALOG.len());
    }

    #[test]
    fn dates_are_read_on_the_clock_of_a_zone() {
        let at = json!("2026-03-09T14:05:00Z");
        assert_eq!(
            run(at.clone(), "date_in: \"-03:00\""),
            Some(json!("2026-03-09T11:05:00-03:00"))
        );
        // What follows keeps that clock.
        assert_eq!(
            run(
                at.clone(),
                "date_in: \"America/Sao_Paulo\" | date: \"dd/MM HH:mm ZZ\""
            ),
            Some(json!("09/03 11:05 -03:00"))
        );
        // The day in a zone is not always the day in UTC.
        assert_eq!(
            run(
                json!("2026-03-09T01:30:00Z"),
                "date_in: \"America/Sao_Paulo\" | date: \"yyyy-MM-dd\""
            ),
            Some(json!("2026-03-08"))
        );
        // New York moves its clock on 8 March 2026: a day later is the same
        // time of day there, 23 hours on; 24 hours later is an hour further.
        let before = json!("2026-03-07T15:00:00Z");
        assert_eq!(
            run(before.clone(), "date_add: 1, \"day\", \"America/New_York\""),
            Some(json!("2026-03-08T10:00:00-04:00"))
        );
        assert_eq!(
            run(
                before.clone(),
                "date_add: 24, \"hour\", \"America/New_York\""
            ),
            Some(json!("2026-03-08T11:00:00-04:00"))
        );
        assert_eq!(
            run(before.clone(), "date_add: 1, \"day\""),
            Some(json!("2026-03-08T15:00:00Z"))
        );
        for refused in [
            "date_in: \"Nowhere/Missing\"",
            "date_in: \"\"",
            "date_in",
            "date_in: 3",
            "date_add: 1, \"day\", \"Nowhere/Missing\"",
            "date_add: 1, \"day\", 3",
        ] {
            assert_eq!(run(before.clone(), refused), None, "{refused}");
        }
        assert_eq!(run(json!("not a date"), "date_in: \"-03:00\""), None);
    }
}
