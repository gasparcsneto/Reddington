"""Phase 179: a schedule that repeats may be spread with `jitter:`.

The running check is `studio_phase179_schedule_jitter_smoke.py`; this one needs no server.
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


class Phase179ContractTests(unittest.TestCase):
    def test_it_is_read_last_and_only_on_a_line_that_repeats(self):
        nodes = read("src/workflow_nodes.rs")
        parse = body_of(nodes, "pub fn parse_schedule(")
        # Taken off before the zone and the line are read, so no other reader sees it.
        self.assertLess(parse.index("split_jitter(expression)?"), parse.index("split_zone(expression)?"))
        self.assertIn('ifjitter.is_some()&&(expression.starts_with("in:")||expression.starts_with("at:")){returnErr(Error::Invalid(JITTER_ONCE.into()));}',
                      squash(parse))
        split = squash(body_of(nodes, "pub fn split_jitter("))
        self.assertIn('Some((line,last))iflast.starts_with("jitter:")=>', split)
        # Anywhere but last, or twice, it is refused and not read as part of the line.
        self.assertIn('ifline.split_whitespace().any(|word|word.starts_with("jitter:")){returnErr(refused());}', split)
        self.assertIn(".filter(|length|*length<=MAX_JITTER_MS).ok_or_else(refused)?;", split)
        self.assertIn("const MAX_JITTER_MS: i64 = 3_600_000;", nodes)
        self.assertIn("from 1 second to 1 hour", nodes[nodes.index("pub const JITTER_FORM"):][:200])

    def test_the_amount_is_worked_out_from_the_schedule_and_the_time_alone(self):
        offset = squash(body_of(read("src/workflow_nodes.rs"), "pub fn jitter_offset_ms("))
        # The key, a byte that no key ends with a time's bytes across, and the time.
        self.assertIn("hasher.update(key.as_bytes());hasher.update([0]);hasher.update(slot_ms.to_be_bytes());", offset)
        # Whole seconds, from none up to the whole length.
        self.assertIn("letseconds=(jitter_ms/1_000).max(0)asu64;(drawn%(seconds+1))asi64*1_000", offset)
        self.assertNotIn("now", offset)
        self.assertNotIn("random", offset.lower())

    def test_no_time_of_a_cron_line_is_lost(self):
        due = squash(body_of(read("src/workflow_nodes.rs"), "pub fn next_due_ms("))
        self.assertIn("letSome(jitter)=jitterelse{returnnext_fire_ms(line,after_ms);};", due)
        # From one jitter behind to one jitter past the first time ahead, the earliest moved time still ahead.
        self.assertIn("letnext=matchnext_cron_ms(&spec,after_ms){Ok(slot)=>slot,Err(_)ifspec.years.is_some()=>after_ms,Err(error)=>returnErr(error),};", due)
        self.assertIn("letlast=next.saturating_add(jitter);", due)
        self.assertIn("letmutcursor=after_ms.saturating_sub(jitter).saturating_sub(1);", due)
        self.assertIn("ifmoved>after_ms&&due.is_none_or(|found|moved<found){due=Some(moved);}", due)
        self.assertIn("ScheduleSpec::IntervalMs(interval)=>{letslot=after_ms.saturating_add(interval);Ok(slot.saturating_add(jitter_offset_ms(key,slot,jitter)))}", due)

    def test_a_trigger_s_next_run_is_always_set_through_it(self):
        source = read("src/studio_triggers.rs")
        triggers = squash(source)
        # Drawn from the place of the node, which a save does not change; not from the registration's id.
        self.assertIn('fnjitter_key(workspace_id:&str,workflow_id:&str,node_id:&str)->String{format!("trigger\\n{workspace_id}\\n{workflow_id}\\n{node_id}")}',
                      triggers)
        # Registered, changed by hand, moved on by a fire, and moved on with its event.
        self.assertIn("matchupcoming_trigger_due_ms(&jitter_key(workspace_id,&workflow.id,node_id),expr,now,)?", triggers)
        self.assertIn("matchupcoming_trigger_due_ms(&jitter_key(&current.workspace_id,&current.workflow_id,&current.node_id,),expr,now,)?", triggers)
        self.assertIn("letnext=next_trigger_due_ms(&key,&expression,now.max(due_at)).ok();", triggers)
        self.assertIn(".and_then(|expr|next_trigger_due_ms(&key,expr,now).ok());", triggers)
        # No place sets a next run from the line alone any more.
        stores = source[source.index("impl SqliteStore"):source.index("#[cfg(test)]\nmod tests")]
        self.assertNotIn("next_trigger_fire_ms(", stores)
        self.assertNotIn("upcoming_trigger_fire_ms(", stores)
        # An interval with a jitter is read as an interval.
        self.assertIn('let(line,_)=split_jitter(expression)?;ifletSome(rest)=line.strip_prefix("interval:"){', triggers)
        self.assertIn('returnformat!("{},eachtimeupto{length}later",human_schedule(line));', triggers)

    def test_a_routine_draws_from_its_id(self):
        source = read("src/workspace_routines.rs")
        self.assertIn('upcoming_due_ms(&format!("routine\\n{id}"),expression,now)', squash(body_of(source, "fn next_due(")))
        self.assertNotIn("upcoming_fire_ms", source)

    def test_the_editor(self):
        page = read("web/index.html")
        field = page[page.index('id="trigger-schedule"'):]
        field = field[:field.index(">")]
        self.assertIn("jitter:5m", field)
        self.assertIn("up to 1h", field)
        # As the field's hint, which is what a pointer over it shows.
        self.assertIn(' title="A schedule that repeats may end with jitter: and a length up to 1h,', field)
        header = page[page.index("<header"):page.index("</header>")]
        self.assertNotIn("jitter", header)
        runtime = read("web/trigger-runtime.js")
        self.assertIn("const jitter = /\\s+jitter:(\\S+)$/.exec(expr)", runtime)
        self.assertIn("if (jitter) return `${compactSchedule(expr.slice(0, jitter.index))} +≤${jitter[1]}`", runtime)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase179_schedule_jitter_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A schedule that repeats may be spread with `jitter:` (Phase 179)", read("CHANGELOG.md"))
        limits = read("docs/RELEASE_READINESS.md")
        self.assertIn("### Limits of schedule jitter (Phase 179)", limits)
        section = limits[limits.index("### Limits of schedule jitter (Phase 179)"):limits.index("### Limits of the doctor command (Phase 178)")]
        # What it is not is said: not unpredictable, and not measured under load.
        self.assertIn("It spreads load; it hides nothing.", section)
        self.assertIn("not measured on a loaded server", section)
        guide = read("docs/CONSOLIDATION_STUDIO_GUIDE.md")
        self.assertLess(guide.index("## Phase 179: a schedule that repeats may be spread with `jitter:`"),
                        guide.index("## Phase 178: `reddington doctor` says whether an installation is in order"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Schedule formats and job features |"))
        self.assertIn("Phase 179", row)
        self.assertIn("jitter:5m", row)


if __name__ == "__main__":
    unittest.main()
