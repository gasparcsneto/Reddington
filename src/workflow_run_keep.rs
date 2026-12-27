//! A keep time for run content that a workflow sets for its own runs.
//!
//! The instance may set how long any run keeps what it carried
//! (`crate::run_expiry`, by age and by count). A workflow may ask for less
//! for its own runs, apart for runs that succeeded and runs that did not:
//! `run_keep: {"success_minutes": 5}` keeps the content of a failed run for
//! as long as the instance does and that of a successful one for five
//! minutes. What "losing its content" means is the same in both cases, and
//! is written in `crate::run_expiry`: the run stays listed, with its state,
//! times and steps, and can no longer be replayed.
//!
//! A run is judged by the revision it ran with, so saving a setting never
//! reaches back to runs that ended before it was saved.
//!
//! Nothing is stored for this: the settings are read from the revisions,
//! and where the passes of one process stand is kept in memory.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::model::{Error, Result};

/// Ten years.
pub const MAX_MINUTES: u32 = 5_256_000;

/// How long the runs of one workflow keep what they carried, in minutes
/// from when the run ended. An unset field leaves those runs to the keep
/// time of the instance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunKeep {
    /// For a run that succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_minutes: Option<u32>,
    /// For a run that ended any other way: failed, was cancelled, or was
    /// stopped at a ceiling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_minutes: Option<u32>,
}

impl RunKeep {
    pub fn is_empty(&self) -> bool {
        self.success_minutes.is_none() && self.failure_minutes.is_none()
    }

    pub fn validate(&self) -> Result<()> {
        for (name, minutes) in [
            ("success_minutes", self.success_minutes),
            ("failure_minutes", self.failure_minutes),
        ] {
            if minutes.is_some_and(|minutes| minutes == 0 || minutes > MAX_MINUTES) {
                return Err(Error::Invalid(format!(
                    "run_keep.{name} must be from 1 to {MAX_MINUTES}"
                )));
            }
        }
        Ok(())
    }

    fn keep_ms(&self, succeeded: bool) -> Option<i64> {
        let minutes = if succeeded {
            self.success_minutes
        } else {
            self.failure_minutes
        };
        minutes.map(|minutes| i64::from(minutes) * 60_000)
    }
}

/// Passes between two looks at every ended run of a workflow with a
/// setting. In between, a pass looks only at runs that ended after the
/// ones it has been through. The same rhythm as `crate::run_expiry`.
const FULL_EVERY: u32 = 120;

/// What one process knows between passes. It only saves work: a run is
/// judged by what the database says, and a process that starts afresh
/// reads the settings and looks at every ended run of those workflows once.
#[derive(Clone, Debug, Default)]
pub struct Progress {
    /// How many revisions there were when the settings were read. Revisions
    /// are only ever added, so the same number means the same settings.
    revisions: Option<i64>,
    /// Workflow, then revision: the setting that revision carries.
    settings: BTreeMap<String, BTreeMap<i64, RunKeep>>,
    /// Workflow and "succeeded": runs that ended before this have been
    /// looked at, and none of them is waiting for its time.
    floors: HashMap<(String, bool), i64>,
    /// Passes since the last full look.
    passes: u32,
}

impl Progress {
    /// Whether any workflow sets a keep time of its own.
    pub fn any(&self) -> bool {
        !self.settings.is_empty()
    }

    /// How many workflows do.
    pub fn workflows(&self) -> usize {
        self.settings.len()
    }
}

/// Reads which revisions carry a setting, when revisions were added since
/// the last read. A plain read: it needs no transaction.
pub(crate) fn refresh(connection: &Connection, progress: &mut Progress) -> Result<()> {
    let count: i64 =
        connection.query_row("SELECT COUNT(*) FROM revisions", [], |row| row.get(0))?;
    if progress.revisions == Some(count) {
        return Ok(());
    }
    let mut settings: BTreeMap<String, BTreeMap<i64, RunKeep>> = BTreeMap::new();
    {
        let mut statement = connection.prepare_cached(
            "SELECT workflow_id, revision, document FROM revisions
             WHERE instr(document, '\"run_keep\"') > 0",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (workflow, revision, document) = row?;
            // The words can also be text inside a node; only the workflow's
            // own field counts, and only one that a save would accept.
            let keep = serde_json::from_str::<serde_json::Value>(&document)
                .ok()
                .and_then(|document| document.get("run_keep").cloned())
                .and_then(|keep| serde_json::from_value::<RunKeep>(keep).ok())
                .filter(|keep| !keep.is_empty() && keep.validate().is_ok());
            if let Some(keep) = keep {
                settings.entry(workflow).or_default().insert(revision, keep);
            }
        }
    }
    let Progress {
        revisions,
        settings: known,
        floors,
        ..
    } = progress;
    floors.retain(|(workflow, _), _| settings.contains_key(workflow));
    *known = settings;
    *revisions = Some(count);
    Ok(())
}

/// Ended runs of one workflow, of the listed revisions, that still have
/// their content and may lose it, oldest first. `?1` workflow, `?2` and
/// `?3` the end times to look between, `?4` whether the run succeeded,
/// `?5` the revisions as a JSON list.
const CANDIDATES: &str = concat!(
    "SELECT r.id, r.revision, r.finished_ms, COALESCE(w.workspace_id, 'default') FROM runs r
     LEFT JOIN workflows w ON w.id=r.workflow_id
     WHERE r.workflow_id=?1 AND r.finished_ms IS NOT NULL
       AND r.finished_ms >= ?2 AND r.finished_ms <= ?3
       AND (r.state='succeeded') = ?4
       AND r.revision IN (SELECT value FROM json_each(?5))
       AND ",
    crate::run_expiry::may_go!(),
    " ORDER BY r.finished_ms, r.id"
);

