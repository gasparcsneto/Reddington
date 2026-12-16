//! Pure, typed transformations over immutable workflow input.

use crate::model::{Error, MAX_PAYLOAD_BYTES, Payload, Result, validate_payload};
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

pub const IR_VERSION: u32 = 8;
const MAX_FIELDS: usize = 32;
const MAX_NODES: usize = 128;
const MAX_DEPTH: usize = 16;
const MAX_WORK: usize = 256;
const MAX_EXACT: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionFailure {
    Missing,
    Type,
    Range,
    Budget,
    PayloadTooLarge,
}

impl ExpressionFailure {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "expression_missing",
            Self::Type => "expression_type",
            Self::Range => "expression_range",
            Self::Budget => "expression_budget",
            Self::PayloadTooLarge => "payload_too_large",
        }
    }
}

type Evaluation<T> = std::result::Result<T, ExpressionFailure>;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged, deny_unknown_fields)]
enum Segment {
    Key { key: String },
    Index { index: u16 },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Expression {
    Literal {
        value: Value,
    },
    Input {
        path: Vec<Segment>,
    },
    Default {
        value: Box<Expression>,
        fallback: Box<Expression>,
    },
    Add {
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Concat {
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Equal {
        left: Box<Expression>,
        right: Box<Expression>,
    },
    If {
        test: Box<Expression>,
        then: Box<Expression>,
        otherwise: Box<Expression>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Assignments(BTreeMap<String, Expression>);

impl<'de> Deserialize<'de> for Assignments {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct AssignmentMap;

        impl<'de> Visitor<'de> for AssignmentMap {
            type Value = Assignments;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("distinct expression assignment fields")
            }

            fn visit_map<A: MapAccess<'de>>(
                self,
                mut fields: A,
            ) -> std::result::Result<Assignments, A::Error> {
                let mut values = BTreeMap::new();
                while let Some((key, expression)) = fields.next_entry()? {
                    if values.insert(key, expression).is_some() {
                        return Err(serde::de::Error::custom("duplicate expression assignment"));
                    }
                    if values.len() > MAX_FIELDS {
                        return Err(serde::de::Error::custom("too many expression assignments"));
                    }
                }
                Ok(Assignments(values))
            }
        }
        deserializer.deserialize_map(AssignmentMap)
    }
}

fn fit(value: &impl Serialize) -> Evaluation<()> {
    let encoded = serde_json::to_vec(value).map_err(|_| ExpressionFailure::Type)?;
    if encoded.len() > MAX_PAYLOAD_BYTES {
        return Err(ExpressionFailure::PayloadTooLarge);
    }
    Ok(())
}

impl Assignments {
    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_FIELDS).contains(&self.0.len())
            || self.0.keys().any(|key| key.is_empty() || key.len() > 64)
        {
            return Err(Error::Invalid("invalid transform assignment fields".into()));
        }
        fit(self).map_err(|error| Error::Invalid(error.code().into()))?;
        let mut count = 0;
        for expression in self.0.values() {
            expression.validate(1, &mut count)?;
        }
        Ok(())
    }

    /// Evaluate all assignments against the same input before merging any result.
    pub fn evaluate(&self, mut input: Payload) -> Evaluation<Payload> {
        validate_payload(&input).map_err(|_| ExpressionFailure::PayloadTooLarge)?;
        let mut evaluator = Evaluator {
            input: &input,
            work: MAX_WORK,
        };
        let mut computed = Payload::new();
        for (field, expression) in &self.0 {
            let value = present(evaluator.evaluate(expression)?)?;
            fit(&value)?;
            computed.insert(field.clone(), value);
        }
        input.extend(computed);
        validate_payload(&input).map_err(|_| ExpressionFailure::PayloadTooLarge)?;
        Ok(input)
    }
}

