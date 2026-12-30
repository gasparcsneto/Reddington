"""Phase 157: a schedule that fires once, and what happens when its time is behind.

The running check is `studio_phase157_one_shot_schedule_smoke.py`; this one needs no server.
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


class Phase157ContractTests(unittest.TestCase):
    def test_the_line_is_read_before_a_cron_line(self):
        nodes = read("src/workflow_nodes.rs")
        parse = body_of(nodes, "pub fn parse_schedule(")
        self.assertIn('expression.strip_prefix("at:")', parse)
        # After the zone is split off, so that a zone applies to it; before the interval and cron forms.
        self.assertLess(parse.index("split_zone(expression)?"), parse.index('strip_prefix("at:")'))
        self.assertLess(parse.index('strip_prefix("at:")'), parse.index('strip_prefix("@every ")'))
        once = squash(body_of(nodes, "fn parse_once("))
        self.assertIn("Some(_)ifhas_offset=>", once)
        self.assertIn("crate::datetime::parse_text(text)", once)
        self.assertIn(".filter(|clock|clock.len()>=6)", once)

    def test_it_fires_once(self):
        nodes = squash(read("src/workflow_nodes.rs"))
        self.assertIn("ScheduleSpec::Once(at)ifat>after_ms=>Ok(at),", nodes)
        self.assertIn("ScheduleSpec::Once(_)=>Err(Error::Invalid(ONCE_PASSED.into())),", nodes)
        upcoming = squash(body_of(read("src/workflow_nodes.rs"), "pub fn upcoming_fire_ms("))
        self.assertIn("Err(_)iffires_once(expression)=>Ok(None),", upcoming)
        self.assertIn("Err(error)iffinite_cron_exhausted(expression,&error)=>Ok(None),Err(error)=>Err(error),", upcoming)

    def test_a_time_behind_is_not_an_error_and_a_waiting_one_is_kept(self):
        triggers = read("src/studio_triggers.rs")
        squashed = squash(triggers)
        self.assertEqual(triggers.count("Some(next_trigger_fire_ms(expr, now)?)"), 0)
        # Through the jitter's reading (Phase 179), which is the same function for a line without one.
        self.assertEqual(squashed.count("matchupcoming_trigger_due_ms("), 2)
        self.assertEqual(squashed.count("expr,now,)?{Some(next)=>Some(next),"), 2)
        self.assertIn("matchjitter_ms(expression){Some(_)=>upcoming_due_ms(key,expression,after_ms),None=>upcoming_trigger_fire_ms(expression,after_ms),}", squashed)
        # Saved again with the same line, a time still waiting to fire stays waiting.
        self.assertIn("ANDenabled=1ANDtrigger_type='schedule'", squashed)
        self.assertIn(".filter(|(line,_)|same_one_shot_schedule(line.as_deref(),expr))", squashed)
        self.assertIn("letsame=current.enabled&&same_one_shot_schedule(current.schedule_expr.as_deref(),expr);one_shot_due(expr,same.then_some(current.next_run_at),now)", squashed)
        self.assertIn("matchkept{Some(due)=>due,", squash(body_of(read("src/workflow_nodes.rs"), "pub fn one_shot_due(")))
        # Fired, it is moved on to nothing, as any schedule without a further time.
        self.assertIn("letnext=next_trigger_due_ms(&key,&expression,now.max(due_at)).ok();", squashed)
        self.assertIn("matchjitter_ms(expression){Some(_)=>next_due_ms(key,expression,after_ms),None=>next_trigger_fire_ms(expression,after_ms),}", squashed)
        self.assertIn('format!("{preview}·nofurtherrun")', squashed)
        routines = squash(body_of(read("src/workspace_routines.rs"), "fn next_due("))
        self.assertIn('upcoming_due_ms(&format!("routine\\n{id}"),expression,now)', routines)
        upcoming = squash(body_of(read("src/workflow_nodes.rs"), "pub fn upcoming_due_ms("))
        self.assertIn("Some(_)=>matchnext_due_ms(key,expression,after_ms){Ok(next)=>Ok(Some(next)),", upcoming)
        self.assertIn("None=>upcoming_fire_ms(expression,after_ms),", upcoming)

    def test_the_editor(self):
        page = read("web/index.html")
        self.assertIn("at:2027-01-05T09:00", page[page.index('id="trigger-schedule"'):][:200])
        editor = read("web/editor.js")
        self.assertIn("A one-shot time has its own offset or the time zone below, not both.", editor)
        self.assertIn("ONCE • ", read("web/trigger-runtime.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase157_one_shot_schedule_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A schedule that fires once (Phase 157)", read("CHANGELOG.md"))
        self.assertIn("## Phase 157: a schedule that fires once", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a schedule that fires once (Phase 157)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("(Phase 157)", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
