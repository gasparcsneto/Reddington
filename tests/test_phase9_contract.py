"""Contract checks for schema-13 compare arena, canvas ergonomics, and Studio guide."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseNineContractTests(unittest.TestCase):
    def test_studio_exposes_compare_cards_and_canvas_ergonomics(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('data-kind="compare"', html)
        self.assertIn('id="add-compare-node"', html)
        self.assertIn('id="compare-fields"', html)
        self.assertIn('id="compare-cards-inspector"', html)
        self.assertIn('id="compare-cards-chat"', html)
        self.assertIn('id="auto-layout"', html)
        self.assertIn('id="fit-view"', html)
        self.assertIn('id="canvas-minimap"', html)
        self.assertIn('id="canvas-undo"', html)
        self.assertIn('id="canvas-redo"', html)
        compare = (ROOT / "web" / "model-compare.js").read_text()
        self.assertIn("Pick Winner", compare)
        self.assertIn("/comparisons", compare)
        ergonomics = (ROOT / "web" / "canvas-ergonomics.js").read_text()
        self.assertIn("autoLayout", ergonomics)
        self.assertIn("canvas-minimap", ergonomics)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("model-compare.js", editor)
        self.assertIn("canvas-ergonomics.js", editor)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Schema 1–13", guide)
        self.assertIn("Model Arena", guide)
        self.assertIn("api_key_env", guide)

    def test_runtime_keeps_secret_hygiene_and_schema_thirteen(self):
        source = (ROOT / "src" / "workflow_compare.rs").read_text()
        self.assertIn("schema_version 13", source)
        self.assertIn("api_key_env", source)
        self.assertIn("manual_pick", source)
        html = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("sk-", html)


if __name__ == "__main__":
    unittest.main()
