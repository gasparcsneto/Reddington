"""Run item wait and restart checks after the pinned browser setup."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemWaitContract(unittest.TestCase):
    def test_workflow_runs_the_item_wait_browser_smoke(self):
        pipeline = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase227_item_wait_smoke.py --browser"
        self.assertEqual(pipeline.count(smoke), 1)
        self.assertLess(pipeline.index("npx playwright install --with-deps chromium"), pipeline.index(smoke))
