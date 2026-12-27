//! Typed, pure routing and the durable effects of selecting one branch.
use crate::model::{Error, Payload, Result, Workflow};
use crate::sqlite::{decode, revision};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) const SCHEMA_VERSION: i64 = 22;
pub(crate) const SCHEMA: &str = "
ALTER TABLE steps ADD COLUMN chosen_port TEXT CHECK(chosen_port IN ('true','false'));
ALTER TABLE steps ADD COLUMN skipped_by TEXT;
ALTER TABLE events ADD COLUMN branch TEXT CHECK(branch IN ('true','false'));
ALTER TABLE events ADD COLUMN decision TEXT;
PRAGMA user_version=22;
";

const MAX_EXACT_INTEGER: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Port {
    Main,
    True,
    False,
    Branch(String),
}

impl Serialize for Port {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for Port {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

impl Port {
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::Main => "main",
            Self::True => "true",
            Self::False => "false",
            Self::Branch(name) => name.as_str(),
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self> {
        match value {
            "main" => Ok(Self::Main),
            "true" => Ok(Self::True),
            "false" => Ok(Self::False),
            other if crate::model::valid_id(other) => Ok(Self::Branch(other.to_owned())),
            _ => Err(Error::Invalid("invalid workflow port".into())),
        }
    }

    pub(crate) fn from_checkpoint(port: Option<String>) -> Result<Option<Self>> {
        match port.as_deref() {
            None => Ok(None),
            Some("true") => Ok(Some(Self::True)),
            Some("false") => Ok(Some(Self::False)),
            Some(other) if crate::model::valid_id(other) => {
                Ok(Some(Self::Branch(other.to_owned())))
            }
            _ => Err(Error::Storage("invalid condition checkpoint port".into())),
        }
    }
}

/// The schema that holds the comparisons past the first four, and several
/// tests on one condition.
pub const TESTS_VERSION: u32 = 32;
pub const MAX_TESTS: usize = 16;
const MAX_TEXT: usize = 256;

/// What a condition asks of the payload. `exists`, `eq`, `gt` and `lt` are as
/// old as the node; the rest need `TESTS_VERSION`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    Exists {
        path: Vec<String>,
    },
    Eq {
        path: Vec<String>,
        value: Value,
    },
    Gt {
        path: Vec<String>,
        value: i64,
    },
    Lt {
        path: Vec<String>,
        value: i64,
    },
    /// The field is not there at all.
    Missing {
        path: Vec<String>,
    },
    Ne {
        path: Vec<String>,
        value: Value,
    },
    Gte {
        path: Vec<String>,
        value: i64,
    },
    Lte {
        path: Vec<String>,
        value: i64,
    },
    /// A text holds a text, a list holds an item, an object has a key.
    Contains {
        path: Vec<String>,
        value: Value,
    },
    NotContains {
        path: Vec<String>,
        value: Value,
    },
    StartsWith {
        path: Vec<String>,
        value: String,
    },
    EndsWith {
        path: Vec<String>,
        value: String,
    },
    /// A text against a pattern where `*` is any run and `?` any one character.
    Matches {
        path: Vec<String>,
        value: String,
    },
    /// Not there, null, or a text, list or object with nothing in it.
    Empty {
        path: Vec<String>,
    },
    NotEmpty {
        path: Vec<String>,
    },
    /// Every test holds.
    All {
        tests: Vec<Predicate>,
    },
    /// At least one test holds.
    Any {
        tests: Vec<Predicate>,
    },
}

fn exact_integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .filter(|value| value.unsigned_abs() <= MAX_EXACT_INTEGER)
}

/// What `eq` and its like compare with: null, a boolean, a short text or an
/// exact integer.
fn comparable(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) => true,
        Value::String(text) => text.len() <= MAX_TEXT,
        Value::Number(_) => exact_integer(value).is_some(),
        _ => false,
    }
}

