"""Contract checks for schema-20 loop nodes and structured JSON output schemas."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyTwoContractTests(unittest.TestCase):
    def test_studio_exposes_loop_and_output_schema_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-loop-node"', html)
        self.assertIn('data-kind="loop"', html)
        self.assertIn('id="loop-fields"', html)
        self.assertIn('id="loop-items-path"', html)
        self.assertIn('id="output-schema-fields"', html)
        self.assertIn("Structured JSON Output Schema", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Loop Node", editor)
        self.assertIn("loop-studio.js", editor)
        self.assertIn("output-schema.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("For-each / map over items", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/loop-studio.js", server)
        self.assertIn("/output-schema.js", server)
        loop_node = (ROOT / "src" / "workflow_loop.rs").read_text()
        self.assertIn("batch-item-classifier-summarizer-loop", loop_node)
        schema = (ROOT / "src" / "workflow_output_schema.rs").read_text()
        self.assertIn("schema_valid", schema)
        self.assertIn("repair_on_invalid", schema)

    def test_guide_documents_loop_and_output_schema(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Loop Node", guide)
        self.assertIn("schema 20", guide.lower())
        self.assertIn("Batch Item Classifier & Summarizer Loop", guide)
        self.assertIn("output_schema", guide)
        self.assertIn("JSON ✓", guide)
        self.assertIn("para cada item", guide)


if __name__ == "__main__":
    unittest.main()
