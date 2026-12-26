//! A published workflow can be held to its test suite.
//!
//! With `require_tests` on, the published API, app page and OpenAI-compatible
//! endpoint run the newest revision whose whole suite passed, not the newest
//! revision saved. A revision that fails its tests, or was never tested, is
//! held back; the endpoint goes on serving the last one that passed. When no
//! revision has passed, publishing with the gate on is refused and calls to
//! the endpoint are refused, each with the reason.
//!
//! A test run counts for the gate when it recorded the revision it ran, ran
//! every test the workflow has now, ran after each of them was last edited,
//! and failed none.

use rusqlite::{OptionalExtension, Transaction, params};
use serde::Serialize;

use crate::model::{Error, Result, valid_id};
use crate::sqlite::{SqliteStore, decode};
use crate::workflow_tests::WorkflowTestCaseResult;

pub(crate) const SCHEMA_VERSION: i64 = 61;
const _: () = assert!(SCHEMA_VERSION > crate::run_token_relay::SCHEMA_VERSION);

/// Test runs looked at, newest first, when finding the revision that passed.
const RUNS_CONSIDERED: i64 = 200;

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)",
        params![table, column],
        |row| row.get(0),
    )?)
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<()> {
    if !has_column(tx, "published_apps", "require_tests")? {
        tx.execute_batch(
            "ALTER TABLE published_apps ADD COLUMN require_tests INTEGER NOT NULL DEFAULT 0
             CHECK(require_tests IN (0,1));",
        )?;
    }
    if !has_column(tx, "workflow_test_runs", "revision")? {
        tx.execute_batch("ALTER TABLE workflow_test_runs ADD COLUMN revision INTEGER;")?;
    }
    tx.execute_batch("PRAGMA user_version=61;")?;
    Ok(())
}

/// Where a workflow stands against its test suite.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GateStatus {
    pub workflow_id: String,
    /// Whether the workflow's published app is held to its tests.
    pub require_tests: bool,
    /// Tests the workflow has now.
    pub tests: usize,
    /// The newest revision saved.
    pub latest_revision: i64,
    /// The newest revision whose whole suite passed, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tested_revision: Option<i64>,
    /// The revision a published call runs: the tested one with the gate on,
    /// the newest one with it off. `None` when the gate holds every revision back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub served_revision: Option<i64>,
    /// Why no revision is served, or why the newest one is held back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn tested_revision(
    tx: &Transaction<'_>,
    workspace_id: &str,
    workflow_id: &str,
) -> Result<(usize, Option<i64>)> {
    let mut statement = tx.prepare(
        "SELECT id, updated_at FROM workflow_tests WHERE workspace_id=?1 AND workflow_id=?2",
    )?;
    let tests = statement
        .query_map(params![workspace_id, workflow_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    if tests.is_empty() {
        return Ok((0, None));
    }
    let newest_edit = tests.iter().map(|(_, edited)| *edited).max().unwrap_or(0);
    let mut statement = tx.prepare(
        "SELECT revision, results_json FROM workflow_test_runs
         WHERE workspace_id=?1 AND workflow_id=?2 AND revision IS NOT NULL
           AND failed=0 AND total>0 AND created_at>=?3
         ORDER BY created_at DESC, id DESC LIMIT ?4",
    )?;
    let runs = statement
        .query_map(
            params![workspace_id, workflow_id, newest_edit, RUNS_CONSIDERED],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(statement);
    let mut best = None;
    for (revision, results) in runs {
        if best.is_some_and(|best| best >= revision) {
            continue;
        }
        let Ok(results) = decode::<Vec<WorkflowTestCaseResult>>(&results) else {
            continue;
        };
        let covers_suite = tests.iter().all(|(id, _)| {
            results
                .iter()
                .any(|result| &result.test_id == id && result.passed)
        });
        if covers_suite {
            best = Some(revision);
        }
    }
    Ok((tests.len(), best))
}

pub(crate) fn status(
    tx: &Transaction<'_>,
    workspace_id: &str,
    workflow_id: &str,
    require_tests: bool,
) -> Result<GateStatus> {
    let latest_revision: i64 = tx
        .query_row(
            "SELECT revision FROM workflows WHERE id=?1",
            [workflow_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(Error::NotFound)?;
    let (tests, tested) = tested_revision(tx, workspace_id, workflow_id)?;
    let reason = match (tests, tested) {
        (0, _) => Some("the workflow has no tests".to_owned()),
        (_, None) => Some("no revision has passed the whole test suite".to_owned()),
        (_, Some(tested)) if tested != latest_revision => Some(format!(
            "revision {latest_revision} has not passed the whole test suite; revision {tested} has"
        )),
        _ => None,
    };
    let served_revision = if require_tests {
        tested
    } else {
        Some(latest_revision)
    };
    Ok(GateStatus {
        workflow_id: workflow_id.to_owned(),
        require_tests,
        tests,
        latest_revision,
        tested_revision: tested,
        served_revision,
        reason,
    })
}

/// The refusal a gated workflow with no passing revision gets.
pub(crate) fn refusal(status: &GateStatus) -> Error {
    Error::Conflict(format!(
        "this workflow is published with its tests required, and {}; run the tests and make them pass",
        status
            .reason
            .as_deref()
            .unwrap_or("no revision has passed the whole test suite")
    ))
}

impl SqliteStore {
    /// Where `workflow_id` stands against its tests, and which revision its
    /// published app would run.
    pub fn release_gate(&mut self, workflow_id: &str, workspace_id: &str) -> Result<GateStatus> {
        if !valid_id(workflow_id) {
            return Err(Error::Invalid("invalid workflow id".into()));
        }
        if self.workflow_workspace_id(workflow_id)? != workspace_id {
            return Err(Error::NotFound);
        }
        let tx = self.write()?;
        let require_tests = tx
            .query_row(
                "SELECT require_tests FROM published_apps WHERE workflow_id=?1",
                [workflow_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .is_some_and(|flag| flag == 1);
        let status = status(&tx, workspace_id, workflow_id, require_tests)?;
        tx.commit()?;
        Ok(status)
    }
}
