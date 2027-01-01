"""Keep the bounded JMESPath helper in the shared expression contract."""
from pathlib import Path
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase256ContractTests(unittest.TestCase):
    def test_query_is_locked_and_covered_by_the_studio_suite(self):
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
        selected = [package for package in lock["package"] if package["name"] == "jmespath"]
        self.assertEqual([package["version"] for package in selected], ["0.5.0"])
        self.assertIn(selected[0]["checksum"], (ROOT / "audit/licensing/jmespath-dependencies.csv").read_text())
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase256_jmespath_smoke.py", ci)
        self.assertIn("python3 tests/studio_phase109_drag_mapping_smoke.py", ci)

    def test_parity_row_remains_partial(self):
        matrix = (ROOT / "docs/PARITY_MATRIX.md").read_text().splitlines()
        rows = [line for line in matrix if line.startswith("| Expressions, helper methods")]
        self.assertEqual(len(rows), 1)
        self.assertIn("| Partial |", rows[0])
        self.assertIn("tests/studio_phase256_jmespath_smoke.py", rows[0])
