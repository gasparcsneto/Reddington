//! The keep time of runs: what a run that ended long ago still holds.
//!
//! There are two bounds, each off unless set: an age (days since the run
//! ended) and a count (the runs that ended last, that many, keep their
//! content). A run past either is treated the same way.
//!
//! A run past its keep time is not deleted. Its row, its steps and its
//! events stay, so the run is still listed with its state, its times, its
//! token counts and its cost, and budgets and analytics count it as before.
//! What goes is what the run carried: its input, the output and failure of
//! every step, and the copies of that content other tables keep for it. The
//! run then carries a `run.expired` event, and nothing that needs the
//! removed content (a replay, a reused idempotency key) accepts it.
//!
//! Left alone, whatever the age of the run:
//!
//! - a run that has not ended, and a child of a run that has not ended;
//! - a run that went to the dead-letter queue and has no entry there yet;
//! - dead-letter entries, which hold their own copy of the input and are
//!   replayed from it (closed ones follow the trace keep time);
//! - session checkpoints, which someone saved by hand;
//! - trigger history, notifications and chat messages that mention the run,
//!   which have keep times of their own.
use crate::model::{Error, Result};
use crate::sqlite::event;
use rusqlite::{Connection, OptionalExtension, params};

/// On the run: its content was removed at this time.
pub const EVENT: &str = "run.expired";

/// Runs whose keep time is over, oldest first. `?1` is the cutoff, `?2` the
/// most runs one pass takes, `?3` the end time below which this process has
/// nothing left to look at.
const DUE: &str = concat!(
    "SELECT r.id, COALESCE(w.workspace_id, 'default'), r.finished_ms FROM runs r
     LEFT JOIN workflows w ON w.id=r.workflow_id
     WHERE r.finished_ms IS NOT NULL AND r.finished_ms < ?1 AND r.finished_ms >= ?3
       AND ",
    crate::run_expiry::may_go!(),
    " ORDER BY r.finished_ms, r.id LIMIT ?2"
);

/// What must hold for an ended run `r` to lose its content, whoever asks
/// (the keep time of the instance here, a workflow's own in
/// `crate::workflow_run_keep`): it still has it, no parent run is still
/// reading it, and a run that went to the dead-letter queue is in the queue.
macro_rules! may_go {
    () => {
        "NOT EXISTS(SELECT 1 FROM events e WHERE e.run_id=r.id AND e.kind='run.expired')
       AND NOT EXISTS(SELECT 1 FROM workflow_subworkflow_children c JOIN runs p ON p.id=c.parent_run_id
                      WHERE c.child_run_id=r.id AND p.finished_ms IS NULL)
       AND (r.state<>'dead_letter'
            OR EXISTS(SELECT 1 FROM dlq_entries d WHERE d.run_id=r.id)
            OR EXISTS(SELECT 1 FROM dlq_removed_runs d WHERE d.run_id=r.id))"
    };
}
pub(crate) use may_go;

/// The end time of the oldest of the `?1 + 1` runs that ended last.
const OLDEST_KEPT: &str = "SELECT finished_ms FROM runs WHERE finished_ms IS NOT NULL
     ORDER BY finished_ms DESC, id DESC LIMIT 1 OFFSET ?1";

/// The end time before which a run is over the count: that of the oldest
/// of the `keep` runs that ended last. `None` while no more than `keep`
/// runs have ended.
///
/// Every run that ended counts, whatever its state and whether or not it
/// still has its content, a sub-workflow's run included. Runs that ended in
/// the same millisecond as the oldest kept one are kept with it, so a pass
/// never takes one of the `keep` newest.
pub(crate) fn count_cutoff(connection: &Connection, keep: u64) -> Result<Option<i64>> {
    // A count of none keeps nothing back by count: there is no such setting, and no cutoff for it.
    let Some(skip) = keep.checked_sub(1) else {
        return Ok(None);
    };
    let skip = i64::try_from(skip).unwrap_or(i64::MAX);
    Ok(connection
        .prepare_cached(OLDEST_KEPT)?
        .query_row([skip], |row| row.get(0))
        .optional()?)
}

