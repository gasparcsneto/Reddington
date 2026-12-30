"""Keep the mutating item recovery checks in the hosted qualification."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemHttpRecoveryContract(unittest.TestCase):
    def test_ci_qualifies_mutating_item_recovery(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase216_http_item_recovery_smoke.py", ci)
