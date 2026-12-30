"""The input mapping acceptance test also runs with a real Chromium drag."""

from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]


class InputMappingContract(unittest.TestCase):
    def test_ci_runs_mapping_in_chromium(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase232_input_mapping_smoke.py --browser"
        self.assertEqual(ci.count(smoke), 1)
        self.assertLess(ci.index("npx playwright install --with-deps chromium"), ci.index(smoke))
