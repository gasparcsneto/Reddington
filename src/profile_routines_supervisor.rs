//! Local supervision of profile occurrences and same-profile inbox delivery.
use crate::identity::Identity;
use crate::{Store, db, now_ms};
use reddington::model::Result as StoreResult;
use reddington::sqlite::SqliteStore;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

const OPT_IN: &str = "REDDINGTON_ROUTINE_PROFILES";
const MAX_PROFILES: usize = 16;
const BATCH: u32 = 32;
const IDLE: Duration = Duration::from_secs(1);
const DRAIN: Duration = Duration::from_millis(25);
const MAX_RETRY_EXPONENT: u32 = 5;

pub fn load(identity: Option<&Identity>) -> Result<Option<Arc<BTreeSet<String>>>, &'static str> {
    let Some(raw) = std::env::var_os(OPT_IN) else {
        return Ok(None);
    };
    let raw = raw
        .to_str()
        .ok_or("invalid routine profile configuration")?;
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let configured = identity
        .ok_or("routine planning requires authenticated profiles")?
        .configured_profiles();
    Ok(Some(Arc::new(select_profiles(raw, &configured)?)))
}

fn select_profiles(raw: &str, configured: &[&str]) -> Result<BTreeSet<String>, &'static str> {
    let mut profiles = BTreeSet::new();
    for profile in raw.split(',').map(str::trim) {
        if !configured.contains(&profile) || !profiles.insert(profile.to_owned()) {
            return Err("routine profiles must name distinct authenticated profiles");
        }
        if profiles.len() > MAX_PROFILES {
            return Err("routine planning allows at most 16 profiles per process");
        }
    }
    Ok(profiles)
}

fn plan_profile(
    store: &mut SqliteStore,
    profile: &str,
    profiles: &BTreeSet<String>,
    clock: impl Fn() -> i64,
) -> StoreResult<usize> {
    if !store.has_due_routines(profile, profiles, clock())? {
        return Ok(0);
    }
    Ok(store
        .plan_due_routines(profile, profiles, BATCH, || Ok(clock()))?
        .len())
}

fn deliver_profile(
    store: &mut SqliteStore,
    profile: &str,
    profiles: &BTreeSet<String>,
    clock: impl FnOnce() -> i64,
) -> StoreResult<usize> {
    if !store.has_pending_routine_deliveries(profile, profiles)? {
        return Ok(0);
    }
    store.deliver_pending_routine_occurrences(profile, profiles, BATCH, || Ok(clock()))
}

#[derive(Default)]
struct Pass {
    failed: bool,
    full_batch: bool,
}

fn process_profile(
    store: &mut SqliteStore,
    profile: &str,
    profiles: &BTreeSet<String>,
    clock: impl Fn() -> i64,
) -> Pass {
    // Separate transactions let either stage recover without discarding the other's commits.
    let planned = plan_profile(store, profile, profiles, &clock);
    let delivered = deliver_profile(store, profile, profiles, clock);
    Pass {
        failed: planned.is_err() || delivered.is_err(),
        full_batch: planned.is_ok_and(|count| count == BATCH as usize)
            || delivered.is_ok_and(|count| count == BATCH as usize),
    }
}

#[derive(Default)]
struct Cadence {
    consecutive_failures: u32,
}

impl Cadence {
    fn delay(&mut self, failed: bool, full_batch: bool) -> Duration {
        if failed {
            let exponent = self.consecutive_failures.min(MAX_RETRY_EXPONENT);
            self.consecutive_failures = (exponent + 1).min(MAX_RETRY_EXPONENT);
            return Duration::from_millis(250 << exponent);
        }
        self.consecutive_failures = 0;
        if full_batch { DRAIN } else { IDLE }
    }
}

