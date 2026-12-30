"""Require the signal-wait browser smoke after installing the driver."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class SignalWaitContract(unittest.TestCase):
    def test_browser_smoke_after_chromium_setup(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase226_signal_wait_smoke.py --browser"
        self.assertEqual(workflow.count(smoke), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(smoke))
