"""Plan authoring and actual item execution keep their admission boundary."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemImportContract(unittest.TestCase):
    def test_plan_is_refused_before_the_admission_write(self):
        source = (ROOT / "src/sqlite.rs").read_text().split("pub(crate) fn seed_run(", 1)[1]
        guard = source.index("permission::is_plan(permission::workflow_mode(&selected.workflow))")
        self.assertLess(guard, source.index("INSERT INTO runs"))

    def test_an_item_import_has_a_server_smoke(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        entry = "python3 tests/studio_phase208_item_import_smoke.py"
        self.assertIn(entry + "\n", ci)
        self.assertIn(entry + " --browser", ci)


if __name__ == "__main__":
    unittest.main()