pub async fn run(store: Store, profiles: Arc<BTreeSet<String>>) {
    let mut cadence = Cadence::default();
    loop {
        let mut failed = false;
        let mut full_batch = false;
        for profile in profiles.iter() {
            let profile = profile.clone();
            let allowed = Arc::clone(&profiles);
            match db(store.clone(), move |store| {
                Ok(process_profile(store, &profile, &allowed, now_ms))
            })
            .await
            {
                Ok(outcome) => {
                    failed |= outcome.failed;
                    full_batch |= outcome.full_batch;
                }
                Err(_) => failed = true,
            }
        }
        if failed {
            eprintln!("routine supervisor could not complete a local pass");
        }
        tokio::time::sleep(cadence.delay(failed, full_batch)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reddington::model::Error;
    use reddington::profile_routine_delivery::RoutineDeliveryPolicy;
    use reddington::profile_routines::{
        MissedOccurrencePolicy, RoutineCommand, RoutineDefinition, RoutineHistoryCursors,
        RoutineSchedule,
    };
    use reddington::profile_scope::ProfileScope;
    use reddington::skills::SkillAccess;
    use rusqlite::Connection;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Database(PathBuf);

    impl Database {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "reddington-routines-{}-{nonce}",
                std::process::id()
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> PathBuf {
            self.0.join("routines.sqlite")
        }
    }

    impl Drop for Database {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scope(profile: &str) -> ProfileScope<'_> {
        ProfileScope::new(SkillAccess::Profile(profile), profile, "fixture-member").unwrap()
    }

    fn schedule(store: &mut SqliteStore, profile: &str, key: &str) {
        store
            .create_routine(
                scope(profile),
                key,
                RoutineDefinition {
                    title: "Review".into(),
                    schedule: RoutineSchedule {
                        anchor_ms: 120_000,
                        interval_ms: Some(60_000),
                        grace_ms: 1_000,
                        misfire: MissedOccurrencePolicy::Skip,
                    },
                },
                || Ok(90_000),
            )
            .unwrap();
        store
            .change_routine(scope(profile), key, 1, RoutineCommand::Enable, || {
                Ok(100_000)
            })
            .unwrap();
    }

    fn read_count(path: &Path, profile: &str) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM profile_routine_occurrences o
             JOIN profile_routines r ON r.id=o.routine WHERE r.profile=?1",
                [profile],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn configuration_requires_distinct_authenticated_profiles_and_bounds_each_pass() {
        assert_eq!(
            select_profiles(" beta, alpha ", &["alpha", "beta", "gamma"]).unwrap(),
            BTreeSet::from(["alpha".into(), "beta".into()])
        );
        for invalid in ["beta,beta", "alpha,", "other", ""] {
            assert!(select_profiles(invalid, &["alpha", "beta"]).is_err());
        }
        let configured = (0..=MAX_PROFILES)
            .map(|i| format!("profile{i}"))
            .collect::<Vec<_>>();
        let names = configured.iter().map(String::as_str).collect::<Vec<_>>();
        assert!(select_profiles(&configured.join(","), &names).is_err());
    }

    #[test]
    fn cadence_distinguishes_idle_full_batches_and_bounded_storage_backoff() {
        let mut cadence = Cadence::default();
        assert_eq!(cadence.delay(false, false), IDLE);
        assert_eq!(cadence.delay(false, true), DRAIN);
        let retries = (0..8)
            .map(|_| cadence.delay(true, true).as_millis())
            .collect::<Vec<_>>();
        assert_eq!(
            retries,
            [250, 500, 1_000, 2_000, 4_000, 8_000, 8_000, 8_000]
        );
        assert_eq!(cadence.delay(false, false), IDLE);
        assert_eq!(cadence.delay(true, false), Duration::from_millis(250));
    }

    #[test]
    fn bounded_clocked_pass_fences_profiles_and_uses_no_writer_when_idle() {
        let database = Database::new();
        let path = database.path();
        let mut store = SqliteStore::open(&path).unwrap();
        let profiles = BTreeSet::from(["alpha".into()]);
        for index in 0..33 {
            schedule(&mut store, "alpha", &format!("r{index:02}"));
        }
        schedule(&mut store, "beta", "unlisted");
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(
            plan_profile(&mut store, "alpha", &profiles, || 119_999).unwrap(),
            0
        );
        writer.execute_batch("ROLLBACK").unwrap();
        assert!(matches!(
            plan_profile(&mut store, "beta", &profiles, || 120_000),
            Err(Error::Forbidden)
        ));
        assert_eq!(
            plan_profile(&mut store, "alpha", &profiles, || 120_000).unwrap(),
            32
        );
        assert_eq!(
            plan_profile(&mut store, "alpha", &profiles, || 120_000).unwrap(),
            1
        );
        assert_eq!(
            plan_profile(&mut store, "alpha", &profiles, || 120_000).unwrap(),
            0
        );
        assert_eq!(read_count(&path, "alpha"), 33);
        assert_eq!(read_count(&path, "beta"), 0);
    }

    #[test]
    fn audit_failure_rolls_back_and_restart_reads_committed_cursor() {
        let database = Database::new();
        let path = database.path();
        let profiles = BTreeSet::from(["alpha".into()]);
        let mut store = SqliteStore::open(&path).unwrap();
        schedule(&mut store, "alpha", "review");
        let observer = Connection::open(&path).unwrap();
        observer
            .execute_batch(
                "CREATE TRIGGER fail_scan BEFORE INSERT ON profile_routine_decisions
             BEGIN SELECT RAISE(ABORT,'fixture'); END;",
            )
            .unwrap();
        assert!(matches!(
            plan_profile(&mut store, "alpha", &profiles, || 120_000),
            Err(Error::Storage(_))
        ));
        assert_eq!(read_count(&path, "alpha"), 0);
        drop(store);
        observer.execute_batch("DROP TRIGGER fail_scan").unwrap();
        let mut restarted = SqliteStore::open(&path).unwrap();
        assert_eq!(
            plan_profile(&mut restarted, "alpha", &profiles, || 120_000).unwrap(),
            1
        );
        drop(restarted);
        let mut restarted = SqliteStore::open(&path).unwrap();
        assert_eq!(
            plan_profile(&mut restarted, "alpha", &profiles, || 120_000).unwrap(),
            0
        );
        let snapshot = restarted
            .routine_snapshot(
                scope("alpha"),
                "review",
                RoutineHistoryCursors::default(),
                10,
            )
            .unwrap();
        assert_eq!(snapshot.routine.next_ms, Some(180_000));
        assert_eq!(snapshot.decisions.items.len(), 1);
        assert_eq!(snapshot.occurrences.items[0].scheduled_ms, 120_000);
    }
    #[test]
    fn coupled_pass_keeps_independent_batch_caps_and_releases_idle_writers() {
        let database = Database::new();
        let path = database.path();
        let mut store = SqliteStore::open(&path).unwrap();
        let profiles = BTreeSet::from(["alpha".into()]);
        for index in 0..33 {
            let key = format!("delivery{index:02}");
            schedule(&mut store, "alpha", &key);
            store
                .authorize_routine_delivery(
                    scope("alpha"),
                    &key,
                    0,
                    RoutineDeliveryPolicy::OnTime,
                    || Ok(110_000),
                )
                .unwrap();
        }
        let writer = Connection::open(&path).unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        let idle = process_profile(&mut store, "alpha", &profiles, || 119_999);
        assert!(!idle.failed && !idle.full_batch);
        writer.execute_batch("ROLLBACK").unwrap();

        let first = process_profile(&mut store, "alpha", &profiles, || 120_000);
        assert!(!first.failed && first.full_batch);
        let first_page = store.routine_inbox(scope("alpha"), None, 32).unwrap();
        assert_eq!(first_page.items.len(), 32);
        assert!(first_page.next_after.is_none());
        let second = process_profile(&mut store, "alpha", &profiles, || 120_000);
        assert!(!second.failed && !second.full_batch);
        let first_page = store.routine_inbox(scope("alpha"), None, 32).unwrap();
        let tail = store
            .routine_inbox(scope("alpha"), first_page.next_after, 32)
            .unwrap();
        assert_eq!(tail.items.len(), 1);
        assert_eq!(read_count(&path, "alpha"), 33);
    }

    #[test]
    fn a_capture_failure_preserves_the_ability_to_drain_committed_deliveries() {
        let database = Database::new();
        let path = database.path();
        let mut store = SqliteStore::open(&path).unwrap();
        let profiles = BTreeSet::from(["alpha".into()]);
        schedule(&mut store, "alpha", "review");
        store
            .authorize_routine_delivery(
                scope("alpha"),
                "review",
                0,
                RoutineDeliveryPolicy::OnTime,
                || Ok(110_000),
            )
            .unwrap();
        assert_eq!(
            plan_profile(&mut store, "alpha", &profiles, || 120_000).unwrap(),
            1
        );
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(
            "CREATE TRIGGER broken_capture BEFORE INSERT ON profile_routine_delivery_tickets
             BEGIN SELECT RAISE(ABORT,'capture fixture'); END;",
        )
        .unwrap();
        let outcome = process_profile(&mut store, "alpha", &profiles, || 180_000);
        assert!(outcome.failed && !outcome.full_batch);
        let snapshot = store
            .routine_snapshot(
                scope("alpha"),
                "review",
                RoutineHistoryCursors::default(),
                10,
            )
            .unwrap();
        assert_eq!(snapshot.routine.next_ms, Some(180_000));
        assert_eq!(snapshot.occurrences.items.len(), 1);
        assert_eq!(
            store
                .routine_inbox(scope("alpha"), None, 10)
                .unwrap()
                .items
                .len(),
            1
        );
    }
}
