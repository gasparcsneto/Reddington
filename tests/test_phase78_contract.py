"""Contract checks: schedule time zones, names and shortcuts."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase78ContractTests(unittest.TestCase):
    def test_zone_files_are_read_with_bounds_and_without_a_new_dependency(self):
        zone = read("src/schedule_zone.rs")
        self.assertIn('pub const ZONE_DIR: &str = "/usr/share/zoneinfo";', zone)
        for bound in ("const MAX_NAME: usize = 64;", "const MAX_FILE: u64 = 256 * 1024;",
                      "const MAX_COUNT: usize = 100_000;", "const MAX_CACHED: usize = 64;"):
            self.assertIn(bound, zone)
        # Only a name made of plain parts is joined to the directory, and it is checked first.
        lookup = zone[zone.index("pub fn zone(name: &str)"):zone.index("fn valid_name(")]
        self.assertLess(lookup.index("if !valid_name(name)"), lookup.index("cached(name)"))
        valid = zone[zone.index("fn valid_name("):zone.index("fn cached(")]
        for rule in ("name.len() <= MAX_NAME", "is_ascii_alphabetic()", '!name.starts_with("right/")', "!part.is_empty()",
                     "byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'+')"):
            self.assertIn(rule, valid)
        self.assertEqual(zone.count("ZONE_DIR).join("), 1)
        reader = zone[zone.index("fn read(name: &str)"):zone.index("fn parse_tzif(")]
        self.assertIn("file.take(MAX_FILE + 1)", reader)
        self.assertIn("meta.is_file()", reader)
        # The zone and its directory are not taken from the environment.
        self.assertNotIn("env::var", zone)
        self.assertNotIn("unsafe", zone)
        # No crate was added for it.
        manifest = read("Cargo.toml")
        for crate in ("chrono", "tz", "time =", "jiff"):
            self.assertNotRegex(manifest, rf"(?m)^{re.escape(crate)}")
        self.assertIn("pub mod schedule_zone;", read("src/lib.rs"))

    def test_the_schedule_reads_zone_names_and_shortcuts(self):
        nodes = read("src/workflow_nodes.rs")
        self.assertIn("const MAX_SCHEDULE: usize = 160;", nodes)
        split = nodes[nodes.index("fn split_zone("):nodes.index("const MONTHS")]
        self.assertIn('.strip_prefix("CRON_TZ=")', split)
        self.assertIn('.or_else(|| expression.strip_prefix("TZ="))', split)
        self.assertIn("crate::schedule_zone::zone(name)?", split)
        parse = nodes[nodes.index("pub fn parse_schedule("):nodes.index("fn split_zone(")]
        self.assertIn('"a time zone applies to a cron line, not to an interval"', parse)
        for shortcut in ('"@hourly" => "0 * * * *"', '"@daily" | "@midnight" => "0 0 * * *"', '"@weekly" => "0 0 * * 0"',
                         '"@monthly" => "0 0 1 * *"', '"@yearly" | "@annually" => "0 0 1 1 *"'):
            self.assertIn(shortcut, parse)
        self.assertIn("zone: zone.unwrap_or(Zone::UTC),", parse)
        self.assertIn("named(fields[3], &MONTHS, 1)", parse)
        self.assertIn("parse_cron_weekday(fields[4])", parse)
        weekday = nodes[nodes.index("fn parse_cron_weekday("):nodes.index("fn parse_cron_years(")]
        self.assertIn("named(text, &WEEKDAYS, 0)", weekday)

    def test_the_search_follows_the_clock(self):
        nodes = read("src/workflow_nodes.rs")
        search = nodes[nodes.index("fn next_cron_ms("):nodes.index("const MAX_INSTANT_MS")]
        self.assertIn(".clamp(-MAX_INSTANT_MS, MAX_INSTANT_MS)", search)
        self.assertIn("spec.on_steady_day(days, offset, start)", search)
        self.assertIn("spec.across_a_change(from, to, start)", search)
        change = nodes[nodes.index("fn across_a_change("):nodes.index("fn shown_before(")]
        # A skipped time of day runs at the change; a repeated one only the first time.
        self.assertIn("if offset > before && !self.wild() {", change)
        self.assertIn("(self.wild() || !self.shown_before(begins, offset))", change)

    def test_every_reader_of_a_schedule_goes_through_the_one_parser(self):
        for path in ("src/studio_triggers.rs", "src/workspace_routines.rs", "src/n8n_convert.rs"):
            # `upcoming_fire_ms` (Phase 157) is `next_fire_ms` with a one-shot time that is behind read as none;
            # `upcoming_due_ms` (Phase 179) is that, moved by the line's jitter if it has one.
            self.assertRegex(read(path), r"use crate::workflow_nodes::\{[^}]*(next_fire_ms|parse_schedule|upcoming_fire_ms|upcoming_due_ms)")
        converter = read("src/n8n_convert.rs")
        self.assertIn('let zone = source.pointer("/settings/timezone").and_then(Value::as_str);', converter)
        schedule = converter[converter.index("fn schedule(id: &str"):converter.index("/// The one condition of an If")]
        self.assertIn(".filter(|zoned| parse_schedule(zoned).is_ok());", schedule)
        self.assertIn(".filter(|_| !expression.starts_with('@'))", schedule)

    def test_the_editor_field(self):
        page = read("web/index.html")
        fields = page[page.index('<label id="trigger-timezone-label"'):page.index('<label for="trigger-path">')]
        self.assertIn('id="trigger-timezone" maxlength="64"', fields)
        self.assertIn('<option value="America/Sao_Paulo">', fields)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("trigger-timezone", header)
        editor = read("web/editor.js")
        self.assertIn("function splitScheduleZone(schedule) {", editor)
        store = editor[editor.index("function storeTrigger() {"):]
        store = store[:store.index("\nfunction ")]
        self.assertIn("byId('trigger-timezone-label').hidden = triggerType !== 'schedule'", store)
        self.assertIn("'TZ=' + zone + ' ' + schedule", store)
        self.assertIn("not to an interval", store)
        self.assertIn("'trigger-schedule', 'trigger-timezone',", editor)

    def test_wiring(self):
        self.assertIn("tzdata", read("Dockerfile"))
        self.assertIn("python3 tests/studio_phase78_schedule_zone_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("(Phase 78)", read("CHANGELOG.md"))
        self.assertIn("## Phase 78", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of schedule time zones (Phase 78)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
