"""Phase 160: the list of runs is narrowed by the database.

The running check is `studio_phase160_run_history_filters_smoke.py`; this one needs no server.
"""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def squash(text):
    return "".join(text.split())


class Phase160ContractTests(unittest.TestCase):
    def test_every_filter_is_part_of_the_query(self):
        triggers = read("src/studio_triggers.rs")
        history = triggers[triggers.index("pub fn run_history(&self, query: &HistoryQuery)"):triggers.index("pub fn ensure_registered_workflow(")]
        for clause in ("(?2 IS NULL OR r.workflow_id=?2)", "(?3 IS NULL OR COALESCE(r.trigger_source,'manual')=?3)",
                       "(?4 IS NULL OR r.created_ms>=?4)", "(?5 IS NULL OR r.created_ms<?5)", "(?6 IS NULL OR r.id<?6)",
                       "ORDER BY r.id DESC", "LIMIT ?7"):
            self.assertIn(clause, history)
        # Nothing is read in a larger number and thrown away afterwards.
        self.assertNotIn("saturating_mul(4)", history)
        self.assertNotIn(".retain(", history)
        self.assertNotIn(".truncate(", history)

    def test_no_word_of_the_caller_is_written_into_the_statement(self):
        triggers = squash(read("src/studio_triggers.rs"))
        history = triggers[triggers.index("pubfnrun_history(&self,query:&HistoryQuery)"):triggers.index("pubfnensure_registered_workflow(")]
        # The only part that varies is one of three fixed texts.
        self.assertIn('None=>("1",None),Some("failed")=>("r.stateIN(\'dead_letter\',\'cancelled\')",None),'
                      'Some(state)=>("r.state=?8",Some(state.to_owned())),', history)
        self.assertIn("!HISTORY_STATUSES.contains(&status)", history)
        self.assertEqual(history.count("format!("), 2)  # the statement, and the refusal that lists the statuses

    def test_the_drawer_asks_with_the_same_filters(self):
        runtime = read("web/trigger-runtime.js")
        for line in ("if (state.status !== 'all') query.set('status', state.status)",
                     "if (from !== null) query.set('started_after', String(from))",
                     "if (to !== null) query.set('started_before', String(to))",
                     "if (workflow) query.set('workflow_id', workflow)",
                     "if (before) query.set('before', String(before))",
                     "state.older = state.history.length === PAGE"):
            self.assertIn(line, runtime)
        page = read("web/index.html")
        for control in ('id="history-status"', 'id="history-from" type="datetime-local"', 'id="history-to" type="datetime-local"',
                        'id="history-this-workflow"', 'id="history-clear"', 'id="history-older"'):
            self.assertIn(control, page)
        # In the drawer, not in the header.
        header = page[page.index("<header"):page.index("</header>")]
        for added in ("history-status", "history-from", "history-to", "history-this-workflow", "history-clear", "history-older"):
            self.assertNotIn(added, header)

    def test_it_is_documented_and_run_in_ci(self):
        self.assertIn("python3 tests/studio_phase160_run_history_filters_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("### The list of runs, narrowed by the database (Phase 160)", read("CHANGELOG.md"))
        self.assertIn("## Phase 160: the list of runs, narrowed by the database", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Limits of the list of runs (Phase 160)", read("docs/RELEASE_READINESS.md"))


if __name__ == "__main__":
    unittest.main()
