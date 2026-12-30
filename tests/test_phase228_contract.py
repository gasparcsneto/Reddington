"""Ensure CI runs the mapped-operand smoke after preparing Chromium."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class MappedOperandsContract(unittest.TestCase):
    def test_browser_smoke_runs_after_chromium_install(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        command = "python3 tests/studio_phase228_mapped_operands_smoke.py --browser"
        self.assertEqual(ci.count(command), 1)
        self.assertLess(ci.index("npx playwright install --with-deps chromium"), ci.index(command))
