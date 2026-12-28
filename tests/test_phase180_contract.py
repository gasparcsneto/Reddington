"""Phase 180: a workflow's own count of runs that keep their content, as the source says it.

The running checks are `tests/durable/phase180.rs` and `studio_phase180_run_keep_count_smoke.py`.
"""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    text = read(path)
    return text[:text.index("#[cfg(test)]\nmod tests {")] if "#[cfg(test)]\nmod tests {" in text else text


class Phase180ContractTests(unittest.TestCase):
    def test_the_counts_are_two_optional_fields_beside_the_minutes(self):
        keep = code("src/workflow_run_keep.rs")
        self.assertIn("pub const MAX_COUNT: u32 = 100_000;", keep)
        setting = keep[keep.index("pub struct RunKeep {"):keep.index("impl RunKeep {")]
        self.assertEqual(re.findall(r"pub (\w+): Option<u32>", setting),
                         ["success_minutes", "failure_minutes", "success_count", "failure_count"])
        self.assertEqual(setting.count('#[serde(default, skip_serializing_if = "Option::is_none")]'), 4)
        self.assertIn("#[serde(deny_unknown_fields)]\npub struct RunKeep {", keep)
        self.assertIn('"run_keep.{name} must be from 1 to {MAX_COUNT}"', keep)
        self.assertIn("if count.is_some_and(|count| count == 0 || count > MAX_COUNT) {", keep)
        empty = keep[keep.index("pub fn is_empty(&self) -> bool {"):keep.index("pub fn validate(&self)")]
        for field in ("success_minutes", "failure_minutes", "success_count", "failure_count"):
            self.assertIn(f"self.{field}.is_none()", empty)

    def test_a_run_is_over_the_count_of_its_revision_among_runs_that_ended_the_same_way(self):
        keep = code("src/workflow_run_keep.rs")
        oldest = keep[keep.index("const OLDEST_KEPT: &str"):keep.index("fn count_cutoff(")]
        # Of this workflow, ended, the same way; every such run counts, with or without its content.
        self.assertIn("WHERE workflow_id=?1 AND finished_ms IS NOT NULL AND (state='succeeded') = ?2", oldest)
        self.assertIn("ORDER BY finished_ms DESC, id DESC LIMIT 1 OFFSET ?3", oldest)
        self.assertNotIn("run.expired", oldest)
        self.assertNotIn("revision", oldest.split('"SELECT')[1])
        cutoff = keep[keep.index("fn count_cutoff("):keep.index("const STILL_MAY_GO")]
        self.assertIn("let Some(skip) = keep.checked_sub(1) else {", cutoff)
        find = keep[keep.index("pub(crate) fn find("):keep.index("pub(crate) fn take(")]
        # By the revision the run ran with, at whichever of minutes and count is first.
        self.assertIn("(keep.keep_ms(succeeded), keep.keep_count(succeeded)),", find)
        self.assertIn("count_cutoff(connection, workflow, succeeded, count)?", find)
        over = find[find.index("let over = keeps.get(&revision)"):find.index("if !over {")]
        self.assertIn("minutes.is_some_and(|keep| ended.saturating_add(keep) <= now)", over)
        self.assertIn("|| count", over)
        # A run that ended with the oldest kept one is kept with it.
        self.assertIn(".is_some_and(|cutoff| ended < *cutoff)", over)
        self.assertIn("let by_count = cutoffs.values().max().map(|cutoff| cutoff - 1);", find)
        self.assertIn("let Some(upper) = by_minutes.max(by_count) else {", find)

    def test_a_run_over_its_count_goes_the_way_every_other_does(self):
        keep = code("src/workflow_run_keep.rs")
        # The same conditions and the same removal as for minutes: nothing of its own.
        self.assertEqual(keep.count("crate::run_expiry::may_go!()"), 2)
        self.assertEqual(keep.count("crate::run_expiry::remove(connection, *run, now)?;"), 1)
        for word in ("UPDATE ", "DELETE ", "INSERT ", "CREATE "):
            self.assertNotIn(word, keep)
        self.assertNotIn("user_version", keep)

    def test_the_editor_has_the_two_counts_in_the_workflow_settings(self):
        module = read("web/run-limits.js")
        self.assertIn("export const MAX_KEEP_COUNT = 100000", module)
        self.assertIn("{ key: 'success_count', id: 'run-keep-success-count', label: 'Successful runs that keep their data', count: true },", module)
        self.assertIn("{ key: 'failure_count', id: 'run-keep-failure-count', label: 'Failed runs that keep their data', count: true },", module)
        self.assertIn("const most = field.count ? MAX_KEEP_COUNT : MAX_KEEP_MINUTES", module)
        page = read("web/index.html")
        for field in ("run-keep-success-count", "run-keep-failure-count"):
            self.assertIn(f'<input id="{field}" type="number" min="1" max="100000" step="1" inputmode="numeric"', page)
        # Beside the minutes, in the same menu: the header gains nothing.
        self.assertLess(page.index('id="run-keep-failure"'), page.index('id="run-keep-success-count"'))
        self.assertLess(page.index('id="run-keep-failure-count"'), page.index('id="workflow-time-zone"'))

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase180_run_keep_count_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn('#[path = "durable/phase180.rs"]\nmod phase180;', read("tests/durable.rs"))
        self.assertIn("## Phase 180: a workflow's own count of runs that keep their data", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("(Phase 180)", read("CHANGELOG.md"))
        self.assertIn("### Limits of a workflow's own run count (Phase 180)", read("docs/RELEASE_READINESS.md"))
        matrix = read("docs/PARITY_MATRIX.md")
        self.assertIn("Phase 180: a count per workflow", matrix)
        self.assertNotIn("no count per workflow", matrix)


if __name__ == "__main__":
    unittest.main()
