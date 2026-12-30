"""Phase 181: a cron line may begin with a seconds field.

The running check is `studio_phase181_cron_seconds_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    """Without spaces and line breaks, so a reformatting does not change what is compared."""
    return "".join(text.split())


def body_of(source, start):
    rest = source[source.index(start):]
    return rest[:rest.index("\n}\n") + 3]


class Phase181ContractTests(unittest.TestCase):
    def test_six_fields_begin_with_the_seconds_and_five_fire_at_second_0(self):
        nodes = read("src/workflow_nodes.rs")
        parse = squash(body_of(nodes, "pub fn parse_schedule("))
        self.assertIn("[second,rest@..]ifrest.len()==5=>(parse_cron_field(second,0,59)?,rest,None),", parse)
        self.assertIn("fiveiffive.len()==5=>(CronField::Value(0),five,None),", parse)
        self.assertIn("_=>returnErr(Error::Invalid(CRON_FORM.into())),", parse)
        # The five fields after it are read as they always were.
        self.assertIn("minute:parse_cron_field(fields[0],0,59)?,hour:parse_cron_field(fields[1],0,23)?,", parse)
        self.assertIn("a cron expression of 5 fields (or 6, with the seconds first)", nodes[nodes.index("pub const CRON_FORM"):][:300])

    def test_a_line_without_seconds_is_looked_for_as_before(self):
        nodes = read("src/workflow_nodes.rs")
        found = squash(body_of(nodes, "fn next_cron_ms("))
        self.assertIn("ifspec.second==CronField::Value(0){returnnext_cron_minute_ms(spec,after_ms);}", found)
        # With seconds: from the minute that may still hold one ahead, the first second at or after the one asked.
        self.assertIn("letstart=after_ms.clamp(-MAX_INSTANT_MS,MAX_INSTANT_MS).saturating_add(1_000).div_euclid(1_000);", found)
        self.assertIn("letmutcursor=(start-60)*1_000;", found)
        self.assertIn("ifletSome(second)=spec.second_from(start-minute.div_euclid(1_000)){returnOk(minute.saturating_add(second*1_000));}", found)
        self.assertIn("cursor=minute;", found)
        # The minute is found by what found it before this phase.
        minute = squash(body_of(nodes, "fn next_cron_minute_ms("))
        self.assertIn("letstart=after_ms.clamp(-MAX_INSTANT_MS,MAX_INSTANT_MS).saturating_add(60_000).div_euclid(60_000)*60;", minute)
        self.assertIn("(from.max(0)..60).find(|second|self.second.matches(*secondasu32))", squash(nodes))

    def test_the_converter_keeps_a_seconds_field_that_is_not_0(self):
        convert = squash(body_of(read("src/n8n_convert.rs"), "fn schedule_expression("))
        zero, six = '["0",rest@..]ifrest.len()==5=>rest.join(""),', '[_,_,_,_,_,_]=>fields.join(""),'
        self.assertIn(zero, convert)
        self.assertIn(six, convert)
        # A leading 0 is dropped before six fields are kept as written.
        self.assertLess(convert.index(zero), convert.index(six))
        self.assertIn("parse_schedule(&expression).is_ok().then_some(expression)", convert)

    def test_the_editor(self):
        page = read("web/index.html")
        field = page[page.index('id="trigger-schedule"'):]
        field = field[:field.index(">")]
        self.assertIn("A cron line may begin with a seconds field: 30 0 9 * * * is 09:00:30 every day.", field)
        # Still the field's hint, after what it said of the jitter.
        self.assertIn(' title="A schedule that repeats may end with jitter: and a length up to 1h,', field)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("seconds field", header)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase181_cron_seconds_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A cron line may begin with a seconds field (Phase 181)", read("CHANGELOG.md"))
        limits = read("docs/RELEASE_READINESS.md")
        section = limits[limits.index("### Limits of a cron line's seconds field (Phase 181)"):limits.index("### Limits of a workflow's own run count (Phase 180)")]
        # What it is not: exact to the second under load, and a full cron dialect.
        self.assertIn("once a second", section)
        self.assertIn("was not measured", section)
        self.assertIn("Phase 235 adds an optional year", " ".join(section.split()))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 181: a cron line may begin with a seconds field"),
                        guide.index("## Phase 180: a workflow's own count of runs that keep their data"))
        matrix = read("docs/PARITY_MATRIX.md").splitlines()
        row = next(line for line in matrix if line.startswith("| Webhook and Schedule options |"))
        # Still partial: what is left of the row's webhook half is written in it.
        self.assertIn("| Partial |", row)
        self.assertIn("Phase 181", row)
        self.assertNotIn("no seconds field", row)
        self.assertIn("Phase 181", next(line for line in matrix if line.startswith("| Schedule formats and job features |")))


if __name__ == "__main__":
    unittest.main()
