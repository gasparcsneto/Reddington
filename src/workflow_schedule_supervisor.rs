//! Explicit opt-in supervision of the local pure-workflow scheduler.
use crate::supervision_cadence::Cadence;
use crate::{Store, db, now_ms};
use reddington::model::Result as StoreResult;
use reddington::sqlite::SqliteStore;
use reddington::workflow_schedule::{WorkflowScheduleOutcome, WorkflowScheduleResult};
use std::ffi::OsStr;

const OPT_IN: &str = "REDDINGTON_WORKFLOW_SCHEDULER";
const BATCH: u32 = 32;

pub fn load(authenticated: bool) -> Result<bool, &'static str> {
    let value = std::env::var_os(OPT_IN);
    enabled(value.as_deref(), authenticated)
}

fn enabled(value: Option<&OsStr>, authenticated: bool) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(mode) if mode == "off" => Ok(false),
        Some(mode) if mode == "local" && authenticated => Ok(true),
        Some(mode) if mode == "local" => {
            Err("workflow scheduling requires operator authentication")
        }
        Some(_) => Err("REDDINGTON_WORKFLOW_SCHEDULER must be off or local"),
    }
}

fn scan(
    store: &mut SqliteStore,
    clock: impl Fn() -> i64,
) -> StoreResult<Vec<WorkflowScheduleResult>> {
    if !store.has_due_workflow_schedules(clock())? {
        return Ok(Vec::new());
    }
    store.plan_workflow_schedules(true, BATCH, || Ok(clock()))
}

fn should_drain(outcomes: &[WorkflowScheduleResult]) -> bool {
    outcomes.len() == BATCH as usize
        && !outcomes
            .iter()
            .any(|result| result.outcome == WorkflowScheduleOutcome::Capacity)
}

pub async fn run(store: Store) {
    let mut cadence = Cadence::default();
    loop {
        let delay = match db(store.clone(), |store| scan(store, now_ms)).await {
            Ok(outcomes) => cadence.delay(false, should_drain(&outcomes)),
            Err(_) => {
                eprintln!("workflow scheduling could not complete a local pass");
                cadence.delay(true, false)
            }
        };
        tokio::time::sleep(delay).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervision_cadence::{DRAIN, IDLE};
    use std::time::Duration;

    #[test]
    fn runtime_opt_in_requires_operator_configuration() {
        assert_eq!(enabled(None, false), Ok(false));
        assert_eq!(enabled(Some(OsStr::new("off")), true), Ok(false));
        assert_eq!(enabled(Some(OsStr::new("local")), true), Ok(true));
        assert!(enabled(Some(OsStr::new("local")), false).is_err());
        for malformed in ["", "true", "external", "local "] {
            assert!(enabled(Some(OsStr::new(malformed)), true).is_err());
        }
    }

    #[test]
    fn idle_and_capacity_use_normal_delay() {
        let mut store = SqliteStore::open(":memory:").unwrap();
        let mut cadence = Cadence::default();
        let idle = scan(&mut store, || 120_000).unwrap();
        assert!(idle.is_empty());
        assert_eq!(cadence.delay(false, should_drain(&idle)), IDLE);
        let mut full = (0..BATCH)
            .map(|i| WorkflowScheduleResult {
                key: format!("s{i}"),
                outcome: WorkflowScheduleOutcome::Skipped,
            })
            .collect::<Vec<_>>();
        assert_eq!(cadence.delay(false, should_drain(&full)), DRAIN);
        full[0].outcome = WorkflowScheduleOutcome::Capacity;
        assert_eq!(cadence.delay(false, should_drain(&full)), IDLE);
        assert_eq!(cadence.delay(true, false), Duration::from_millis(250));
        assert_eq!(cadence.delay(false, should_drain(&full)), IDLE);
    }
}
