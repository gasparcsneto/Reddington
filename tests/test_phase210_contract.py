"""The executor and CI retain the item-template boundary."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemTemplateContract(unittest.TestCase):
    def test_template_uses_the_item_envelope(self):
        source = (ROOT / "src/workflow_transform.rs").read_text()
        self.assertIn("if claim.item_mode {", source)
        self.assertIn("workflow_items::transform(&claim.input", source)

    def test_server_routes_are_in_ci(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase210_item_template_smoke.py", ci)
        self.assertIn("python3 tests/studio_phase208_item_import_smoke.py --browser", ci)


if __name__ == "__main__":
    unittest.main()
