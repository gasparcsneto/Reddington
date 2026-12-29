//! How many runs a workspace may start in a calendar month (UTC).
//!
//! Every run is counted once, when it starts, for the workspace its workflow
//! is in at that moment: by hand, from a schedule, a webhook or an app, as a
//! replay or as an error workflow. The run of a sub-workflow is a step of the
//! run that called it and is not counted. What is counted stays counted: a
//! run that is deleted gives nothing back.
//!
//! With a limit (`monthly_run_limit` of the workspace's budget), a run asked
//! for once the count is there is kept as a failed run that did nothing: none
//! of its steps is planned, approved or handed out.

use rusqlite::{OptionalExtension, Transaction, params};

use crate::datetime::month_start_ms;
use crate::model::Result;
use crate::run_limits::LimitKind;
use crate::sqlite::stop_at_limit;

/// Highest limit accepted.
pub const MAX_MONTHLY_RUNS: u32 = 1_000_000_000;

/// What a workspace started in one month, and what its limit refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct MonthRuns {
    pub started: u64,
    pub refused: u64,
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    let has_limit: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_budgets') WHERE name='monthly_run_limit')",
        [],
        |row| row.get(0),
    )?;
    if !has_limit {
        tx.execute_batch(
            "ALTER TABLE workspace_budgets ADD COLUMN monthly_run_limit INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    let had_months: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='workspace_month_runs')",
        [],
        |row| row.get(0),
    )?;
    if had_months {
        return Ok(());
    }
    // A store from before the count is given, once, the runs it still holds,
    // by the month each began in and the workspace its workflow is in now.
    tx.execute_batch(
        "CREATE TABLE workspace_month_runs (
            workspace_id TEXT NOT NULL,
            month_start_ms INTEGER NOT NULL,
            started INTEGER NOT NULL DEFAULT 0 CHECK(started >= 0),
            refused INTEGER NOT NULL DEFAULT 0 CHECK(refused >= 0),
            PRIMARY KEY (workspace_id, month_start_ms)
        ) STRICT;
        INSERT INTO workspace_month_runs(workspace_id, month_start_ms, started)
        SELECT COALESCE(w.workspace_id, 'default'),
               CAST(strftime('%s', r.created_ms / 1000, 'unixepoch', 'start of month') AS INTEGER) * 1000,
               COUNT(*)
        FROM runs r JOIN workflows w ON w.id = r.workflow_id
        WHERE r.id NOT IN (SELECT child_run_id FROM workflow_subworkflow_children
                           WHERE child_run_id IS NOT NULL)
        GROUP BY 1, 2;",
    )?;
    Ok(())
}

