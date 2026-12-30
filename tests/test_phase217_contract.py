"""Keep Switch routing and its Canvas settings in hosted qualification."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemSwitchContract(unittest.TestCase):
    def test_ci_qualifies_item_switch(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        install = ci.index("npx playwright install --with-deps chromium")
        smoke = ci.index("python3 tests/studio_phase217_item_switch_smoke.py --browser")
        self.assertLess(install, smoke)
