"""The saved node settings use the shared workflow runtime and CI."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ItemSettingsContract(unittest.TestCase):
    def test_node_editor_publishes_both_options(self):
        page = (ROOT / "web/index.html").read_text()
        editor = (ROOT / "web/editor.js").read_text()
        for field, element in [("execute_once", "node-execute-once"),
                               ("always_output_data", "node-always-output-data")]:
            self.assertIn(f'id="{element}" type="checkbox"', page)
            self.assertIn(f"['{element}', '{field}']", editor)
        workflow = (ROOT / ".github/workflows/phase-0.yml").read_text()
        smoke = "python3 tests/studio_phase207_item_settings_smoke.py"
        self.assertIn(smoke + "\n", workflow)
        self.assertIn(smoke + " --browser", workflow)


if __name__ == "__main__":
    unittest.main()
