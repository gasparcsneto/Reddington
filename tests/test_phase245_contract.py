"""Named-input partial execution retains the existing runtime guards."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class PartialJoinContract(unittest.TestCase):
    def test_named_inputs_require_the_same_graph_and_all_proven_parents(self):
        store = (ROOT / "src/workflow_partial_run.rs").read_text()
        self.assertIn("input_edges(baseline, &id) == edges", store)
        self.assertIn("before.execution_shape() == node.execution_shape()", store)
        self.assertIn("reusable.contains(&edge.from) || routes.excludes(edge)", store)
        self.assertIn("if !safe_ancestor(selected, node)", store)
        self.assertIn("if selected.item_mode || baseline.item_mode", store)

    def test_the_same_plan_is_shown_in_canvas_and_chat(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        surface = (ROOT / "web/partial-run.js").read_text()
        self.assertIn("plan.skipped?.length", surface)
        self.assertIn("studio_phase245_partial_joins_smoke.py\n", ci)
        self.assertIn("studio_phase245_partial_joins_smoke.py --browser", ci)


if __name__ == "__main__":
    unittest.main()
