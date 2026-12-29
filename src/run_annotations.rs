//! What a person says of a run: good or bad, tags to find it by, and a note.
//! Kept beside the run, which it does not change.

use crate::model::{Error, Result};
use crate::model_providers::contains_secret_material;
use crate::sqlite::SqliteStore;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};

pub const MAX_TAGS: usize = 10;
pub const MAX_TAG: usize = 40;
pub const MAX_NOTE: usize = 1_000;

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
}

/// What is left out stays as it is.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnnotationChange {
    pub vote: Option<Vote>,
    pub tags: Option<Vec<String>>,
    pub note: Option<String>,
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
         CREATE INDEX IF NOT EXISTS run_tags_by_tag ON run_tags(tag, run_id);",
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

fn read(connection: &rusqlite::Connection, run_id: i64) -> Result<RunAnnotation> {
    let said: Option<(i64, String)> = connection
        .query_row(
            "SELECT vote, note FROM run_annotations WHERE run_id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let mut statement =
        connection.prepare("SELECT tag FROM run_tags WHERE run_id=?1 ORDER BY tag")?;
    let tags = statement
        .query_map([run_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let (vote, note) = said.unwrap_or_default();
    Ok(RunAnnotation {
        vote: Vote::read(vote),
        tags,
        note,
    })
}

fn known(connection: &rusqlite::Connection, run_id: i64) -> Result<()> {
    connection
        .query_row("SELECT 1 FROM runs WHERE id=?1", [run_id], |_| Ok(()))
        .optional()?
        .ok_or(Error::NotFound)
}

impl SqliteStore {
    pub fn run_annotation(&self, run_id: i64) -> Result<RunAnnotation> {
        known(&self.connection, run_id)?;
        read(&self.connection, run_id)
    }

    pub fn annotate_run(
        &mut self,
        run_id: i64,
        change: &AnnotationChange,
    ) -> Result<RunAnnotation> {
        let tags = change.tags.as_deref().map(clean_tags).transpose()?;
        let note = change.note.as_deref().map(clean_note).transpose()?;
        let tx = self.connection.transaction()?;
        known(&tx, run_id)?;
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
}
