"""Calendar cron acceptance exercises the real scheduler and preserved browser editor."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class CalendarCronContract(unittest.TestCase):
    def test_ci_runs_the_advanced_calendar_and_browser_smoke(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        command = "python3 tests/studio_phase235_calendar_cron_smoke.py --browser"
        self.assertEqual(ci.count(command), 1)
        self.assertLess(ci.index("npx playwright install --with-deps chromium"), ci.index(command))
