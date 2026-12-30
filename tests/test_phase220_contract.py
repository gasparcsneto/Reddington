"""Keep the imported Switch smoke in the hosted worker qualification."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class SwitchImportContract(unittest.TestCase):
    def test_real_import_and_run_are_checked_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase220_item_switch_import_smoke.py", ci)
