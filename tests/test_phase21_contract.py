"""Contract checks for schema-19 code nodes and canvas sticky notes."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyOneContractTests(unittest.TestCase):
    def test_studio_exposes_code_and_sticky_note_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-code-node"', html)
        self.assertIn('data-kind="code"', html)
        self.assertIn('id="code-fields"', html)
        self.assertIn('id="code-test-snippet"', html)
        self.assertIn('id="add-sticky-note"', html)
        self.assertIn('id="annotations"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Code Node", editor)
        self.assertIn("Add Sticky Note", editor)
        self.assertIn("code-studio.js", editor)
        self.assertIn("canvas-annotations.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Run a sandboxed Python snippet", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/code-studio.js", server)
        self.assertIn("/canvas-annotations.js", server)
        self.assertIn("/api/nodes/code/test", (ROOT / "src" / "workflow_code_api.rs").read_text())
        node = (ROOT / "src" / "workflow_code.rs").read_text()
        self.assertIn("data-pipeline-code-transform-router", node)
        sandbox = (ROOT / "studio" / "code_sandbox.py").read_text()
        self.assertIn("ALLOWED_IMPORTS", sandbox)
        self.assertIn("startswith(\"__\")", sandbox)
        self.assertIn("BLOCKED_CALLS", sandbox)

    def test_guide_documents_code_nodes_and_sticky_notes(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Code Node", guide)
        self.assertIn("schema 19", guide.lower())
        self.assertIn("/api/nodes/code/test", guide)
        self.assertIn("Data Pipeline: Code Transform → Smart Router", guide)
        self.assertIn("Add Sticky Note", guide)
        self.assertIn("annotations", guide)
        self.assertIn("Test Snippet", guide)


if __name__ == "__main__":
    unittest.main()
