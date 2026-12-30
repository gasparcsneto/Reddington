"""Keep item transforms and their browser run in phase 0 validation."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemTransformsContract(unittest.TestCase):
    def test_ci_checks_real_worker_and_browser(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase215_item_transforms_smoke.py --browser", workflow)
        self.assertTrue((ROOT / "tests/e2e/phase215_item_transforms.cjs").is_file())
