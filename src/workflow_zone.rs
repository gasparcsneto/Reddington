//! One time zone for a whole workflow.
//!
//! A workflow may name the zone its clock is read in: `"time_zone":
//! "America/Sao_Paulo"`, or a fixed offset such as `-03:00`. Three things
//! follow it, each only where it was not told its own zone:
//!
//! - a schedule of the workflow's triggers (`0 9 * * *` is nine in the
//!   morning there; a line that starts with `TZ=` keeps its own zone);
//! - `{{$now}}` and `{{$today}}` in any text a step fills in;
//! - a date operation of a `transform` step with no `utc_offset`.
//!
//! A workflow without the setting reads the clock in UTC, as every workflow
//! did before the setting existed.
//!
//! Where the zone comes from differs, and is the same as for the thing it
//! applies to. A schedule keeps the zone its workflow had when its triggers
//! were registered, as it keeps the schedule line itself: the zone is written
//! into the registered line. A step reads the zone of the revision its run
//! was started with, as it reads its nodes from that revision: a revision
//! saved while the run is under way, or before the run is replayed, does not
//! move its clock. What is pinned is the zone, not the instant: `{{$now}}` is
//! the moment the step reads it. Where no run is in hand (the expression
//! preview of a saved workflow) the zone is the newest revision's, the one a
//! run started now would read. The zone travels with the workflow's
//! variables, under a key no variable can have.
//!
//! Nothing is stored for this beyond the workflow document.

use std::borrow::Cow;
use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension};

use crate::model::{Error, Result};
use crate::schedule_zone::Zone;

/// Where the zone travels among a workflow's variables. A variable's key
/// starts with a letter or `_`, so no variable can have this one.
pub const VARS_KEY: &str = "$time_zone";

/// Longer than any zone name in the database.
const MAX_NAME: usize = 64;

/// A zone name or a fixed offset that this host can read.
pub fn validate(name: &str) -> Result<()> {
    if name.is_empty() || name.len() > MAX_NAME || name.trim() != name {
        return Err(Error::Invalid(
            "time_zone must be a zone name such as America/Sao_Paulo or an offset such as -03:00"
                .into(),
        ));
    }
    crate::schedule_zone::zone(name)
        .map(|_| ())
        .map_err(|error| {
            Error::Invalid(format!(
                "time_zone: {}",
                match error {
                    Error::Invalid(reason) => reason,
                    other => other.to_string(),
                }
            ))
        })
}

/// The zone a workflow's variables carry, by name.
pub fn name_in(vars: &BTreeMap<String, String>) -> Option<&str> {
    vars.get(VARS_KEY).map(String::as_str)
}

/// The zone a workflow's variables carry. `vars_for_*` only put in a zone
/// this host can read, so a name that cannot be read here was put in by hand.
pub fn zone_in(vars: &BTreeMap<String, String>) -> Option<Zone> {
    name_in(vars).and_then(|name| crate::schedule_zone::zone(name).ok())
}

