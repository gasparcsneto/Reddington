"""Contracts for the recorded route in scalar partial execution."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class RoutedPartialContract(unittest.TestCase):
    def test_route_and_output_share_the_restore_transaction(self):
        store = (ROOT / "src/workflow_partial_run.rs").read_text()
        resume = (ROOT / "src/workflow_checkpoint_resume.rs").read_text()
        self.assertIn("COALESCE(s.chosen_branch,s.chosen_port)", store)
        self.assertIn("outside_recorded_route(&target_edges, &chosen)", store)
        self.assertIn("chosen_branch=?4", resume)
        self.assertIn("workflow_join::resolve(tx, new_run, &id, selected, now)?", resume)
        self.assertIn("if !planned.preview.blocked.is_empty()", store)

    def test_new_and_prior_browser_paths_are_covered(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("tests/studio_phase238_partial_run_smoke.py --browser", ci)
        self.assertIn("tests/studio_phase242_routed_partial_runs_smoke.py --browser", ci)


if __name__ == "__main__":
    unittest.main()
