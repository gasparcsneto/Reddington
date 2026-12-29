//! `reddington doctor`: is this installation in order?
//!
//! It answers without a server, from the same environment and the same
//! database the server would start with, and says for each thing it looked
//! at whether it is fine, worth knowing, or broken, and what to do. It is
//! the first thing to run when the server does not start or a step does not
//! work.
//!
//! Three groups, in order:
//!
//! 1. the settings the server reads when it starts and refuses to start
//!    with when they are wrong (workers, sandbox, harnesses, limits; the
//!    address and the members file are added by the command, which knows
//!    them);
//! 2. the database file: whether it is there, which layout it has, and
//!    whether it opens. A file of an older layout is not opened, because
//!    opening is what brings it to the current one, and that is the
//!    server's to do, after a backup;
//! 3. the Studio's own self-check on that database
//!    (`crate::studio_system::self_check`), the same list the System
//!    Health panel shows.
//!
//! Only the names of variables are read and printed, never what they hold.

use crate::sqlite::SqliteStore;
use crate::studio_system::{Level, SelfCheckItem, self_check};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
pub struct Report {
    /// Nothing failed. Warnings do not count against it.
    pub ok: bool,
    pub failed: usize,
    pub warnings: usize,
    pub skipped: usize,
    pub checks: Vec<SelfCheckItem>,
}

pub fn report(checks: Vec<SelfCheckItem>) -> Report {
    let of = |level| checks.iter().filter(|check| check.level == level).count();
    let failed = of(Level::Failed);
    Report {
        ok: failed == 0,
        failed,
        warnings: of(Level::Warning),
        skipped: of(Level::Skipped),
        checks,
    }
}

/// Whether nothing in the report looks like a secret: names of variables
/// are shown, what they hold never is.
pub fn shows_no_secret(report: &Report) -> bool {
    report.checks.iter().all(|check| {
        !crate::model_providers::contains_secret_material(&check.detail)
            && !check
                .fix
                .as_deref()
                .is_some_and(crate::model_providers::contains_secret_material)
    })
}

const BAD_SETTING: &str =
    "correct the variable the message names: the server does not start while it is wrong";

/// One start-up setting: read as the server reads it.
fn setting<T>(
    name: &str,
    read: std::result::Result<T, String>,
    said: impl FnOnce(T) -> String,
) -> SelfCheckItem {
    match read {
        Ok(value) => SelfCheckItem::new(name, Level::Ok, said(value), None),
        Err(message) => SelfCheckItem::new(name, Level::Failed, message, Some(BAD_SETTING)),
    }
}

/// The settings the server refuses to start with when they are wrong, read
/// from this process's environment as the server would read them.
pub fn settings() -> Vec<SelfCheckItem> {
    let mode = std::env::var("REDDINGTON_WORKER");
    let count = crate::queue_workers::parse_worker_count(
        std::env::var("REDDINGTON_WORKERS").ok().as_deref(),
    );
    let workers = match (mode.as_deref(), count) {
        (_, Err(message)) => {
            SelfCheckItem::new("worker_settings", Level::Failed, message, Some(BAD_SETTING))
        }
        (Err(std::env::VarError::NotPresent) | Ok("local"), Ok(count)) => SelfCheckItem::new(
            "worker_settings",
            Level::Ok,
            format!("the server carries out runs itself, {count} at a time"),
            None,
        ),
        (Ok("external"), Ok(_)) => SelfCheckItem::new(
            "worker_settings",
            Level::Warning,
            "REDDINGTON_WORKER=external: the server carries out no run itself",
            Some(
                "keep at least one `reddington worker` process running beside the server, or runs wait",
            ),
        ),
        _ => SelfCheckItem::new(
            "worker_settings",
            Level::Failed,
            "REDDINGTON_WORKER must be local or external",
            Some(BAD_SETTING),
        ),
    };
    let mut checks = vec![workers];
    // The two are read in the order the server reads them; what a session
    // can be given is asked only when both were read.
    let sandbox = crate::sandbox::configure().map(|_| ());
    let harness = crate::harness::configure().map(|_| ());
    let both = sandbox.is_ok() && harness.is_ok();
    checks.push(setting("sandbox_settings", sandbox, |()| {
        "sandbox settings read".into()
    }));
    checks.push(setting("harness_settings", harness, |()| {
        "harness settings read".into()
    }));
    if both {
        checks.push(isolation());
    }
    checks.push(setting(
        "limit_settings",
        crate::ops_guard::configure().map(|_| ()),
        |()| "limits read".into(),
    ));
    checks
}

