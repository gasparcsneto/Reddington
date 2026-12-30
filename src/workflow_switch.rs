//! Schema-11 multi-branch switch routing.
use crate::model::{
    Error, Node, NodeKind, Payload, Result, Workflow, payload_at_path, valid_id, valid_payload_path,
};
use crate::sqlite::decode;
use crate::workflow_conditions::Port;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

pub const IR_VERSION: u32 = 11;
pub const MAX_RULES: usize = 16;
const MAX_EXACT_INTEGER: u64 = (1 << 53) - 1;
const MAX_TEXT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchOp {
    Equals,
    Contains,
    Matches,
    Exists,
    Gt,
    Lt,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchRule {
    pub branch: String,
    pub path: Vec<String>,
    pub op: SwitchOp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchBinding {
    pub rules: Vec<SwitchRule>,
    #[serde(default = "default_branch")]
    pub default_branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_routing: Option<ItemSwitchRouting>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSwitchRouting {
    FirstOutput,
    DiscardUnmatched,
}

fn default_branch() -> String {
    "default".into()
}

fn exact_integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .filter(|value| value.unsigned_abs() <= MAX_EXACT_INTEGER)
}

/// `*` stands for any run of characters and `?` for one. The work is bounded
/// by pattern length times text length, whatever the pattern.
pub(crate) fn glob_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut p, mut t) = (0, 0);
    // The last `*` seen, and how much of the text it has taken so far.
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p, t));
            p += 1;
        } else if pattern
            .get(p)
            .is_some_and(|wanted| *wanted == '?' || *wanted == text[t])
        {
            p += 1;
            t += 1;
        } else if let Some((at, taken)) = star {
            p = at + 1;
            t = taken + 1;
            star = Some((at, taken + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|rest| *rest == '*')
}

impl SwitchRule {
    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.branch) || self.branch == "default" {
            return Err(Error::Invalid(
                "switch rule branch must be a valid id other than default".into(),
            ));
        }
        if !valid_payload_path(&self.path) {
            return Err(Error::Invalid("invalid switch rule path".into()));
        }
        match self.op {
            SwitchOp::Exists => {
                if self.value.is_some() {
                    return Err(Error::Invalid(
                        "exists rules cannot include a comparison value".into(),
                    ));
                }
            }
            SwitchOp::Equals | SwitchOp::Contains | SwitchOp::Matches => {
                let Some(value) = &self.value else {
                    return Err(Error::Invalid(
                        "switch rule requires a comparison value".into(),
                    ));
                };
                match value {
                    Value::Null | Value::Bool(_) => {}
                    Value::String(text) if text.len() <= MAX_TEXT => {}
                    Value::Number(_) if exact_integer(value).is_some() => {}
                    _ => {
                        return Err(Error::Invalid("invalid switch comparison value".into()));
                    }
                }
            }
            SwitchOp::Gt | SwitchOp::Lt => {
                if self.value.as_ref().and_then(exact_integer).is_none() {
                    return Err(Error::Invalid(
                        "gt and lt rules require an exact integer".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn matches(&self, input: &Payload) -> bool {
        let found = payload_at_path(input, &self.path);
        match self.op {
            SwitchOp::Exists => found.is_some(),
            SwitchOp::Equals => found.is_some_and(|value| Some(value) == self.value.as_ref()),
            SwitchOp::Contains => match (found, self.value.as_ref()) {
                (Some(Value::String(text)), Some(Value::String(needle))) => text.contains(needle),
                (Some(Value::Array(items)), Some(needle)) => {
                    items.iter().any(|item| item == needle)
                }
                (Some(Value::Object(map)), Some(Value::String(key))) => map.contains_key(key),
                _ => false,
            },
            SwitchOp::Matches => match (found, self.value.as_ref()) {
                (Some(Value::String(text)), Some(Value::String(pattern))) => {
                    glob_matches(pattern, text)
                }
                _ => false,
            },
            SwitchOp::Gt => match (
                found.and_then(exact_integer),
                self.value.as_ref().and_then(exact_integer),
            ) {
                (Some(left), Some(right)) => left > right,
                _ => false,
            },
            SwitchOp::Lt => match (
                found.and_then(exact_integer),
                self.value.as_ref().and_then(exact_integer),
            ) {
                (Some(left), Some(right)) => left < right,
                _ => false,
            },
        }
    }
}

impl SwitchBinding {
    pub fn validate(&self) -> Result<()> {
        if self.rules.is_empty() || self.rules.len() > MAX_RULES {
            return Err(Error::Invalid(
                "switch nodes require 1 to 16 ordered rules".into(),
            ));
        }
        if !valid_id(&self.default_branch) {
            return Err(Error::Invalid("invalid switch default branch".into()));
        }
        let mut branches = BTreeSet::new();
        branches.insert(self.default_branch.as_str());
        for rule in &self.rules {
            rule.validate()?;
            if !branches.insert(rule.branch.as_str()) {
                return Err(Error::Invalid(
                    "switch branches must be unique, including default".into(),
                ));
            }
        }
        Ok(())
    }

    pub fn branches(&self) -> Vec<String> {
        let mut branches: Vec<String> = self.rules.iter().map(|rule| rule.branch.clone()).collect();
        if self.item_routing != Some(ItemSwitchRouting::DiscardUnmatched)
            && !branches.iter().any(|branch| branch == &self.default_branch)
        {
            branches.push(self.default_branch.clone());
        }
        branches
    }

    pub fn select(&self, input: &Payload) -> (String, Option<usize>) {
        for (index, rule) in self.rules.iter().enumerate() {
            if rule.matches(input) {
                return (rule.branch.clone(), Some(index));
            }
        }
        (self.default_branch.clone(), None)
    }
}

pub(crate) struct SwitchDecision {
    workflow: Workflow,
    pub(crate) branch: String,
    pub(crate) matched_rule: Option<usize>,
    pub(crate) input: Payload,
    rules: String,
}

impl SwitchDecision {
    pub(crate) fn for_step(tx: &Transaction<'_>, run: i64, node: &str) -> Result<Option<Self>> {
        let pinned: Option<(String, i64)> = tx
            .query_row(
                "SELECT r.workflow_id,r.revision FROM runs r JOIN revisions v
             ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1 AND v.ir_version>=?2",
                params![run, IR_VERSION],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((workflow_id, publication)) = pinned else {
            return Ok(None);
        };
        let workflow = crate::sqlite::revision(tx, &workflow_id, Some(publication))?.workflow;
        let step = workflow
            .node(node)
            .ok_or_else(|| Error::Storage("node absent from pinned workflow".into()))?;
        let Some(binding) = &step.switch else {
            return Ok(None);
        };
        if step.kind != NodeKind::Switch {
            return Ok(None);
        }
        let input: String = if let Some(parent) = tx
            .query_row(
                "SELECT parent_id FROM steps WHERE run_id=?1 AND node_id=?2",
                params![run, node],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
        {
            tx.query_row(
                "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2 AND state='succeeded'",
                params![run, parent],
                |row| row.get(0),
            )?
        } else {
            tx.query_row("SELECT input FROM runs WHERE id=?1", [run], |row| {
                row.get(0)
            })?
        };
        let input = decode(&input)?;
        let (branch, matched_rule) = binding.select(&input);
        let rules = serde_json::to_string(&binding.rules)
            .map_err(|_| Error::Storage("switch rules could not be encoded".into()))?;
        Ok(Some(Self {
            workflow,
            branch,
            matched_rule,
            input,
            rules,
        }))
    }

    pub(crate) fn record_selection(
        &self,
        tx: &Transaction<'_>,
        run: i64,
        node: &str,
        now: i64,
    ) -> Result<()> {
        tx.execute(
            "UPDATE steps SET chosen_branch=?3 WHERE run_id=?1 AND node_id=?2",
            params![run, node, self.branch],
        )?;
        tx.execute(
            "INSERT INTO workflow_switch_traces(run_id,node_id,branch,matched_rule,rules,created_ms)
             VALUES(?1,?2,?3,?4,?5,?6)
             ON CONFLICT(run_id,node_id) DO UPDATE SET
                branch=excluded.branch, matched_rule=excluded.matched_rule,
                rules=excluded.rules, created_ms=excluded.created_ms",
            params![
                run,
                node,
                self.branch,
                self.matched_rule.map(|index| index as i64),
                self.rules,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO events(run_id,node_id,kind,time_ms,decision) VALUES (?1,?2,'step.switch_selected',?3,?4)",
            params![run, node, now, self.branch],
        )?;
        Ok(())
    }

    pub(crate) fn record(self, tx: &Transaction<'_>, run: i64, node: &str, now: i64) -> Result<()> {
        self.record_selection(tx, run, node, now)?;
        let mut to_skip = Vec::new();
        for edge in self.workflow.edges.iter().filter(|edge| edge.from == node) {
            let port = edge.from_port.as_ref().map(Port::as_str).unwrap_or("main");
            if port == self.branch {
                tx.execute(
                    "UPDATE steps SET state='ready',ready_ms=?3 WHERE run_id=?1 AND node_id=?2 AND state='waiting'",
                    params![run, edge.to, now],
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
                params![run, child, node],
            )?;
            if changed != 1 {
                return Err(Error::Storage(
                    "unexpected inactive switch branch state".into(),
                ));
            }
            tx.execute(
                "INSERT INTO events(run_id,node_id,kind,time_ms,decision) VALUES (?1,?2,'step.skipped',?3,?4)",
                params![run, child, now, node],
            )?;
        }
        Ok(())
    }
}

pub fn preview_switch(node: &Node, mut input: Payload) -> Result<Payload> {
    let Some(binding) = &node.switch else {
        return Ok(input);
    };
    let (branch, matched_rule) = binding.select(&input);
    input.insert("switch_branch".into(), Value::String(branch));
    input.insert(
        "switch_rule".into(),
        matched_rule
            .map(|index| Value::from(index as u64))
            .unwrap_or(Value::Null),
    );
    input.insert(
        "switch_rules".into(),
        serde_json::to_value(&binding.rules).unwrap_or(Value::Array(Vec::new())),
    );
    input.insert(
        "switch_branches".into(),
        serde_json::to_value(binding.branches()).unwrap_or(Value::Array(Vec::new())),
    );
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn binding() -> SwitchBinding {
        serde_json::from_value(json!({
            "rules": [
                {"branch":"creative","path":["task"],"op":"equals","value":"creative"},
                {"branch":"long","path":["title"],"op":"contains","value":"draft"},
                {"branch":"pattern","path":["title"],"op":"matches","value":"note-*"},
                {"branch":"ready","path":["ready"],"op":"exists"},
                {"branch":"high","path":["score"],"op":"gt","value":10},
                {"branch":"low","path":["score"],"op":"lt","value":3}
            ],
            "default_branch":"fallback"
        }))
        .unwrap()
    }

    #[test]
    fn ordered_rules_select_the_first_match_or_default() {
        let binding = binding();
        binding.validate().unwrap();
        let creative = serde_json::from_value(json!({"task":"creative"})).unwrap();
        assert_eq!(binding.select(&creative), ("creative".into(), Some(0)));
        let missing = serde_json::from_value(json!({"task":"other"})).unwrap();
        assert_eq!(binding.select(&missing), ("fallback".into(), None));
        let glob = serde_json::from_value(json!({"title":"note-one"})).unwrap();
        assert_eq!(binding.select(&glob).0, "pattern");
    }

    #[test]
    fn glob_matching_is_bounded_and_reads_characters() {
        for (pattern, text, expected) in [
            ("*", "", true),
            ("", "", true),
            ("", "a", false),
            ("a*c", "abc", true),
            ("a*c", "ac", true),
            ("a*c", "abd", false),
            ("*error*timeout*", "an error then a timeout here", true),
            ("*error*timeout*", "a timeout then an error", false),
            ("caf?", "caf\u{e9}", true),
            ("?", "", false),
            ("a**b", "ab", true),
            ("*a", "ba", true),
            ("*a", "ab", false),
        ] {
            assert_eq!(glob_matches(pattern, text), expected, "{pattern} / {text}");
        }
        // Four stars over a long run of one letter: this used to take hours.
        let started = std::time::Instant::now();
        assert!(!glob_matches("*a*a*a*a*b", &"a".repeat(60_000)));
        assert!(started.elapsed().as_secs() < 5);
    }
}
