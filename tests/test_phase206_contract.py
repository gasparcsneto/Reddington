from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class ItemLineageContract(unittest.TestCase):
    def test_workflow_opt_in_and_replay_are_covered_by_the_smokes(self):
        steps = {line.strip() for line in (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()}
        smoke = "python3 tests/studio_phase206_item_lineage_smoke.py"
        self.assertIn(smoke, steps)
        self.assertIn(smoke + " --browser", steps)
        self.assertIn('id="workflow-item-mode"', (ROOT / "web/index.html").read_text())
        self.assertIn("| Item model with paired-item lineage | Has |", (ROOT / "docs/PARITY_MATRIX.md").read_text())
