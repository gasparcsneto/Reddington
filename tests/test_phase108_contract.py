"""Contract checks: a workflow's own keep time for run data."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def code(path):
    """The module without its unit tests."""
    text = read(path)
    return text[:text.index("#[cfg(test)]\nmod tests {")] if "#[cfg(test)]\nmod tests {" in text else text


class Phase108ContractTests(unittest.TestCase):
    def test_the_setting_is_two_optional_minutes_on_the_workflow(self):
        keep = code("src/workflow_run_keep.rs")
        self.assertIn("pub const MAX_MINUTES: u32 = 5_256_000;", keep)
        setting = keep[keep.index("pub struct RunKeep {"):keep.index("impl RunKeep {")]
        # Phase 180 added the two counts after the two minutes.
        self.assertEqual(re.findall(r"pub (\w+): Option<u32>", setting),
                         ["success_minutes", "failure_minutes", "success_count", "failure_count"])
        self.assertIn("#[serde(deny_unknown_fields)]\npub struct RunKeep {", keep)
        self.assertIn('"run_keep.{name} must be from 1 to {MAX_MINUTES}"', keep)
        model = read("src/model.rs")
        self.assertRegex(model, r'skip_serializing_if = "Option::is_none"\)\]\s*pub run_keep: Option<crate::workflow_run_keep::RunKeep>,')
        self.assertIn("if let Some(keep) = &self.run_keep {\n            keep.validate()?;", model)
        self.assertIn("pub mod workflow_run_keep;", read("src/lib.rs"))

    def test_a_run_goes_the_way_a_run_past_the_instance_keep_time_does(self):
        keep = code("src/workflow_run_keep.rs")
        expiry = code("src/run_expiry.rs")
        # One removal and one set of conditions for both keep times.
        self.assertIn("crate::run_expiry::remove(connection, *run, now)?;", keep)
        self.assertEqual(keep.count("crate::run_expiry::may_go!()"), 2)
        self.assertEqual(expiry.count("crate::run_expiry::may_go!()"), 1)
        self.assertNotIn("UPDATE ", keep)
        self.assertNotIn("DELETE ", keep)
        self.assertNotIn("INSERT ", keep)
        conditions = expiry[expiry.index("macro_rules! may_go {"):expiry.index("pub(crate) use may_go;")]
        for needed in ("e.kind='run.expired'", "c.child_run_id=r.id AND p.finished_ms IS NULL", "r.state<>'dead_letter'"):
            self.assertIn(needed, conditions)
        remove = expiry[expiry.index("pub(crate) fn remove("):]
        self.assertLess(remove.index("for removal in REMOVALS {"), remove.index("event(connection, run, None, EVENT, now)?;"))

    def test_a_run_is_judged_by_its_revision_and_its_state(self):
        keep = code("src/workflow_run_keep.rs")
        candidates = keep[keep.index("const CANDIDATES: &str"):keep.index("const STILL_MAY_GO")]
        self.assertIn("r.workflow_id=?1 AND r.finished_ms IS NOT NULL", candidates)
        self.assertIn("AND (r.state='succeeded') = ?4", candidates)
        self.assertIn("AND r.revision IN (SELECT value FROM json_each(?5))", candidates)
        find = keep[keep.index("pub(crate) fn find("):keep.index("pub(crate) fn take(")]
        self.assertIn("minutes.is_some_and(|keep| ended.saturating_add(keep) <= now)", find)
        # Only the workflow's own field counts, and only one a save would accept.
        refresh = keep[keep.index("pub(crate) fn refresh("):keep.index("const CANDIDATES")]
        self.assertIn('.and_then(|document| document.get("run_keep").cloned())', refresh)
        self.assertIn(".filter(|keep| !keep.is_empty() && keep.validate().is_ok());", refresh)

    def test_the_look_is_outside_the_transaction_and_the_removal_is_checked_inside(self):
        retention = code("src/history_retention.rs")
        outer = retention[retention.index("pub fn purge_history("):retention.index("fn purge_history_in_transaction(")]
        self.assertLess(outer.index("crate::workflow_run_keep::find("), outer.index('execute_batch("BEGIN IMMEDIATE")'))
        # Nothing due and no keep time on the instance: no transaction at all.
        self.assertLess(outer.index("if policy.is_off() && found.as_ref().is_none_or(|found| found.due.is_empty()) {"),
                        outer.index('execute_batch("BEGIN IMMEDIATE")'))
        # What the look learned is kept only once its runs are taken.
        self.assertLess(outer.index('execute_batch("COMMIT")'), outer.rindex("self.workflow_run_keep = found.next;"))
        inner = retention[retention.index("fn purge_history_in_transaction("):]
        # After the instance's pass, before the audit entries, in the same transaction.
        self.assertLess(inner.index("crate::run_expiry::expire("), inner.index("crate::workflow_run_keep::take("))
        self.assertLess(inner.index("crate::workflow_run_keep::take("), inner.index("self.record_audit("))
        self.assertIn('metadata["runs_by_workflow_setting"] = json!(runs);', inner)
        take = code("src/workflow_run_keep.rs")
        take = take[take.index("pub(crate) fn take("):]
        self.assertLess(take.index(".prepare_cached(STILL_MAY_GO)?"), take.index("crate::run_expiry::remove("))
        # The janitor makes the pass whether or not the instance has a keep time.
        janitor = read("src/token_streams.rs")
        self.assertNotIn("if !policy.is_off() {", janitor)

    def test_the_editor_the_import_the_documents_and_ci(self):
        page = read("web/index.html")
        for field in ("run-keep-success", "run-keep-failure"):
            self.assertIn(f'<input id="{field}" type="number" min="1" max="5256000" step="1"', page)
        self.assertLess(page.index('id="run-limit-seconds"'), page.index('id="run-keep-success"'))
        self.assertLess(page.index('id="run-keep-failure"'), page.index('id="version-note"'))
        module = read("web/run-limits.js")
        self.assertIn("{ key: 'success_minutes', id: 'run-keep-success', label: 'Keep run data after success' },", module)
        self.assertIn("export const MAX_KEEP_MINUTES = 5256000", module)
        self.assertIn("else delete workflow.run_keep", module)
        converter = read("src/n8n_convert.rs")
        self.assertIn('("saveDataSuccessExecution", "success_minutes"),', converter)
        self.assertIn('("saveDataErrorExecution", "failure_minutes"),', converter)
        self.assertIn("python3 tests/studio_phase108_workflow_run_keep_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### A workflow's own keep time for run data (Phase 108)", read("CHANGELOG.md"))
        self.assertIn("## Phase 108: a workflow's own keep time for run data", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of a workflow's keep time (Phase 108)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("Phase 108: `run_keep` per workflow", read("docs/PARITY_MATRIX.md"))


if __name__ == "__main__":
    unittest.main()
