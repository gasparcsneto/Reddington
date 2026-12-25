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

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Predicate {
    Exists { path: Vec<String> },
    Eq { path: Vec<String>, value: Value },
    Gt { path: Vec<String>, value: i64 },
    Lt { path: Vec<String>, value: i64 },
}

fn exact_integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .filter(|value| value.unsigned_abs() <= MAX_EXACT_INTEGER)
}

impl Predicate {
    fn path(&self) -> &[String] {
        match self {
            Self::Exists { path }
            | Self::Eq { path, .. }
            | Self::Gt { path, .. }
            | Self::Lt { path, .. } => path,
        }
    }

    pub(crate) fn validate(&self) -> Result<()> {
        if !crate::model::valid_payload_path(self.path()) {
            return Err(Error::Invalid("invalid condition path".into()));
        }
        let valid = match self {
            Self::Exists { .. } => true,
            Self::Eq { value, .. } => match value {
                Value::Null | Value::Bool(_) => true,
                Value::String(text) => text.len() <= 256,
                Value::Number(_) => exact_integer(value).is_some(),
                _ => false,
            },
            Self::Gt { value, .. } | Self::Lt { value, .. } => {
                value.unsigned_abs() <= MAX_EXACT_INTEGER
            }
        };
        if !valid {
            return Err(Error::Invalid("invalid condition literal".into()));
        }
        Ok(())
    }

    fn select(&self, input: &Payload) -> Port {
        let found = crate::model::payload_at_path(input, self.path());
        let matches = match (self, found) {
            (Self::Exists { .. }, Some(_)) => true,
            (Self::Eq { value, .. }, Some(found)) => found == value,
            (Self::Gt { value, .. }, Some(found)) => {
                exact_integer(found).is_some_and(|n| n > *value)
            }
            (Self::Lt { value, .. }, Some(found)) => {
                exact_integer(found).is_some_and(|n| n < *value)
            }
            (_, None) => false,
        };
        if matches { Port::True } else { Port::False }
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
