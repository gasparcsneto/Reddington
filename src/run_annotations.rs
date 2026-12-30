//! What a person says of a run: good or bad, tags to find it by, and a note.
//! Kept beside the run, which it does not change.

use crate::model::{Error, Payload, Result, Workflow};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use crate::workspace_vars::{looks_like_secret_key, looks_like_secret_value};
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_TAGS: usize = 10;
pub const MAX_TAG: usize = 40;
pub const MAX_NOTE: usize = 1_000;
const MAX_FIELDS: usize = 12;
const MAX_FIELD_BYTES: usize = 240;
const MAX_BASELINE_MS: i64 = 7 * 86_400_000;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RunReporting {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_baseline_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata_paths: BTreeMap<String, Vec<String>>,
}

impl RunReporting {
    pub(crate) fn validate(&self, workflow: &Workflow) -> Result<()> {
        if self
            .manual_baseline_ms
            .is_some_and(|ms| !(1..=MAX_BASELINE_MS).contains(&ms))
        {
            return Err(Error::Invalid(
                "run reporting manual duration must be positive and at most seven days".into(),
            ));
        }
        if self.metadata_paths.len() > MAX_FIELDS {
            return Err(Error::Invalid(
                "run reporting supports at most 12 metadata paths".into(),
            ));
        }
        for (key, path) in &self.metadata_paths {
            clean_metadata_key(key)?;
            if path.len() < 2
                || !crate::model::valid_payload_path(path)
                || workflow.node(&path[0]).is_none()
                || path.iter().any(|part| {
                    part.is_empty()
                        || part.chars().any(char::is_control)
                        || metadata_secret_name(part)
                })
            {
                return Err(Error::Invalid("a metadata path must begin with a saved node id and name an eligible output field".into()));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Vote {
    Up,
    Down,
    /// Not said. In a change, takes the vote away.
    None,
}

impl Vote {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "up" => Ok(Self::Up),
            "down" => Ok(Self::Down),
            "none" => Ok(Self::None),
            _ => Err(Error::Invalid("vote must be up, down or none".into())),
        }
    }

    pub(crate) fn stored(self) -> i64 {
        match self {
            Self::Up => 1,
            Self::Down => -1,
            Self::None => 0,
        }
    }

    pub(crate) fn read(value: i64) -> Self {
        match value {
            1 => Self::Up,
            -1 => Self::Down,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RunAnnotation {
    pub vote: Vote,
    pub tags: Vec<String>,
    pub note: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub metadata: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_saved: Option<RunTimeSaved>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RunTimeSaved {
    pub manual_baseline_ms: i64,
    pub actual_ms: Option<i64>,
    pub saved_ms: Option<i64>,
}

impl RunTimeSaved {
    pub(crate) fn for_run(baseline: i64, state: &str, created: i64, finished: Option<i64>) -> Self {
        let actual_ms = finished
            .and_then(|done| done.checked_sub(created))
            .filter(|ms| *ms >= 0);
        Self {
            manual_baseline_ms: baseline,
            actual_ms,
            saved_ms: actual_ms
                .filter(|_| state == "succeeded")
                .map(|ms| (baseline - ms).max(0)),
        }
    }
}

/// What is left out stays as it is.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationChange {
    pub vote: Option<Vote>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
    pub metadata: Option<BTreeMap<String, String>>,
    pub manual_baseline_ms: Option<i64>,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS run_annotations(
            run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            vote INTEGER NOT NULL CHECK(vote IN (-1,0,1)),
            note TEXT NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS run_tags(
            run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
            tag TEXT NOT NULL COLLATE NOCASE,
            PRIMARY KEY(run_id, tag)
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS run_tags_by_tag ON run_tags(tag, run_id);
         CREATE TABLE IF NOT EXISTS run_metadata(
            run_id INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
            field TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(run_id, field)
         ) STRICT, WITHOUT ROWID;
         CREATE INDEX IF NOT EXISTS run_metadata_lookup ON run_metadata(field, value, run_id);
         CREATE TABLE IF NOT EXISTS run_manual_baselines(
            run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            duration_ms INTEGER NOT NULL CHECK(duration_ms BETWEEN 1 AND 604800000)
         ) STRICT;
         CREATE TABLE IF NOT EXISTS run_metadata_capture(
            run_id INTEGER PRIMARY KEY REFERENCES runs(id) ON DELETE CASCADE,
            paths TEXT NOT NULL
         ) STRICT;",
    )?;
    Ok(())
}

/// A tag as it is kept, or why it cannot be one.
pub(crate) fn clean_tag(raw: &str) -> Result<String> {
    let tag = raw.trim();
    if tag.is_empty()
        || tag.chars().count() > MAX_TAG
        || tag.chars().any(|c| c.is_control() || c == ',')
        || contains_secret_material(tag)
    {
        return Err(Error::Invalid(format!(
            "a tag has 1 to {MAX_TAG} characters, with no comma and no secret"
        )));
    }
    Ok(tag.to_owned())
}

fn clean_tags(raw: &[String]) -> Result<Vec<String>> {
    let mut tags: Vec<String> = Vec::new();
    for tag in raw {
        let tag = clean_tag(tag)?;
        if !tags.iter().any(|kept| kept.eq_ignore_ascii_case(&tag)) {
            tags.push(tag);
        }
    }
    if tags.len() > MAX_TAGS {
        return Err(Error::Invalid(format!("a run has at most {MAX_TAGS} tags")));
    }
    Ok(tags)
}

fn clean_note(raw: &str) -> Result<String> {
    let note = raw.trim();
    if note.chars().count() > MAX_NOTE
        || note
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        || contains_secret_material(note)
    {
        return Err(Error::Invalid(format!(
            "a note has at most {MAX_NOTE} characters, with no secret"
        )));
    }
    Ok(note.to_owned())
}

fn metadata_secret_name(name: &str) -> bool {
    looks_like_secret_key(name)
        || name.eq_ignore_ascii_case("credential")
        || name.eq_ignore_ascii_case("credentials")
        || contains_secret_material(name)
}

pub(crate) fn clean_metadata_key(key: &str) -> Result<String> {
    if !crate::model::valid_id(key) || key.len() > 32 || metadata_secret_name(key) {
        return Err(Error::Invalid("metadata keys require 1 to 32 letters, digits, hyphens or underscores without secret material".into()));
    }
    Ok(key.to_owned())
}

pub(crate) fn clean_metadata_value(raw: &str) -> Result<String> {
    let value = raw.trim();
    if value.is_empty()
        || value.len() > MAX_FIELD_BYTES
        || value.chars().any(char::is_control)
        || looks_like_secret_value(value)
        || (matches!(value.as_bytes().first(), Some(b'{' | b'['))
            && serde_json::from_str::<serde_json::Value>(value).is_ok())
    {
        return Err(Error::Invalid("metadata values require 1 to 240 bytes of scalar text without control characters or secret material".into()));
    }
    Ok(value.to_owned())
}

fn clean_metadata(raw: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>> {
    if raw.len() > MAX_FIELDS {
        return Err(Error::Invalid(
            "a run has at most 12 metadata fields".into(),
        ));
    }
    raw.iter()
        .map(|(key, value)| Ok((clean_metadata_key(key)?, clean_metadata_value(value)?)))
        .collect()
}

pub(crate) fn admit_reporting(tx: &Transaction<'_>, run: i64, workflow: &Workflow) -> Result<()> {
    let Some(report) = &workflow.run_reporting else {
        return Ok(());
    };
    if let Some(ms) = report.manual_baseline_ms {
        tx.execute(
            "INSERT INTO run_manual_baselines(run_id,duration_ms) VALUES(?1,?2)",
            params![run, ms],
        )?;
    }
    let reportable: BTreeMap<_, _> = report
        .metadata_paths
        .iter()
        .filter(|(_, path)| {
            path.first()
                .and_then(|node| workflow.node(node))
                .is_some_and(|node| {
                    !node.disabled
                        && !crate::workflow_pin::is_pinned(node)
                        && !crate::permission::is_plan(crate::permission::effective_mode(
                            workflow, node,
                        ))
                })
        })
        .collect();
    if !reportable.is_empty() {
        let paths = crate::sqlite::encode(&reportable)?;
        tx.execute(
            "INSERT INTO run_metadata_capture(run_id,paths) VALUES(?1,?2)",
            params![run, paths],
        )?;
    }
    Ok(())
}

pub(crate) fn capture_run_metadata(tx: &Transaction<'_>, run: i64) -> Result<()> {
    let paths: Option<String> = tx
        .query_row(
            "SELECT paths FROM run_metadata_capture WHERE run_id=?1",
            [run],
            |row| row.get(0),
        )
        .optional()?;
    let Some(paths) = paths else {
        return Ok(());
    };
    let paths: BTreeMap<String, Vec<String>> = crate::sqlite::decode(&paths)?;
    let mut outputs = BTreeMap::<&str, Option<Payload>>::new();
    for (field, path) in &paths {
        let Some((node, location)) = path.split_first() else {
            continue;
        };
        let payload = match outputs.entry(node.as_str()) {
            std::collections::btree_map::Entry::Occupied(known) => known.into_mut(),
            std::collections::btree_map::Entry::Vacant(slot) => {
                let raw: Option<String> = tx
                    .query_row(
                        "SELECT output FROM steps WHERE run_id=?1 AND node_id=?2
                    AND state='succeeded' AND attempt>0 AND failure IS NULL AND output IS NOT NULL",
                        params![run, node],
                        |row| row.get(0),
                    )
                    .optional()?;
                slot.insert(raw.as_deref().map(crate::sqlite::decode).transpose()?)
            }
        };
        let Some((key, tail)) = location.split_first() else {
            continue;
        };
        let Some(value) = payload.as_ref().and_then(|input| {
            tail.iter()
                .try_fold(input.get(key)?, |value, part| match value {
                    serde_json::Value::Array(values) => values.get(part.parse::<usize>().ok()?),
                    serde_json::Value::Object(fields) => fields.get(part),
                    _ => None,
                })
        }) else {
            continue;
        };
        let text = match value {
            serde_json::Value::String(text) => std::borrow::Cow::Borrowed(text.as_str()),
            serde_json::Value::Number(_) | serde_json::Value::Bool(_) => {
                std::borrow::Cow::Owned(value.to_string())
            }
            _ => continue,
        };
        if let Ok(value) = clean_metadata_value(&text) {
            tx.execute(
                "INSERT OR IGNORE INTO run_metadata(run_id,field,value)
                SELECT ?1,?2,?3 WHERE (SELECT COUNT(*) FROM run_metadata WHERE run_id=?1) < ?4",
                params![run, field, value, MAX_FIELDS],
            )?;
        }
    }
    tx.execute("DELETE FROM run_metadata_capture WHERE run_id=?1", [run])?;
    Ok(())
}

fn read(connection: &rusqlite::Connection, run_id: i64) -> Result<RunAnnotation> {
    let (vote, note, baseline, state, created, finished): (i64, String, Option<i64>, String, i64, Option<i64>) = connection
        .query_row(
            "SELECT COALESCE(a.vote,0), COALESCE(a.note,''), b.duration_ms, r.state, r.created_ms, r.finished_ms
             FROM runs r LEFT JOIN run_annotations a ON a.run_id=r.id
             LEFT JOIN run_manual_baselines b ON b.run_id=r.id WHERE r.id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?)),
        )
        .optional()?.ok_or(Error::NotFound)?;
    let mut statement =
        connection.prepare("SELECT tag FROM run_tags WHERE run_id=?1 ORDER BY tag")?;
    let tags = statement
        .query_map([run_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut fields = connection
        .prepare("SELECT field, value FROM run_metadata WHERE run_id=?1 ORDER BY field")?;
    let metadata = fields
        .query_map([run_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(RunAnnotation {
        vote: Vote::read(vote),
        tags,
        note,
        metadata,
        time_saved: baseline.map(|ms| RunTimeSaved::for_run(ms, &state, created, finished)),
    })
}

impl SqliteStore {
    pub fn run_annotation(&self, run_id: i64) -> Result<RunAnnotation> {
        read(&self.connection, run_id)
    }

    pub fn annotate_run(
        &mut self,
        run_id: i64,
        change: &AnnotationChange,
    ) -> Result<RunAnnotation> {
        let tags = change.tags.as_deref().map(clean_tags).transpose()?;
        let note = change.note.as_deref().map(clean_note).transpose()?;
        let metadata = change.metadata.as_ref().map(clean_metadata).transpose()?;
        if change
            .manual_baseline_ms
            .is_some_and(|value| !(0..=MAX_BASELINE_MS).contains(&value))
        {
            return Err(Error::Invalid(
                "manual_baseline_ms must be between zero and seven days".into(),
            ));
        }
        let tx = self.write()?;
        let before = read(&tx, run_id)?;
        tx.execute(
            "INSERT INTO run_annotations(run_id, vote, note) VALUES(?1,?2,?3)
             ON CONFLICT(run_id) DO UPDATE SET vote=excluded.vote, note=excluded.note",
            params![
                run_id,
                change.vote.unwrap_or(before.vote).stored(),
                note.unwrap_or(before.note),
            ],
        )?;
        if let Some(tags) = tags {
            tx.execute("DELETE FROM run_tags WHERE run_id=?1", [run_id])?;
            for tag in tags {
                tx.execute(
                    "INSERT INTO run_tags(run_id, tag) VALUES(?1,?2)",
                    params![run_id, tag],
                )?;
            }
        }
        if let Some(metadata) = metadata {
            tx.execute("DELETE FROM run_metadata WHERE run_id=?1", [run_id])?;
            for (field, value) in metadata {
                tx.execute(
                    "INSERT INTO run_metadata(run_id,field,value) VALUES (?1,?2,?3)",
                    params![run_id, field, value],
                )?;
            }
        }
        match change.manual_baseline_ms {
            Some(0) => {
                tx.execute("DELETE FROM run_manual_baselines WHERE run_id=?1", [run_id])?;
            }
            Some(ms) => {
                tx.execute(
                    "INSERT INTO run_manual_baselines(run_id,duration_ms) VALUES (?1,?2)
                ON CONFLICT(run_id) DO UPDATE SET duration_ms=excluded.duration_ms",
                    params![run_id, ms],
                )?;
            }
            None => {}
        }
        let now = read(&tx, run_id)?;
        tx.commit()?;
        Ok(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_and_notes_are_held_to_their_bounds() {
        let tags =
            |raw: &[&str]| clean_tags(&raw.iter().map(|t| t.to_string()).collect::<Vec<_>>());
        assert_eq!(tags(&[" late ", "Late", "é"]).unwrap(), ["late", "é"]);
        assert!(tags(&[]).unwrap().is_empty());
        for bad in ["", "  ", "a,b", "a\nb", &"x".repeat(MAX_TAG + 1)] {
            assert!(tags(&[bad]).is_err(), "{bad:?}");
        }
        assert!(tags(&[&"é".repeat(MAX_TAG)]).is_ok());
        let many: Vec<String> = (0..=MAX_TAGS).map(|n| format!("t{n}")).collect();
        assert!(clean_tags(&many).is_err() && clean_tags(&many[1..]).is_ok());
        assert_eq!(clean_note(" one\ntwo ").unwrap(), "one\ntwo");
        assert!(clean_note(&"é".repeat(MAX_NOTE)).is_ok());
        assert!(clean_note(&"é".repeat(MAX_NOTE + 1)).is_err());
        assert!(clean_note("a\u{0}b").is_err());
        assert!(Vote::parse("maybe").is_err() && Vote::parse("none").is_ok());
    }

    #[test]
    fn metadata_has_bounds_and_time_saved_uses_a_completed_run() {
        assert_eq!(clean_metadata_key("ticket_2").unwrap(), "ticket_2");
        assert!(clean_metadata_key("password").is_err());
        assert!(clean_metadata_key("space key").is_err());
        assert_eq!(clean_metadata_value(" Reviewed ").unwrap(), "Reviewed");
        assert_eq!(
            clean_metadata_value("[closed] ticket").unwrap(),
            "[closed] ticket"
        );
        assert!(clean_metadata_value(r#"{"password":"fixture"}"#).is_err());
        assert!(clean_metadata_value(r#" ["fixture"] "#).is_err());
        assert!(clean_metadata_value(&"é".repeat(121)).is_err());
        assert_eq!(
            RunTimeSaved::for_run(1_000, "succeeded", 1_100, Some(1_350)).saved_ms,
            Some(750)
        );
        assert_eq!(
            RunTimeSaved::for_run(1_000, "succeeded", 1_100, Some(3_000)).saved_ms,
            Some(0)
        );
        assert_eq!(
            RunTimeSaved::for_run(1_000, "dead_letter", 1_100, Some(1_350)).saved_ms,
            None
        );
        assert_eq!(
            RunTimeSaved::for_run(1_000, "succeeded", 1_350, Some(1_100)).saved_ms,
            None
        );
    }
}
