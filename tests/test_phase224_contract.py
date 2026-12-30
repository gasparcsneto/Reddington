"""Require the expression evidence after installing the pinned browser."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ExpressionOperandsContract(unittest.TestCase):
    def test_browser_recipes_run_after_pinned_install(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase224_expression_operands_smoke.py --browser"
        self.assertEqual(workflow.count(smoke), 1)
        self.assertLess(workflow.index("npx playwright install --with-deps chromium"), workflow.index(smoke))