impl Predicate {
    /// The schema a workflow needs to hold this.
    pub fn min_schema(&self) -> u32 {
        match self {
            Self::Exists { .. } | Self::Eq { .. } | Self::Gt { .. } | Self::Lt { .. } => 3,
            _ => TESTS_VERSION,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        match self {
            Self::All { tests } | Self::Any { tests } => {
                if tests.is_empty() || tests.len() > MAX_TESTS {
                    return Err(Error::Invalid(format!(
                        "a condition takes 1 to {MAX_TESTS} tests"
                    )));
                }
                for test in tests {
                    if matches!(test, Self::All { .. } | Self::Any { .. }) {
                        return Err(Error::Invalid(
                            "a test of a condition is one comparison, not a group of tests".into(),
                        ));
                    }
                    test.validate()?;
                }
                Ok(())
            }
            one => one.validate_one(),
        }
    }

    fn validate_one(&self) -> Result<()> {
        let (path, valid) = match self {
            Self::Exists { path }
            | Self::Missing { path }
            | Self::Empty { path }
            | Self::NotEmpty { path } => (path, true),
            Self::Eq { path, value }
            | Self::Ne { path, value }
            | Self::Contains { path, value }
            | Self::NotContains { path, value } => (path, comparable(value)),
            Self::Gt { path, value }
            | Self::Lt { path, value }
            | Self::Gte { path, value }
            | Self::Lte { path, value } => (path, value.unsigned_abs() <= MAX_EXACT_INTEGER),
            Self::StartsWith { path, value }
            | Self::EndsWith { path, value }
            | Self::Matches { path, value } => (path, !value.is_empty() && value.len() <= MAX_TEXT),
            Self::All { .. } | Self::Any { .. } => return self.validate(),
        };
        if !crate::model::valid_payload_path(path) {
            return Err(Error::Invalid("invalid condition path".into()));
        }
        if !valid {
            return Err(Error::Invalid("invalid condition literal".into()));
        }
        Ok(())
    }

    /// Whether the payload passes. A comparison with a field that is not
    /// there fails, and so its opposite (`ne`, `not_contains`, `missing`,
    /// `empty`) passes.
    pub fn holds(&self, input: &Payload) -> bool {
        let at = |path: &[String]| crate::model::payload_at_path(input, path);
        let whole = |path: &[String]| at(path).and_then(exact_integer);
        let text = |path: &[String]| at(path).and_then(Value::as_str);
        match self {
            Self::Exists { path } => at(path).is_some(),
            Self::Missing { path } => at(path).is_none(),
            Self::Eq { path, value } => at(path) == Some(value),
            Self::Ne { path, value } => at(path) != Some(value),
            Self::Gt { path, value } => whole(path).is_some_and(|found| found > *value),
            Self::Lt { path, value } => whole(path).is_some_and(|found| found < *value),
            Self::Gte { path, value } => whole(path).is_some_and(|found| found >= *value),
            Self::Lte { path, value } => whole(path).is_some_and(|found| found <= *value),
            Self::Contains { path, value } => contains(at(path), value),
            Self::NotContains { path, value } => !contains(at(path), value),
            Self::StartsWith { path, value } => {
                text(path).is_some_and(|found| found.starts_with(value.as_str()))
            }
            Self::EndsWith { path, value } => {
                text(path).is_some_and(|found| found.ends_with(value.as_str()))
            }
            Self::Matches { path, value } => {
                text(path).is_some_and(|found| crate::workflow_switch::glob_matches(value, found))
            }
            Self::Empty { path } => empty(at(path)),
            Self::NotEmpty { path } => !empty(at(path)),
            Self::All { tests } => tests.iter().all(|test| test.holds(input)),
            Self::Any { tests } => tests.iter().any(|test| test.holds(input)),
        }
    }

    fn select(&self, input: &Payload) -> Port {
        if self.holds(input) {
            Port::True
        } else {
            Port::False
        }
    }
}

fn contains(found: Option<&Value>, wanted: &Value) -> bool {
    match (found, wanted) {
        (Some(Value::String(text)), Value::String(part)) => text.contains(part.as_str()),
        (Some(Value::Array(items)), item) => items.contains(item),
        (Some(Value::Object(map)), Value::String(key)) => map.contains_key(key),
        _ => false,
    }
}

fn empty(found: Option<&Value>) -> bool {
    match found {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.is_empty(),
        Some(Value::Array(items)) => items.is_empty(),
        Some(Value::Object(map)) => map.is_empty(),
        Some(_) => false,
    }
}

pub(crate) struct Decision {
    workflow: Workflow,
    pub(crate) port: Port,
    pub(crate) input: Payload,
}

impl Decision {
    /// Re-read the pinned predicate and predecessor output under the fenced write transaction.
    pub(crate) fn for_step(tx: &Connection, run: i64, node: &str) -> Result<Option<Self>> {
        let pinned: Option<(String, i64)> = tx
            .query_row(
                "SELECT r.workflow_id,r.revision FROM runs r JOIN revisions v
             ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1 AND v.ir_version>=3",
                [run],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((workflow_id, publication)) = pinned else {
            return Ok(None);
        };
        let workflow = revision(tx, &workflow_id, Some(publication))?.workflow;
        let step = workflow
            .node(node)
            .ok_or_else(|| Error::Storage("node absent from pinned workflow".into()))?;
        let Some(predicate) = &step.predicate else {
            return Ok(None);
        };
        let input: String = tx.query_row(
            "SELECT parent.output FROM steps step JOIN steps parent
             ON parent.run_id=step.run_id AND parent.node_id=step.parent_id
             WHERE step.run_id=?1 AND step.node_id=?2 AND parent.state='succeeded'",
            params![run, node],
            |row| row.get(0),
        )?;
        let input = decode(&input)?;
        let port = predicate.select(&input);
        Ok(Some(Self {
            workflow,
            port,
            input,
        }))
    }

    pub(crate) fn record_selection(
        &self,
        tx: &Connection,
        run: i64,
        node: &str,
        now: i64,
    ) -> Result<()> {
        tx.execute(
            "UPDATE steps SET chosen_port=?3 WHERE run_id=?1 AND node_id=?2",
            params![run, node, self.port.as_str()],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,branch) VALUES (?1,?2,'step.branch_selected',?3,?4)",
            params![run,node,now,self.port.as_str()],
        )?;
        Ok(())
    }