/// What is removed for one run. Every statement is a constant of this
/// module and takes the run as `?1`.
const REMOVALS: &[&str] = &[
    "UPDATE runs SET input='{}' WHERE id=?1",
    "UPDATE steps SET output=NULL, failure=NULL WHERE run_id=?1",
    "DELETE FROM workflow_batch_slices WHERE run_id=?1",
    "UPDATE workflow_compare_results SET output_summary=NULL WHERE run_id=?1",
    "UPDATE workflow_node_telemetry SET error_summary=NULL, output_summary=NULL WHERE run_id=?1",
    "UPDATE workflow_subworkflow_traces SET steps='[]', output=NULL WHERE run_id=?1",
    "UPDATE agent_delegation_traces SET summary=NULL, output=NULL WHERE run_id=?1",
    "UPDATE human_tasks SET input_json='{}', values_json=NULL, comment=NULL, resume_json=NULL WHERE run_id=?1",
    "UPDATE workspace_routine_runs SET summary=NULL WHERE run_id=?1",
    "DELETE FROM run_agent_steps WHERE run_id=?1",
    "DELETE FROM run_token_chunks WHERE run_id=?1",
];

/// Tables a run's keep time writes to, for documentation and tests.
pub fn touched_tables() -> Vec<&'static str> {
    REMOVALS
        .iter()
        .filter_map(|statement| {
            let mut words = statement.split_whitespace();
            match words.next()? {
                "UPDATE" => words.next(),
                _ => words.nth(1),
            }
        })
        .collect()
}

/// When the content of a run was removed, if it was.
pub(crate) fn expired_ms(connection: &Connection, run: i64) -> Result<Option<i64>> {
    Ok(connection
        .query_row(
            "SELECT time_ms FROM events WHERE run_id=?1 AND kind=?2 ORDER BY sequence LIMIT 1",
            params![run, EVENT],
            |row| row.get(0),
        )
        .optional()?)
}

/// Refuses what needs the input or the outputs of a run that no longer has them.
pub(crate) fn require_content(connection: &Connection, run: i64, what: &str) -> Result<()> {
    if expired_ms(connection, run)?.is_some() {
        return Err(Error::Conflict(format!(
            "run {run} is past its keep time and its input and outputs were removed: {what}"
        )));
    }
    Ok(())
}

/// Passes between two looks at every ended run. In between, a pass looks
/// only at runs that ended after the ones it has already been through.
const FULL_EVERY: u32 = 120;

/// Where one process's passes stand. It only saves work: a run is expired
/// by what the database says, and a process that starts afresh looks at
/// every ended run once.
///
/// A run that was left alone when its turn came (a child whose parent had
/// not ended, a dead-letter run not yet in the queue) is found again by the
/// next full look, at most `FULL_EVERY` passes later.
#[derive(Clone, Copy, Debug, Default)]
pub struct Progress {
    /// Runs that ended before this have been looked at.
    floor: i64,
    /// Passes since the last full look.
    passes: u32,
}

impl Progress {
    /// The end time this pass starts from.
    fn start(&mut self) -> i64 {
        if self.passes.is_multiple_of(FULL_EVERY) {
            self.floor = 0;
        }
        self.passes = self.passes.wrapping_add(1);
        self.floor
    }
}

/// What one pass did.
pub(crate) struct Pass {
    /// The workspace of each run whose content was removed.
    pub workspaces: Vec<String>,
    /// Where the next pass starts, once this one is committed.
    pub next: Progress,
}

/// Removes the content of at most `batch` runs that ended before `cutoff`.
/// The caller holds the transaction: either every run counted here is
/// expired or none is, and `next` is for the caller to keep only if the
/// transaction commits.
pub(crate) fn expire(
    connection: &Connection,
    progress: Progress,
    now: i64,
    cutoff: i64,
    batch: usize,
) -> Result<Pass> {
    let mut next = progress;
    let floor = next.start();
    let due: Vec<(i64, String, i64)> = {
        let mut statement = connection.prepare_cached(DUE)?;
        statement
            .query_map(params![cutoff, batch as i64, floor], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?
    };
    // A full batch may have left runs with the same end time as its last
    // one; otherwise everything before the cutoff has been looked at.
    next.floor = match due.last() {
        Some((_, _, ended)) if due.len() >= batch => *ended,
        _ => cutoff,
    };
    let mut workspaces = Vec::with_capacity(due.len());
    for (run, workspace, _) in due {
        remove(connection, run, now)?;
        workspaces.push(workspace);
    }
    Ok(Pass { workspaces, next })
}

/// Removes what one run carried and marks the run. The caller has checked
/// that the run may lose it, in the same transaction.
pub(crate) fn remove(connection: &Connection, run: i64, now: i64) -> Result<()> {
    for removal in REMOVALS {
        connection.prepare_cached(removal)?.execute([run])?;
    }
    event(connection, run, None, EVENT, now)?;
    Ok(())
}