/// The zone of the revision a run was started with, and the workflow the run
/// is of: `None` when there is no such run. The revision of a run never
/// changes, so every step of the run, a step resumed later and a replay of
/// the run (which is started with the same revision) read the same zone.
pub fn of_run(connection: &Connection, run_id: i64) -> Result<Option<(String, Option<String>)>> {
    let found: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT r.workflow_id,
                    CASE WHEN instr(v.document, '\"time_zone\"') > 0 THEN v.document END
             FROM runs r JOIN revisions v
               ON v.workflow_id=r.workflow_id AND v.revision=r.revision
             WHERE r.id=?1",
            [run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(found.map(|(workflow_id, document)| (workflow_id, document.and_then(|text| named(&text)))))
}

/// The zone the newest revision of a workflow names: the one a run started
/// now would read. A step of a run does not read this one; see `of_run`.
pub fn newest(connection: &Connection, workflow_id: &str) -> Result<Option<String>> {
    let document: Option<String> = connection
        .query_row(
            "SELECT document FROM revisions
             WHERE workflow_id=?1
               AND revision=(SELECT MAX(revision) FROM revisions WHERE workflow_id=?1)
               AND instr(document, '\"time_zone\"') > 0",
            [workflow_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(document.and_then(|document| named(&document)))
}

/// The zone a workflow document names, read without the rest of it.
pub fn named(document: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(document)
        .ok()?
        .get("time_zone")?
        .as_str()
        .map(str::to_owned)
}

/// Puts the zone of a workflow among its variables. A zone this host cannot
/// read stops the step with the reason, instead of letting it write a time
/// on another clock than the one the workflow asks for.
pub fn carry(vars: &mut BTreeMap<String, String>, zone: Option<String>) -> Result<()> {
    if let Some(zone) = zone {
        validate(&zone)?;
        vars.insert(VARS_KEY.into(), zone);
    }
    Ok(())
}

/// The schedule line a trigger is registered with: the line as written where
/// it names its own zone or follows no clock (`@every`, `interval:`, `in:`), and
/// the line with the workflow's zone before it otherwise.
pub fn scheduled<'a>(expression: &'a str, zone: Option<&str>) -> Cow<'a, str> {
    let written = expression.trim();
    let canonical = crate::schedule_phrases::canonical(written);
    let line = canonical.as_ref();
    let follows_no_clock =
        line.starts_with("@every") || line.starts_with("interval:") || line.starts_with("in:");
    let own_zone = line.starts_with("TZ=")
        || line.starts_with("CRON_TZ=")
        || line
            .strip_prefix("at:")
            .and_then(|instant| instant.trim_start().get(10..))
            .is_some_and(|clock| {
                clock
                    .split_whitespace()
                    .next()
                    .is_some_and(|clock| clock.contains(['Z', 'z', '+', '-']))
            });
    match zone {
        Some(zone) if !follows_no_clock && !own_zone => Cow::Owned(format!("TZ={zone} {written}")),
        _ => Cow::Borrowed(expression),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zone_is_a_name_or_an_offset_this_host_can_read() {
        for good in [
            "UTC",
            "-03:00",
            "+09:00",
            "America/Sao_Paulo",
            "Europe/Lisbon",
        ] {
            assert!(validate(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            " UTC",
            "UTC ",
            "Nowhere/Missing",
            "../etc/passwd",
            "right/UTC",
            "+27:00",
            "América/São_Paulo",
        ] {
            let refused = validate(bad).unwrap_err().to_string();
            assert!(refused.contains("time_zone"), "{bad}: {refused}");
        }
        // Too long is refused for its shape, before the zone database is asked.
        let long = validate(&"A".repeat(MAX_NAME + 1)).unwrap_err().to_string();
        assert!(long.contains("time_zone must be a zone name"), "{long}");
        let unknown = validate(&"A".repeat(MAX_NAME)).unwrap_err().to_string();
        assert!(unknown.contains("time zone database"), "{unknown}");
    }

    #[test]
    fn a_schedule_takes_the_zone_only_where_it_names_none_and_follows_a_clock() {
        let zone = Some("America/Sao_Paulo");
        assert_eq!(
            scheduled("0 9 * * *", zone),
            "TZ=America/Sao_Paulo 0 9 * * *"
        );
        assert_eq!(scheduled("  @daily ", zone), "TZ=America/Sao_Paulo @daily");
        assert_eq!(
            scheduled("at:2027-01-05T09:00", zone),
            "TZ=America/Sao_Paulo at:2027-01-05T09:00"
        );
        for own in ["TZ=UTC 0 9 * * *", "CRON_TZ=Europe/Lisbon 0 9 * * *"] {
            assert_eq!(scheduled(own, zone), own);
        }
        for no_clock in ["@every 15m", "interval:60", "in:30m"] {
            assert_eq!(scheduled(no_clock, zone), no_clock);
        }
        assert_eq!(scheduled("0 9 * * *", None), "0 9 * * *");
        // A jitter is written last and stays there; the line still reads.
        let spread = scheduled("0 9 * * * jitter:5m", zone);
        assert_eq!(spread, "TZ=America/Sao_Paulo 0 9 * * * jitter:5m");
        assert_eq!(
            crate::workflow_nodes::jitter_ms(&spread),
            Some(5 * 60 * 1_000)
        );
        assert!(crate::workflow_nodes::parse_schedule(&spread).is_ok());
        assert_eq!(
            scheduled("@every 15m jitter:30s", zone),
            "@every 15m jitter:30s"
        );
        // Written twice, it is written once.
        let once = scheduled("0 9 * * *", zone).into_owned();
        assert_eq!(scheduled(&once, zone), once);
    }

    #[test]
    fn the_zone_travels_under_a_key_no_variable_can_have() {
        assert!(!crate::workspace_vars::valid_variable_key(VARS_KEY));
        let mut vars = BTreeMap::new();
        carry(&mut vars, None).unwrap();
        assert!(vars.is_empty() && zone_in(&vars).is_none());
        carry(&mut vars, Some("-03:00".into())).unwrap();
        assert_eq!(name_in(&vars), Some("-03:00"));
        assert_eq!(zone_in(&vars), Some(Zone::Fixed(-3 * 3_600)));
        let refused = carry(&mut BTreeMap::new(), Some("Nowhere/Missing".into()));
        assert!(refused.unwrap_err().to_string().contains("time_zone"));
    }

    #[test]
    fn the_zone_is_read_from_a_document_without_the_rest_of_it() {
        assert_eq!(
            named(r#"{"id":"a","time_zone":"Europe/Lisbon","nodes":[]}"#).as_deref(),
            Some("Europe/Lisbon")
        );
        // The words in a node's text are not the setting.
        assert_eq!(
            named(r#"{"id":"a","nodes":[{"text":"\"time_zone\""}]}"#),
            None
        );
        assert_eq!(named(r#"{"time_zone":3}"#), None);
        assert_eq!(named("not json"), None);
    }
}
