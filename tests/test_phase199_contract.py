"""Keep browser-local favorites mounted and tested by the two CI jobs."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class WorkflowFavoritesContract(unittest.TestCase):
    def test_asset_and_ci(self):
        server = (ROOT / "src/main.rs").read_text()
        self.assertIn('"/workflow-favorites.js"', server)
        self.assertIn('include_str!("../web/workflow-favorites.js")', server)
        smoke = "python3 tests/studio_phase199_workflow_favorites_smoke.py"
        steps = [line.strip() for line in (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()]
        self.assertIn("node --input-type=module --check < web/workflow-favorites.js", steps)
        self.assertIn(smoke, steps)
        self.assertIn(smoke + " --browser", steps)

    def test_parity_limit(self):
        parity = (ROOT / "docs/PARITY_MATRIX.md").read_text()
        self.assertIn("| Tags, folders, favorites; convert selection to sub-workflow; canvas-only mode | Partial |", parity)
