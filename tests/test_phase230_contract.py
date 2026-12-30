"""The schedule alias path retains the real browser smoke in CI."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ScheduleFormatsContract(unittest.TestCase):
    def test_browser_smoke_runs_after_install(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        command = "python3 tests/studio_phase230_schedule_formats_smoke.py --browser"
        self.assertEqual(workflow.count(command), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(command))