/// How far apart this process can keep a session, found by trying it, set
/// against what the agent's shell and a harness are set to need. Too little
/// stops no start: the steps that need more are refused when they run.
fn isolation() -> SelfCheckItem {
    let offered = crate::sandbox::offered();
    let short: Vec<String> = [
        crate::sandbox::admits(offered),
        crate::harness::admits(offered),
    ]
    .into_iter()
    .filter_map(|admitted| admitted.err().map(|error| error.to_string()))
    .collect();
    if short.is_empty() {
        return SelfCheckItem::new(
            "session_isolation",
            Level::Ok,
            format!(
                "this process can keep a session apart at level `{}`, which is what the settings ask for or more",
                offered.as_str()
            ),
            None,
        );
    }
    SelfCheckItem::new(
        "session_isolation",
        Level::Warning,
        short.join("; "),
        Some(
            "run the server where it can give that isolation, or let the owner accept less with the variable the message names; until then those steps are refused",
        ),
    )
}

/// What is left out when the database cannot be looked at.
fn not_looked_at(why: &str) -> SelfCheckItem {
    SelfCheckItem::new(
        "studio_self_check",
        Level::Skipped,
        format!("the checks on the database were not made: {why}"),
        None,
    )
}

/// The database file, and the Studio's self-check on it when it is of this
/// binary's layout.
pub fn database(path: &Path) -> Vec<SelfCheckItem> {
    let shown = path.display();
    if !path.exists() {
        return vec![
            SelfCheckItem::new(
                "database_file",
                Level::Warning,
                format!("there is no database at {shown} yet"),
                Some(
                    "start the server once: it creates the database. If one should be there, check REDDINGTON_DB and REDDINGTON_DATA_DIR",
                ),
            ),
            not_looked_at("there is no database yet"),
        ];
    }
    // A plain read of the layout number, which changes nothing in the file.
    let layout = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(
        |connection| connection.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)),
    );
    let current = crate::sqlite::SCHEMA_VERSION;
    let layout = match layout {
        Ok(layout) => layout,
        Err(error) => {
            return vec![
                SelfCheckItem::new(
                    "database_file",
                    Level::Failed,
                    format!("{shown} cannot be read as a database: {error}"),
                    Some(
                        "check that the file is the Studio's database and that this user may read it; otherwise restore a backup",
                    ),
                ),
                not_looked_at("the file cannot be read"),
            ];
        }
    };
    if layout > current {
        return vec![
            SelfCheckItem::new(
                "database_file",
                Level::Failed,
                format!(
                    "{shown} has layout {layout}; this binary reads up to {current}: it was written by a newer Reddington"
                ),
                Some("run the newer binary that wrote it, or restore a backup made with this one"),
            ),
            not_looked_at("the database is newer than this binary"),
        ];
    }
    if layout < current {
        return vec![
            SelfCheckItem::new(
                "database_file",
                Level::Warning,
                format!(
                    "{shown} has layout {layout}; this binary writes {current}. The server brings it up to date when it starts"
                ),
                Some("make a backup first (reddington backup PATH), then start the server"),
            ),
            not_looked_at("the database is of an older layout and is not opened here"),
        ];
    }
    let mut checks = vec![SelfCheckItem::new(
        "database_file",
        Level::Ok,
        format!("{shown}, layout {layout}"),
        None,
    )];
    match SqliteStore::open(path).and_then(|mut store| self_check(&mut store)) {
        Ok(found) => checks.extend(found.checks),
        Err(error) => {
            checks.push(SelfCheckItem::new(
                "database_open",
                Level::Failed,
                format!("the database does not open: {error}"),
                Some("check that the file and its folder can be written by this user; if another process holds it, try again"),
            ));
            checks.push(not_looked_at("the database does not open"));
        }
    }
    checks
}