pub(crate) fn in_month(
    connection: &rusqlite::Connection,
    workspace_id: &str,
    now: i64,
) -> Result<MonthRuns> {
    Ok(connection
        .query_row(
            "SELECT started, refused FROM workspace_month_runs
             WHERE workspace_id = ?1 AND month_start_ms = ?2",
            params![workspace_id, month_start_ms(now)],
            |row| {
                Ok(MonthRuns {
                    started: row.get(0)?,
                    refused: row.get(1)?,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

/// Counts a run of `workflow_id` that is about to start, and says whether it
/// may: `false` once the month has started as many as the limit allows.
pub(crate) fn admit(tx: &Transaction<'_>, workflow_id: &str, now: i64) -> Result<bool> {
    let (workspace_id, limit): (String, u64) = tx.query_row(
        "SELECT COALESCE(w.workspace_id, 'default'), COALESCE(b.monthly_run_limit, 0)
         FROM workflows w
         LEFT JOIN workspace_budgets b ON b.workspace_id = COALESCE(w.workspace_id, 'default')
         WHERE w.id = ?1",
        [workflow_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let allowed = limit == 0 || in_month(tx, &workspace_id, now)?.started < limit;
    tx.execute(
        "INSERT INTO workspace_month_runs(workspace_id, month_start_ms, started, refused)
         VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(workspace_id, month_start_ms) DO UPDATE SET
            started = started + excluded.started,
            refused = refused + excluded.refused",
        params![workspace_id, month_start_ms(now), allowed, !allowed],
    )?;
    Ok(allowed)
}

/// Ends a run that was seeded and may not start, before any of its steps is
/// looked at.
pub(crate) fn refuse(tx: &Transaction<'_>, run: i64, now: i64) -> Result<()> {
    let first: String = tx.query_row(
        "SELECT node_id FROM steps WHERE run_id = ?1 AND state = 'ready' ORDER BY node_id LIMIT 1",
        [run],
        |row| row.get(0),
    )?;
    stop_at_limit(tx, run, &first, LimitKind::MonthRuns, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_receipts::testing::{publish, store};
    use crate::model::StartRun;
    use crate::ports::ExecutionQueue;
    use crate::sqlite::SqliteStore;
    use crate::studio_budget::BudgetDraft;

    /// 2027-01-15T08:00:00Z.
    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    fn start(store: &mut SqliteStore, key: Option<&str>, at: i64) -> i64 {
        let request = StartRun {
            stop_after: None,
            workflow_id: "keeper".into(),
            input: Default::default(),
            idempotency_key: key.map(Into::into),
            revision: None,
        };
        store.submit(request, at).unwrap().run_id
    }

    fn limit(store: &mut SqliteStore, runs: Option<u32>) -> u32 {
        let draft = BudgetDraft {
            monthly_limit_usd: 0.0,
            warn_at_pct: 80.0,
            enforce: None,
            monthly_run_limit: runs,
        };
        store
            .put_workspace_budget("default", draft, NOW)
            .unwrap()
            .monthly_run_limit
    }

    fn count(store: &SqliteStore, workspace: &str, at: i64) -> (u64, u64) {
        let runs = in_month(&store.connection, workspace, at).unwrap();
        (runs.started, runs.refused)
    }

    fn failure(store: &SqliteStore, run: i64) -> Option<String> {
        let view = store.run(run).unwrap();
        let failed = view.steps.iter().find_map(|step| step.failure.clone());
        assert_eq!(failed.is_some(), view.state == "dead_letter", "{view:?}");
        failed
    }

    #[test]
    fn a_run_past_the_months_number_fails_before_its_first_step() {
        let (_home, mut store) = store("runs-limit");
        publish(&mut store);
        // Counted without a limit too, so one set later knows the month.
        start(&mut store, None, NOW - DAY);
        assert_eq!(limit(&mut store, None), 0);
        assert_eq!(limit(&mut store, Some(2)), 2);
        // A save that does not name it leaves it.
        assert_eq!(limit(&mut store, None), 2);
        let last = start(&mut store, Some("again"), NOW);
        assert_eq!(failure(&store, last), None);
        assert_eq!(count(&store, "default", NOW), (2, 0));
        // The same key again is the same run, and is not counted.
        assert_eq!(start(&mut store, Some("again"), NOW), last);
        assert_eq!(count(&store, "default", NOW), (2, 0));

        let refused = start(&mut store, None, NOW);
        assert_eq!(
            failure(&store, refused).as_deref(),
            Some("run_limit_month_runs")
        );
        let view = store.run(refused).unwrap();
        assert!(view.steps.iter().all(|step| step.output.is_none()));
        assert_eq!(count(&store, "default", NOW), (2, 1));
        assert_eq!(
            store.run_limits_view(refused).unwrap().stopped_by,
            Some(LimitKind::MonthRuns)
        );

        // The month before and the month after have their own count; the first
        // millisecond of a month is in it.
        let february = month_start_ms(NOW + 20 * DAY);
        let eve = start(&mut store, None, february - 1);
        assert!(failure(&store, eve).is_some());
        let first = start(&mut store, None, february);
        assert_eq!(failure(&store, first), None);
        assert_eq!(count(&store, "default", february), (1, 0));
        // A higher limit, or none, lets runs start again.
        limit(&mut store, Some(3));
        let run = start(&mut store, None, NOW);
        assert_eq!(failure(&store, run), None);
        limit(&mut store, Some(0));
        let run = start(&mut store, None, NOW);
        assert_eq!(failure(&store, run), None);
        assert_eq!(count(&store, "default", NOW), (4, 2));
    }

    #[test]
    fn a_limit_past_the_highest_is_refused() {
        let draft = |runs| BudgetDraft {
            monthly_limit_usd: 0.0,
            warn_at_pct: 80.0,
            enforce: None,
            monthly_run_limit: Some(runs),
        };
        assert!(draft(MAX_MONTHLY_RUNS).validate().is_ok());
        assert!(draft(MAX_MONTHLY_RUNS + 1).validate().is_err());
    }

    #[test]
    fn a_store_from_before_the_count_is_given_the_runs_it_holds_once() {
        let (home, mut store) = store("runs-legacy");
        publish(&mut store);
        let february = month_start_ms(NOW + 20 * DAY);
        let parent = start(&mut store, None, NOW);
        let child = start(&mut store, None, NOW);
        start(&mut store, None, february - 1);
        start(&mut store, None, february);
        store
            .connection
            .execute_batch(&format!(
                "INSERT INTO workflow_subworkflow_children(
                    parent_run_id,node_id,epoch,child_run_id,depth,state,created_ms)
                 VALUES({parent},'fetch',1,{child},1,'resumed',{NOW});
                 DROP TABLE workspace_month_runs;
                 ALTER TABLE workspace_budgets DROP COLUMN monthly_run_limit;"
            ))
            .unwrap();
        for _ in 0..2 {
            drop(store);
            store = SqliteStore::open(home.0.join("ledger.sqlite")).unwrap();
            assert_eq!(count(&store, "default", NOW), (2, 0));
            assert_eq!(count(&store, "default", february), (1, 0));
        }
        assert_eq!(
            store.workspace_budget("default").unwrap().monthly_run_limit,
            0
        );
    }
}
