"""Run actual bounded mutations and their Canvas check after browser setup."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class MutatingItemsContract(unittest.TestCase):
    def test_browser_runs_after_the_driver_install(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        install = ci.index("npx playwright install --with-deps chromium")
        smoke = ci.index("python3 tests/studio_phase219_mutating_items_smoke.py --browser")
        self.assertLess(install, smoke)