/// The report as lines for a terminal: one per check, the fix under it.
pub fn lines(report: &Report) -> String {
    let width = report
        .checks
        .iter()
        .map(|check| check.name.len())
        .max()
        .unwrap_or(0);
    let mut text = String::new();
    for check in &report.checks {
        let mark = match check.level {
            Level::Ok => "ok",
            Level::Warning => "WARNING",
            Level::Failed => "FAILED",
            Level::Skipped => "skipped",
        };
        text.push_str(&format!(
            "{mark:<8} {:<width$}  {}\n",
            check.name, check.detail
        ));
        if let Some(fix) = &check.fix {
            text.push_str(&format!("{:<8} {:<width$}  fix: {fix}\n", "", ""));
        }
    }
    let fine = report.checks.len() - report.failed - report.warnings - report.skipped;
    text.push_str(&format!(
        "{} checks: {fine} ok, {} warnings, {} failed, {} skipped\n",
        report.checks.len(),
        report.warnings,
        report.failed,
        report.skipped
    ));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, level: Level, fix: Option<&str>) -> SelfCheckItem {
        SelfCheckItem::new(name, level, format!("{name} seen"), fix)
    }

    #[test]
    fn only_a_failure_makes_the_report_not_ok() {
        let fine = report(vec![
            item("a", Level::Ok, None),
            item("b", Level::Warning, Some("do this")),
            item("c", Level::Skipped, None),
        ]);
        assert!(fine.ok);
        assert_eq!((fine.failed, fine.warnings, fine.skipped), (0, 1, 1));
        assert!(fine.checks.iter().all(|check| check.ok));
        let broken = report(vec![
            item("a", Level::Ok, None),
            item("b", Level::Failed, Some("mend it")),
        ]);
        assert!(!broken.ok);
        assert_eq!((broken.failed, broken.warnings, broken.skipped), (1, 0, 0));
        assert!(!broken.checks[1].ok);
    }

    #[test]
    fn the_lines_name_each_check_its_level_and_its_fix() {
        let text = lines(&report(vec![
            item("first", Level::Ok, None),
            item("second_longer", Level::Warning, Some("do this")),
            item("third", Level::Failed, Some("mend it")),
            item("fourth", Level::Skipped, None),
        ]));
        assert_eq!(
            text,
            "ok       first          first seen\n\
             WARNING  second_longer  second_longer seen\n\
             \x20        \x20              fix: do this\n\
             FAILED   third          third seen\n\
             \x20        \x20              fix: mend it\n\
             skipped  fourth         fourth seen\n\
             4 checks: 1 ok, 1 warnings, 1 failed, 1 skipped\n"
        );
    }

    #[test]
    fn a_database_that_is_not_there_is_not_created() {
        let home = std::env::temp_dir().join(format!("doctor-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("none.sqlite");
        let found = database(&path);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].name.as_str(), found[0].level),
            ("database_file", Level::Warning)
        );
        assert_eq!(
            (found[1].name.as_str(), found[1].level),
            ("studio_self_check", Level::Skipped)
        );
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_database_of_another_layout_is_told_and_left_as_it_is() {
        let home = std::env::temp_dir().join(format!("doctor-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let current = crate::sqlite::SCHEMA_VERSION;
        for (layout, level, said) in [
            (
                current - 1,
                Level::Warning,
                "brings it up to date when it starts",
            ),
            (current + 1, Level::Failed, "written by a newer Reddington"),
        ] {
            let path = home.join(format!("layout-{layout}.sqlite"));
            {
                let connection = Connection::open(&path).unwrap();
                connection
                    .execute_batch(&format!(
                        "CREATE TABLE kept(note TEXT); INSERT INTO kept VALUES ('as it was'); PRAGMA user_version={layout};"
                    ))
                    .unwrap();
            }
            let before = std::fs::read(&path).unwrap();
            let found = database(&path);
            assert_eq!(found.len(), 2, "{found:?}");
            assert_eq!(found[0].level, level, "{found:?}");
            assert!(found[0].detail.contains(said), "{found:?}");
            assert!(
                found[0].detail.contains(&format!("layout {layout}")),
                "{found:?}"
            );
            assert_eq!(found[1].level, Level::Skipped);
            // Not opened, so not migrated: the file is byte for byte the same.
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
        // A file that is no database at all.
        let path = home.join("text.sqlite");
        std::fs::write(
            &path,
            "this is not a database, it is a line of text\n".repeat(40),
        )
        .unwrap();
        let found = database(&path);
        assert_eq!(found[0].level, Level::Failed, "{found:?}");
        assert!(
            found[0].detail.contains("cannot be read as a database"),
            "{found:?}"
        );
        assert_eq!(found[1].level, Level::Skipped);
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_database_of_this_layout_is_opened_and_checked() {
        let home = std::env::temp_dir().join(format!("doctor-whole-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let path = home.join("whole.sqlite");
        drop(SqliteStore::open(&path).unwrap());
        let found = database(&path);
        let names: Vec<&str> = found.iter().map(|check| check.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "database_file",
                "database_read",
                "database_write",
                "database_integrity",
                "database_capacity",
                "starter_templates",
                "node_registry",
                "helper_scripts",
                "model_providers",
                "credential_profiles",
                "dead_letters",
            ]
        );
        assert_eq!(found[0].level, Level::Ok);
        assert!(
            found[0]
                .detail
                .ends_with(&format!("layout {}", crate::sqlite::SCHEMA_VERSION))
        );
        for name in [
            "database_read",
            "database_write",
            "database_integrity",
            "dead_letters",
            "credential_profiles",
        ] {
            let check = found.iter().find(|check| check.name == name).unwrap();
            assert_eq!(check.level, Level::Ok, "{check:?}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }
}
