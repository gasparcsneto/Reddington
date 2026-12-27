"""Contract checks: date operations in a time zone."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase79ContractTests(unittest.TestCase):
    def test_a_zone_is_read_by_the_one_reader(self):
        transform = read("src/workflow_transform.rs")
        # Validation and execution both go through the schedule's zone reader.
        self.assertIn("self.utc_offset.as_deref().map(crate::schedule_zone::zone)", transform)
        zone_of = transform[transform.index("fn zone_of(binding: &TransformBinding)"):]
        zone_of = zone_of[:zone_of.index("\n}\n")]
        self.assertIn("crate::schedule_zone::zone(name).ok()", zone_of)
        self.assertNotIn("parse_offset", transform)
        self.assertEqual(read("src/datetime.rs").count("use crate::schedule_zone::Zone;"), 1)

    def test_steps_keep_the_zones_clock(self):
        transform = read("src/workflow_transform.rs")
        add = transform[transform.index("TransformOp::DateAdd => {"):transform.index("TransformOp::DateDiff => {")]
        # Since Phase 83 the rule lives in `datetime::add_in`, shared with the
        # `date_add` function of expressions.
        self.assertIn("Some(zone) => crate::datetime::add_in(moment, amount, unit, &zone),", add)
        self.assertIn("None => crate::datetime::add(moment, amount, unit),", add)
        shared = read("src/datetime.rs")
        shared = shared[shared.index("pub fn add_in("):]
        shared = shared[:shared.index("\n}\n")]
        self.assertIn("DateUnit::Second | DateUnit::Minute | DateUnit::Hour => moved.in_zone(zone),", shared)
        self.assertIn("_ => moved.on_clock_of(zone),", shared)
        round_ = transform[transform.index("TransformOp::DateRound => {"):transform.index("TransformOp::Hash => {")]
        self.assertIn("Some(zone) => rounded.on_clock_of(&zone),", round_)
        # Elapsed differences stay unchanged; named calendar differences use the shared clock.
        diff = transform[transform.index("TransformOp::DateDiff => {"):transform.index("TransformOp::DateExtract =>")]
        self.assertNotIn("on_clock_of", diff)
        self.assertIn("Some(zone) => crate::datetime::diff_in(start, end, unit, &zone),", diff)
        self.assertIn("None => crate::datetime::diff(start, end, unit),", diff)
        moment = read("src/datetime.rs")
        settle = moment[moment.index("pub fn on_clock_of(self, zone: &Zone) -> Self {"):moment.index("/// The offset of `zone` at an instant")]
        self.assertIn("let millis = at(first.min(landed));", settle)

    def test_converter_and_editor(self):
        converter = read("src/n8n_convert.rs")
        date = converter[converter.index('"dateTime" => match date_operation(parameters) {'):]
        date = date[:date.index("None => {")]
        self.assertIn('binding["operation"] != json!("date_diff")', date)
        self.assertIn('matches!(binding["unit"].as_str(), Some("month" | "year"))', date)
        self.assertIn("crate::schedule_zone::zone(zone).is_ok()", date)
        self.assertIn('binding["utc_offset"] = json!(zone);', date)
        page = read("web/index.html")
        self.assertIn('<input id="transform-utc-offset" maxlength="64" spellcheck="false" list="trigger-timezones"', page)
        self.assertEqual(page.count('<datalist id="trigger-timezones">'), 1)

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase79_date_zone_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 79)", read("CHANGELOG.md"))
        self.assertIn("## Phase 79", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of date operations in a time zone (Phase 79)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