/// The same conditions, for one run: whether it may still lose its content.
const STILL_MAY_GO: &str = concat!(
    "SELECT 1 FROM runs r WHERE r.id=?1 AND r.finished_ms IS NOT NULL AND ",
    crate::run_expiry::may_go!()
);

/// What one look found.
pub(crate) struct Found {
    /// Runs whose keep time is over, oldest first within a workflow, each
    /// with its workspace.
    pub due: Vec<(i64, String)>,
    /// What to know for the next pass, once these runs have been taken.
    pub next: Progress,
}

/// Finds at most `batch` runs whose workflow asked for a keep time that is
/// now over. It only reads, and is meant to run outside the transaction
/// that takes the runs: the look is the long part, and nothing else waits
/// for it.
pub(crate) fn find(
    connection: &Connection,
    progress: &Progress,
    now: i64,
    batch: usize,
) -> Result<Found> {
    let mut next = progress.clone();
    if next.passes.is_multiple_of(FULL_EVERY) {
        next.floors.clear();
    }
    next.passes = next.passes.wrapping_add(1);
    let mut due = Vec::new();
    for (workflow, revisions) in &progress.settings {
        for succeeded in [true, false] {
            let keeps: HashMap<i64, i64> = revisions
                .iter()
                .filter_map(|(revision, keep)| Some((*revision, keep.keep_ms(succeeded)?)))
                .collect();
            let Some(shortest) = keeps.values().copied().min() else {
                continue;
            };
            let key = (workflow.clone(), succeeded);
            let floor = next.floors.get(&key).copied().unwrap_or(0);
            // No run that ended after this is due, whatever its revision.
            let upper = now - shortest;
            if upper < floor {
                continue;
            }
            let listed = serde_json::to_string(&keeps.keys().collect::<Vec<_>>())
                .map_err(|error| Error::Storage(error.to_string()))?;
            let candidates: Vec<(i64, i64, i64, String)> = {
                let mut statement = connection.prepare_cached(CANDIDATES)?;
                statement
                    .query_map(params![workflow, floor, upper, succeeded, listed], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?
            };
            // The end time of the first run the next pass has to come back
            // to: one whose revision keeps it longer, or one past the batch.
            let mut held = None;
            for (run, revision, ended, workspace) in candidates {
                let over = keeps
                    .get(&revision)
                    .is_some_and(|keep| ended.saturating_add(*keep) <= now);
                if !over {
                    held.get_or_insert(ended);
                    continue;
                }
                if due.len() >= batch {
                    held.get_or_insert(ended);
                    break;
                }
                due.push((run, workspace));
            }
            next.floors.insert(key, held.unwrap_or(upper));
        }
    }
    Ok(Found { due, next })
}

/// Removes the content of the runs a look found, inside the caller's
/// transaction. Each run is checked again there: one that lost its content
/// meanwhile, by the keep time of the instance in the same pass or in
/// another process, is not taken twice. Returns the workspace of each run
/// whose content was removed.
pub(crate) fn take(
    connection: &Connection,
    due: &[(i64, String)],
    now: i64,
) -> Result<Vec<String>> {
    let mut workspaces = Vec::with_capacity(due.len());
    for (run, workspace) in due {
        let still = connection.prepare_cached(STILL_MAY_GO)?.exists([run])?;
        if still {
            crate::run_expiry::remove(connection, *run, now)?;
            workspaces.push(workspace.clone());
        }
    }
    Ok(workspaces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_is_minutes_from_one_to_ten_years() {
        assert!(RunKeep::default().is_empty());
        assert!(RunKeep::default().validate().is_ok());
        let keep = |success, failure| RunKeep {
            success_minutes: success,
            failure_minutes: failure,
        };
        assert!(keep(Some(1), Some(MAX_MINUTES)).validate().is_ok());
        for (bad, name) in [
            (keep(Some(0), None), "success_minutes"),
            (keep(Some(MAX_MINUTES + 1), None), "success_minutes"),
            (keep(None, Some(0)), "failure_minutes"),
            (keep(Some(5), Some(MAX_MINUTES + 1)), "failure_minutes"),
        ] {
            let Err(Error::Invalid(message)) = bad.validate() else {
                panic!("{bad:?} was accepted");
            };
            assert_eq!(
                message,
                format!("run_keep.{name} must be from 1 to 5256000")
            );
        }
        assert_eq!(keep(Some(2), None).keep_ms(true), Some(120_000));
        assert_eq!(keep(Some(2), None).keep_ms(false), None);
        assert_eq!(
            keep(None, Some(MAX_MINUTES)).keep_ms(false),
            Some(315_360_000_000)
        );
    }

    #[test]
    fn the_document_form_has_two_optional_fields_and_no_other() {
        let keep: RunKeep = serde_json::from_str(r#"{"success_minutes": 5}"#).unwrap();
        assert_eq!(keep.success_minutes, Some(5));
        assert_eq!(
            serde_json::to_string(&keep).unwrap(),
            r#"{"success_minutes":5}"#
        );
        assert_eq!(serde_json::to_string(&RunKeep::default()).unwrap(), "{}");
        for bad in [
            r#"{"success_minutes": 5, "days": 1}"#,
            r#"{"success_minutes": -1}"#,
            r#"{"success_minutes": 1.5}"#,
            r#"{"success_minutes": "5"}"#,
            r#"{"failure_minutes": 4294967296}"#,
        ] {
            assert!(serde_json::from_str::<RunKeep>(bad).is_err(), "{bad}");
        }
    }
}
