"""Contract checks: date functions of expressions in a time zone."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase83ContractTests(unittest.TestCase):
    def test_the_functions_read_a_zone_the_system_knows(self):
        filters = read("src/expression_filters.rs")
        self.assertIn("pub const CATALOG: [Described; 39]", filters)
        self.assertIn('name: "date_in",', filters)
        self.assertIn('"date" | "date_add" | "date_in" => date(&value, args, name),', filters)
        self.assertIn('("date_in", [Value::String(name)]) => {', filters)
        self.assertIn('("date_add", [amount, Value::String(unit), Value::String(name)]) => {', filters)
        self.assertIn("datetime::add_in(moment, amount.as_i64()?, unit, &zone(name)?)?", filters)
        zone = filters[filters.index("fn zone(name: &str)"):]
        zone = zone[:zone.index("\n}\n")]
        # The same reader as schedules and date steps: no second list of zones.
        self.assertIn("crate::schedule_zone::zone(name).ok()", zone)
        self.assertIn("name.len() <= 64", zone)
        # The clock tokens themselves stay in UTC unless the workflow names a zone (Phase 168).
        variables = read("src/workspace_vars.rs")
        clock = variables[variables.index("fn clock(raw: &str, vars: &BTreeMap<String, String>)"):]
        clock = clock[:clock.index("\n}\n")]
        self.assertIn("None => datetime::now(),", clock)
        self.assertIn('"$now" => Some(datetime::to_iso(now())),', clock)
        cargo = read("Cargo.toml")
        for crate in ("chrono", "time =", "tz"):
            self.assertNotIn(f"\n{crate}", cargo)

    def test_the_converter_writes_the_workflows_zone_after_the_clock(self):
        converter = read("src/n8n_convert.rs")
        node = converter[converter.index("fn node(\n    kind: &str,"):converter.index("fn on_the_clock_of(")]
        self.assertIn("&& crate::schedule_zone::zone(zone).is_ok()", node)
        self.assertIn("!zone.contains(['\"', '\\\\', '|', '{', '}'])", node)
        self.assertIn("None => CLOCK_NOTE,", node)
        rewrite = converter[converter.index("fn on_the_clock_of("):]
        rewrite = rewrite[:rewrite.index("\n}\n")]
        self.assertIn("calls < crate::expression_filters::MAX_CALLS", rewrite)
        self.assertIn('token.starts_with("}}") || token.starts_with(" | ")', rewrite)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase83_expression_zone_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 83)", read("CHANGELOG.md"))
        self.assertIn("## Phase 83", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of date functions in a time zone (Phase 83)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
