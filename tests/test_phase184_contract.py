"""Phase 184: how many runs a workspace may start in a calendar month.

The running check is `studio_phase184_month_runs_smoke.py`; this one needs no server.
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


class Phase184ContractTests(unittest.TestCase):
    def test_every_way_of_starting_a_run_is_counted_but_a_sub_workflows(self):
        """A run begins in `seed_run`; whoever calls it either counts the run or is the sub-workflow."""
        callers = {}
        for path in sorted((ROOT / "src").rglob("*.rs")):
            source = path.read_text()
            for name in ("seed_run(", "enqueue_run(", "enqueue_child("):
                found = source.count(name) - source.count("fn " + name)
                if found:
                    callers[(path.name, name)] = found
        self.assertEqual(callers, {
            ("sqlite.rs", "seed_run("): 2,
            ("workflow_checkpoint_resume.rs", "seed_run("): 1,
            ("workflow_partial_run.rs", "seed_run("): 1,
            ("run_history_ops.rs", "seed_run("): 1,
            ("diagnostics.rs", "seed_run("): 1,
            ("sqlite.rs", "enqueue_run("): 1,
            ("workflow_schedule.rs", "enqueue_run("): 1,
            ("workflow_webhook.rs", "enqueue_run("): 1,
            ("workflow_subworkflow.rs", "enqueue_child("): 1,
        })
        rows = sum(path.read_text().count("INSERT INTO runs(") for path in (ROOT / "src").rglob("*.rs"))
        self.assertEqual(rows, 1)
        resume = squash(read("src/workflow_checkpoint_resume.rs"))
        self.assertTrue(resume.index("if!crate::run_month::admit(&tx,&request.workflow_id,now)?{returnErr(refusal(")
                        < resume.index("letnew_run=seed_run("))
        partial = squash(read("src/workflow_partial_run.rs"))
        self.assertLess(partial.index("if!crate::run_month::admit(&tx,&selected.workflow.id,now)?"),
                        partial.index("letrun=seed_run("))
        history = squash(read("src/run_history_ops.rs"))
        self.assertLess(history.index("if!crate::run_month::admit(tx,&request.workflow_id,now)?"),
                        history.index("letreplay=seed_run("))
        diagnostic = squash(read("src/run_history_ops/diagnostics.rs"))
        self.assertLess(diagnostic.index("if!crate::run_month::admit(&tx,&request.workflow_id,now)?"),
                        diagnostic.index("letreplay=seed_run("))

    def test_a_refused_run_is_ended_before_its_steps_are_looked_at(self):
        body = squash(body_of(read("src/sqlite.rs"), "pub(crate) fn enqueue_run("))
        self.assertIn("ifallowed{permission::settle_run(tx,run_id,now)?;}else{crate::run_month::refuse(tx,run_id,now)?;}", body)

    def test_the_integrity_check_reads_one_moment_of_the_database(self):
        body = squash(body_of(read("src/studio_system.rs"), "fn database_integrity("))
        opened = body.index("letmoment=store.connection.unchecked_transaction()?;")
        self.assertTrue(opened < body.index("moment.query_row(\"SELECTCOUNT(*)FROMsqlite_master\"")
                        < body.index("moment.query_row(\"PRAGMAquick_check(1)\""))

    def test_the_studio_shows_and_saves_it(self):
        page = read("web/index.html")
        self.assertIn('<input id="analytics-run-limit" type="number" min="0" max="1000000000" step="1" value="0">', page)
        self.assertIn('id="analytics-run-count"', page)
        script = read("web/studio-analytics.js")
        self.assertIn("monthly_run_limit: Number(document.getElementById('analytics-run-limit')?.value || 0)", script)
        self.assertIn("run_limit_month_runs: 'workspace monthly number of runs',", read("web/run-limits.js"))

    def test_it_is_written_down_and_run_in_ci(self):
        flow = read(".github/workflows/phase-0.yml")
        self.assertIn("python3 tests/studio_phase184_month_runs_smoke.py\n", flow)
        self.assertIn("python3 tests/studio_phase184_month_runs_smoke.py --browser\n", flow)
        self.assertIn("### Limits of the monthly number of runs (Phase 184)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("## Phase 184: a monthly number of runs", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        row = next(line for line in read("docs/PARITY_MATRIX.md").splitlines() if line.startswith("| Execution limits per period"))
        self.assertIn("`src/run_month.rs`", row)


if __name__ == "__main__":
    unittest.main()
