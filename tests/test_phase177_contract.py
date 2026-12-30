"""Phase 177: a schedule that fires once, a length of time after it is set.

The running check is `studio_phase177_relative_schedule_smoke.py`; this one needs no server.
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


class Phase177ContractTests(unittest.TestCase):
    def test_the_line_is_a_length_of_time_and_takes_no_zone(self):
        nodes = read("src/workflow_nodes.rs")
        parse = body_of(nodes, "pub fn parse_schedule(")
        # After the zone is split off, so that a zone before it is seen and refused.
        self.assertLess(parse.index("split_zone(expression)?"), parse.index('strip_prefix("in:")'))
        self.assertLess(parse.index('strip_prefix("in:")'), parse.index('strip_prefix("at:")'))
        squashed = squash(parse)
        self.assertIn('ifletSome(rest)=expression.strip_prefix("in:"){ifzone.is_some(){returnErr(Error::Invalid(', squashed)
        self.assertIn("returnparse_interval(rest.trim()).map(ScheduleSpec::After).map_err(|_|Error::Invalid(AFTER_FORM.into()));", squashed)
        self.assertIn("from 1 second to 365 days", nodes[nodes.index("pub const AFTER_FORM"):][:200])
        zone = squash(body_of(read("src/workflow_zone.rs"), "pub fn scheduled<"))
        self.assertIn('||line.starts_with("in:");', zone)

    def test_it_fires_once_and_has_no_time_of_its_own(self):
        nodes = squash(read("src/workflow_nodes.rs"))
        self.assertIn("ScheduleSpec::After(_)=>Err(Error::Invalid(AFTER_HAS_NO_NEXT.into())),", nodes)
        self.assertIn("matches!(parse_schedule(expression),Ok(ScheduleSpec::Once(_)|ScheduleSpec::After(_)))", nodes)
        due = squash(body_of(read("src/workflow_nodes.rs"), "pub fn one_shot_due("))
        # The same line, kept: as it stands. Otherwise counted from now, and only for a length of time.
        self.assertIn("matchkept{Some(due)=>due,None=>relative_ms(expression).map(|length|now.saturating_add(length)),}", due)

    def test_a_trigger_counts_from_when_the_line_is_set_and_not_from_each_save(self):
        triggers = squash(read("src/studio_triggers.rs"))
        # Registered: what stands for the same line while it is on, if anything does.
        self.assertIn("SELECTschedule_expr,next_run_atFROMtrigger_registrationsWHEREworkspace_id=?1ANDworkflow_id=?2ANDnode_id=?3ANDenabled=1ANDtrigger_type='schedule'", triggers)
        self.assertIn(".filter(|(line,_)|same_one_shot_schedule(line.as_deref(),expr)).map(|(_,next)|next);one_shot_due(expr,kept,now)", triggers)
        # Changed by hand: the same test, on the registration as it was.
        self.assertIn("letsame=current.enabled&&same_one_shot_schedule(current.schedule_expr.as_deref(),expr);one_shot_due(expr,same.then_some(current.next_run_at),now)", triggers)
        self.assertEqual(triggers.count("one_shot_due(expr,"), 2)
        # A fire moves it on to nothing.
        self.assertIn("letnext=next_trigger_due_ms(&key,&expression,now.max(due_at)).ok();", triggers)
        self.assertIn('ifletSome(rest)=expression.strip_prefix("in:"){returnformat!("once,{}afteritwasset",rest.trim());}', triggers)

    def test_a_routine_keeps_its_time_through_a_save_and_a_run_by_hand(self):
        source = read("src/workspace_routines.rs")
        due = squash(body_of(source, "fn next_due("))
        self.assertIn("Noneifrelative_ms(expression).is_some()=>one_shot_due(expression,kept,now),", due)
        squashed = squash(source)
        self.assertIn("next_due(&draft.id,&draft.trigger,draft.enabled,None,now)?", squashed)
        self.assertIn("letsame_line=current.enabled&&draft.trigger.schedule.as_deref().is_some_and(|line|{same_one_shot_schedule(current.trigger.schedule.as_deref(),line)});letkept=same_line.then_some(current.next_ms);", squashed)
        self.assertIn("letkept=current.enabled.then_some(current.next_ms);letnext_ms=next_due(id,&current.trigger,enabled,kept,now)?;", squashed)
        # Its own fire uses the time up; any other run leaves it.
        self.assertIn("next_due(id,&routine.trigger,routine.enabled,Some(None),now).unwrap_or(None)", squashed)
        self.assertIn('letnext=ifsource=="schedule"{current.next_ms}else{next_due(id,&current.trigger,current.enabled,Some(current.next_ms),now,)?};', squashed)
        self.assertEqual(source.count("next_due("), 6)

    def test_the_editor(self):
        page = read("web/index.html")
        self.assertIn("in:30m", page[page.index('id="trigger-schedule"'):][:220])
        editor = read("web/editor.js")
        self.assertIn(r"if (zone && /^in(?:\s|:)/i.test(schedule)) {", editor)
        self.assertIn("not to a length of time such as in:30m", editor)
        self.assertIn("if (expr.startsWith('in:')) return `ONCE • in ${expr.slice(3).trim()}`", read("web/trigger-runtime.js"))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase177_relative_schedule_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A schedule that fires once, a length of time after it is set (Phase 177)", read("CHANGELOG.md"))
        self.assertIn("### Limits of a schedule counted from when it is set (Phase 177)", read("docs/RELEASE_READINESS.md"))
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 177: a schedule that fires once, a length of time after it is set"), guide.index("## Phase 176: several runs are replayed by one call"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Schedule formats and job features |"))
        self.assertIn("Phase 177", row)
        self.assertIn("`in:30m`", row)


if __name__ == "__main__":
    unittest.main()