    pub(crate) fn record(self, tx: &Connection, run: i64, node: &str, now: i64) -> Result<()> {
        self.record_selection(tx, run, node, now)?;
        let mut to_skip = Vec::new();
        for edge in self.workflow.edges.iter().filter(|edge| edge.from == node) {
            if edge.from_port.as_ref() == Some(&self.port) {
                tx.execute(
                    "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting'",
                    params![run,edge.to,now],
                )?;
            } else {
                to_skip.push(edge.to.as_str());
            }
        }
        let mut skipped = BTreeSet::new();
        while let Some(child) = to_skip.pop() {
            skipped.insert(child);
            to_skip.extend(
                self.workflow
                    .edges
                    .iter()
                    .filter(|edge| edge.from == child)
                    .map(|edge| edge.to.as_str()),
            );
        }
        for child in skipped {
            let changed = tx.execute(
                "UPDATE steps SET state='skipped',skipped_by=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting' AND attempt=0",
                params![run,child,node],
            )?;
            if changed != 1 {
                return Err(Error::Storage("unexpected inactive branch state".into()));
            }
            tx.execute(
                "INSERT INTO events(run_id,node_id,kind,time_ms,decision) VALUES (?1,?2,'step.skipped',?3,?4)",
                params![run,child,now,node],
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn predicate(source: Value) -> Predicate {
        serde_json::from_value(source).unwrap()
    }

    fn holds(source: Value, input: &Value) -> bool {
        let predicate = predicate(source);
        predicate.validate().unwrap();
        predicate.holds(&serde_json::from_value(input.clone()).unwrap())
    }

    #[test]
    fn the_first_four_comparisons_read_as_they_always_did() {
        let input = json!({"order": {"total": 120, "state": "paid", "gift": false}});
        for (source, expected) in [
            (json!({"op": "exists", "path": ["order", "total"]}), true),
            (json!({"op": "exists", "path": ["order", "missing"]}), false),
            (
                json!({"op": "eq", "path": ["order", "state"], "value": "paid"}),
                true,
            ),
            (
                json!({"op": "eq", "path": ["order", "gift"], "value": true}),
                false,
            ),
            (
                json!({"op": "gt", "path": ["order", "total"], "value": 100}),
                true,
            ),
            (
                json!({"op": "gt", "path": ["order", "total"], "value": 120}),
                false,
            ),
            (
                json!({"op": "lt", "path": ["order", "total"], "value": 121}),
                true,
            ),
            (
                json!({"op": "gt", "path": ["order", "state"], "value": 1}),
                false,
            ),
        ] {
            assert_eq!(predicate(source.clone()).min_schema(), 3, "{source}");
            assert_eq!(holds(source.clone(), &input), expected, "{source}");
        }
    }

    #[test]
    fn the_later_comparisons() {
        let input = json!({"name": "Ana Lima", "tags": ["vip", 7], "meta": {"lang": "pt"},
            "total": 120, "note": "", "none": null, "empty": [], "flag": false});
        for (source, expected) in [
            (json!({"op": "missing", "path": ["absent"]}), true),
            (json!({"op": "missing", "path": ["none"]}), false),
            (json!({"op": "ne", "path": ["name"], "value": "Bo"}), true),
            (
                json!({"op": "ne", "path": ["name"], "value": "Ana Lima"}),
                false,
            ),
            // What is not there is not equal to anything.
            (json!({"op": "ne", "path": ["absent"], "value": "Bo"}), true),
            (json!({"op": "gte", "path": ["total"], "value": 120}), true),
            (json!({"op": "gte", "path": ["total"], "value": 121}), false),
            (json!({"op": "lte", "path": ["total"], "value": 120}), true),
            (json!({"op": "lte", "path": ["total"], "value": 119}), false),
            (json!({"op": "lte", "path": ["absent"], "value": 1}), false),
            (
                json!({"op": "contains", "path": ["name"], "value": "Lima"}),
                true,
            ),
            (
                json!({"op": "contains", "path": ["name"], "value": "lima"}),
                false,
            ),
            (
                json!({"op": "contains", "path": ["tags"], "value": 7}),
                true,
            ),
            (
                json!({"op": "contains", "path": ["tags"], "value": "7"}),
                false,
            ),
            (
                json!({"op": "contains", "path": ["meta"], "value": "lang"}),
                true,
            ),
            (
                json!({"op": "contains", "path": ["total"], "value": "1"}),
                false,
            ),
            (
                json!({"op": "not_contains", "path": ["name"], "value": "Bo"}),
                true,
            ),
            (
                json!({"op": "not_contains", "path": ["tags"], "value": "vip"}),
                false,
            ),
            (
                json!({"op": "not_contains", "path": ["absent"], "value": "x"}),
                true,
            ),
            (
                json!({"op": "starts_with", "path": ["name"], "value": "Ana"}),
                true,
            ),
            (
                json!({"op": "starts_with", "path": ["name"], "value": "Lima"}),
                false,
            ),
            (
                json!({"op": "starts_with", "path": ["total"], "value": "1"}),
                false,
            ),
            (
                json!({"op": "ends_with", "path": ["name"], "value": "Lima"}),
                true,
            ),
            (
                json!({"op": "ends_with", "path": ["absent"], "value": "Lima"}),
                false,
            ),
            (
                json!({"op": "matches", "path": ["name"], "value": "A?a *"}),
                true,
            ),
            (
                json!({"op": "matches", "path": ["name"], "value": "A?a"}),
                false,
            ),
            (json!({"op": "empty", "path": ["note"]}), true),
            (json!({"op": "empty", "path": ["none"]}), true),
            (json!({"op": "empty", "path": ["empty"]}), true),
            (json!({"op": "empty", "path": ["absent"]}), true),
            // False and zero are values, not emptiness.
            (json!({"op": "empty", "path": ["flag"]}), false),
            (json!({"op": "empty", "path": ["name"]}), false),
            (json!({"op": "not_empty", "path": ["tags"]}), true),
            (json!({"op": "not_empty", "path": ["meta"]}), true),
            (json!({"op": "not_empty", "path": ["note"]}), false),
        ] {
            assert_eq!(
                predicate(source.clone()).min_schema(),
                TESTS_VERSION,
                "{source}"
            );
            assert_eq!(holds(source.clone(), &input), expected, "{source}");
        }
    }

    #[test]
    fn several_tests_on_one_condition() {
        let paid = json!({"op": "eq", "path": ["state"], "value": "paid"});
        let large = json!({"op": "gte", "path": ["total"], "value": 100});
        let vip = json!({"op": "contains", "path": ["tags"], "value": "vip"});
        let all = json!({"op": "all", "tests": [paid, large, vip]});
        let any = json!({"op": "any", "tests": [paid, large, vip]});
        assert_eq!(predicate(all.clone()).min_schema(), TESTS_VERSION);
        for (input, every, one) in [
            (
                json!({"state": "paid", "total": 100, "tags": ["vip"]}),
                true,
                true,
            ),
            (
                json!({"state": "paid", "total": 99, "tags": ["vip"]}),
                false,
                true,
            ),
            (
                json!({"state": "open", "total": 5, "tags": []}),
                false,
                false,
            ),
            (json!({}), false, false),
        ] {
            assert_eq!(holds(all.clone(), &input), every, "{input}");
            assert_eq!(holds(any.clone(), &input), one, "{input}");
        }
        // One test in a group reads as that test alone.
        assert!(holds(
            json!({"op": "all", "tests": [paid]}),
            &json!({"state": "paid"})
        ));
        assert!(!holds(
            json!({"op": "any", "tests": [paid]}),
            &json!({"state": "open"})
        ));
    }

    #[test]
    fn what_a_condition_refuses() {
        let test = json!({"op": "exists", "path": ["a"]});
        let refused = |source: Value| match serde_json::from_value::<Predicate>(source.clone()) {
            Ok(predicate) => predicate.validate().is_err(),
            Err(_) => true,
        };
        for source in [
            json!({"op": "all", "tests": []}),
            json!({"op": "any", "tests": vec![test.clone(); MAX_TESTS + 1]}),
            // A group holds comparisons, not groups.
            json!({"op": "all", "tests": [{"op": "any", "tests": [test]}]}),
            json!({"op": "all", "tests": [{"op": "eq", "path": [], "value": 1}]}),
            json!({"op": "all", "tests": [test], "path": ["a"]}),
            json!({"op": "starts_with", "path": ["a"], "value": ""}),
            json!({"op": "starts_with", "path": ["a"], "value": 5}),
            json!({"op": "matches", "path": ["a"], "value": "x".repeat(MAX_TEXT + 1)}),
            json!({"op": "contains", "path": ["a"], "value": [1]}),
            json!({"op": "contains", "path": ["a"], "value": 1.5}),
            json!({"op": "ne", "path": ["a"], "value": {"b": 1}}),
            json!({"op": "gte", "path": ["a"], "value": "5"}),
            json!({"op": "lte", "path": ["a"], "value": 9_007_199_254_740_992_i64}),
            json!({"op": "empty", "path": ["a"], "value": 1}),
            json!({"op": "missing", "path": []}),
            json!({"op": "between", "path": ["a"], "value": 1}),
        ] {
            assert!(refused(source.clone()), "{source}");
        }
        assert!(!refused(
            json!({"op": "any", "tests": vec![test; MAX_TESTS]})
        ));
    }
}
