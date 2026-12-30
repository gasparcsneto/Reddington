"""The browser dependency is installed before the deactivation smoke."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class DeactivatedItemsContract(unittest.TestCase):
    def test_ci_qualifies_deactivation_after_browser_install(self):
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        install = workflow.index("npx playwright install --with-deps chromium")
        smoke = workflow.index("python3 tests/studio_phase218_disabled_items_smoke.py --browser")
        self.assertLess(install, smoke)
