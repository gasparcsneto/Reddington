//! Pure ordered workflow rules and persistence for a named route.

use crate::model::{Error, Payload, Result, valid_id};
use crate::workflow_conditions::{Port, Predicate};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const IR_VERSION: u32 = 9;
pub(crate) const SCHEMA_VERSION: i64 = 31;
const MAX_ROUTES: usize = 8;

pub(crate) const SCHEMA: &str = "
ALTER TABLE steps ADD COLUMN chosen_route TEXT
    CHECK(chosen_route IS NULL OR (chosen_port IS NULL AND state='succeeded'));
ALTER TABLE workflow_inputs ADD COLUMN source_route TEXT
    CHECK(source_route IS NULL OR source_port='main');
ALTER TABLE events ADD COLUMN route TEXT
    CHECK((kind='step.route_selected')=(route IS NOT NULL));
PRAGMA user_version=31;
";

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub port: String,
    pub predicate: Predicate,
}

pub(crate) fn validate(rules: &[Rule], fallback: &str) -> Result<()> {
    if !(1..=MAX_ROUTES).contains(&rules.len()) {
        return Err(Error::Invalid(
            "switch requires 1 to 8 ordered rules".into(),
        ));
    }
    let mut ports = BTreeSet::new();
    for port in rules
        .iter()
        .map(|rule| rule.port.as_str())
        .chain([fallback])
    {
        if !valid_id(port) || matches!(port, "main" | "true" | "false") || !ports.insert(port) {
            return Err(Error::Invalid(
                "switch requires distinct named routes and fallback".into(),
            ));
        }
    }
    for rule in rules {
        rule.predicate.validate()?;
    }
    Ok(())
}

pub(crate) fn select<'a>(rules: &'a [Rule], fallback: &'a str, input: &Payload) -> &'a str {
    rules
        .iter()
        .find(|rule| rule.predicate.select(input) == Port::True)
        .map_or(fallback, |rule| rule.port.as_str())
}
