"""Require the item merge browser check in hosted validation."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemMergeContract(unittest.TestCase):
    def test_browser_smoke_runs_after_chromium_setup(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase225_item_merge_smoke.py --browser"
        self.assertEqual(workflow.count(smoke), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(smoke))