impl Expression {
    fn validate(&self, depth: usize, count: &mut usize) -> Result<()> {
        *count += 1;
        if depth > MAX_DEPTH || *count > MAX_NODES {
            return Err(Error::Invalid("expression syntax limit reached".into()));
        }
        let parts: &[&Expression] = match self {
            Self::Literal { .. } => &[],
            Self::Input { path } => {
                if !(1..=16).contains(&path.len())
                    || path
                        .iter()
                        .any(|item| matches!(item, Segment::Key { key } if key.len() > 64))
                {
                    return Err(Error::Invalid("invalid expression input path".into()));
                }
                &[]
            }
            Self::Default { value, fallback } => &[value, fallback],
            Self::Add { left, right }
            | Self::Concat { left, right }
            | Self::Equal { left, right } => &[left, right],
            Self::If {
                test,
                then,
                otherwise,
            } => &[test, then, otherwise],
        };
        for part in parts {
            part.validate(depth + 1, count)?;
        }
        Ok(())
    }
}

fn present(value: Option<Value>) -> Evaluation<Value> {
    value.ok_or(ExpressionFailure::Missing)
}

fn exact_integer(value: &Value) -> Evaluation<i64> {
    let number = value
        .as_number()
        .filter(|number| !number.is_f64())
        .ok_or(ExpressionFailure::Type)?;
    number
        .as_i64()
        .filter(|integer| integer.unsigned_abs() <= MAX_EXACT)
        .ok_or(ExpressionFailure::Range)
}

struct Evaluator<'a> {
    input: &'a Payload,
    work: usize,
}

impl Evaluator<'_> {
    fn spend(&mut self) -> Evaluation<()> {
        self.work = self.work.checked_sub(1).ok_or(ExpressionFailure::Budget)?;
        Ok(())
    }

    fn lookup(&mut self, path: &[Segment]) -> Evaluation<Option<Value>> {
        let Some((Segment::Key { key }, tail)) = path.split_first() else {
            return Err(ExpressionFailure::Type);
        };
        self.spend()?;
        let mut current = self.input.get(key);
        for segment in tail {
            let Some(value) = current else {
                return Ok(None);
            };
            self.spend()?;
            current = match (segment, value) {
                (Segment::Key { key }, Value::Object(fields)) => fields.get(key),
                (Segment::Index { index }, Value::Array(items)) => items.get(usize::from(*index)),
                _ => return Err(ExpressionFailure::Type),
            };
        }
        Ok(current.cloned())
    }

    fn operands(&mut self, left: &Expression, right: &Expression) -> Evaluation<(Value, Value)> {
        Ok((
            present(self.evaluate(left)?)?,
            present(self.evaluate(right)?)?,
        ))
    }

    fn evaluate(&mut self, expression: &Expression) -> Evaluation<Option<Value>> {
        self.spend()?;
        match expression {
            Expression::Literal { value } => Ok(Some(value.clone())),
            Expression::Input { path } => self.lookup(path),
            Expression::Default { value, fallback } => match self.evaluate(value)? {
                Some(value) => Ok(Some(value)),
                None => self.evaluate(fallback),
            },
            Expression::If {
                test,
                then,
                otherwise,
            } => match present(self.evaluate(test)?)? {
                Value::Bool(true) => self.evaluate(then),
                Value::Bool(false) => self.evaluate(otherwise),
                _ => Err(ExpressionFailure::Type),
            },
            Expression::Add { left, right } => {
                let (left, right) = self.operands(left, right)?;
                let value = exact_integer(&left)? + exact_integer(&right)?;
                if value.unsigned_abs() > MAX_EXACT {
                    return Err(ExpressionFailure::Range);
                }
                Ok(Some(Value::from(value)))
            }
            Expression::Concat { left, right } => {
                let (Value::String(mut left), Value::String(right)) = self.operands(left, right)?
                else {
                    return Err(ExpressionFailure::Type);
                };
                if left.len() + right.len() > MAX_PAYLOAD_BYTES {
                    return Err(ExpressionFailure::PayloadTooLarge);
                }
                left.push_str(&right);
                let value = Value::String(left);
                fit(&value)?;
                Ok(Some(value))
            }
            Expression::Equal { left, right } => {
                let (left, right) = self.operands(left, right)?;
                if left.is_object() || left.is_array() || right.is_object() || right.is_array() {
                    return Err(ExpressionFailure::Type);
                }
                Ok(Some(Value::Bool(left == right)))
            }
        }
    }
}
