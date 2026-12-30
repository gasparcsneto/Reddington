"""Keep the expanded error path in the normal editor and release checks."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ExpandedErrorsContract(unittest.TestCase):
    def test_legacy_join_output_is_configurable(self):
        page = (ROOT / "web/index.html").read_text()
        editor = (ROOT / "web/editor.js").read_text()
        self.assertIn('<select id="join-legacy-output">', page)
        self.assertIn("node.join_first_produced = true", editor)

    def test_bounded_chain_is_exercised(self):
        ci = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase209_expanded_errors_smoke.py", ci)


if __name__ == "__main__":
    unittest.main()
