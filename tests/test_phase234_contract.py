"""Execution metadata is qualified through the shared Studio interface."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class RunMetadataContract(unittest.TestCase):
    def test_ci_runs_metadata_and_restart_acceptance(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        command = "python3 tests/studio_phase234_run_metadata_smoke.py --browser"
        self.assertEqual(workflow.count(command), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(command))

    def test_matrix_cites_the_workflow_and_history_acceptance(self):
        matrix = (ROOT / "docs/PARITY_MATRIX.md").read_text()
        row = next(line for line in matrix.splitlines()
                   if line.startswith("| Custom execution data, execution annotations, time saved |"))
        self.assertIn("| Has |", row)
        self.assertIn("`tests/studio_phase234_run_metadata_smoke.py`", row)
