"""Keep native context evidence in the parity matrix and CI."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class NativeContextContract(unittest.TestCase):
    def test_ci_and_parity(self):
        steps = (ROOT / ".github/workflows/phase-0.yml").read_text().splitlines()
        self.assertIn("python3 tests/studio_phase200_native_context_smoke.py", [line.strip() for line in steps])
        self.assertIn("| Context compression, context engines, prompt caching | Partial |",
                      (ROOT / "docs/PARITY_MATRIX.md").read_text())
