"""Contract checks for schema-25 web_extract nodes and edge-click insert."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyEightContractTests(unittest.TestCase):
    def test_studio_exposes_web_extract_and_edge_insert(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-web-extract-node"', html)
        self.assertIn('data-kind="web_extract"', html)
        self.assertIn('id="web-extract-fields"', html)
        self.assertIn("Test Extract", html)
        self.assertIn("Auto-Ingest to Knowledge Base", html)
        self.assertIn('id="edge-insert-popover"', html)
        self.assertIn("Quick Insert Node", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Add Web Extract Node", editor)
        self.assertIn("web-extract-studio.js", editor)
        self.assertIn("edge-insert.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Web Extract", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/web-extract-studio.js", server)
        self.assertIn("/edge-insert.js", server)
        extract = (ROOT / "src" / "workflow_web_extract.rs").read_text()
        self.assertIn("REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT", extract)
        self.assertIn("web-research-digest-agent", extract)
        self.assertIn("html.parser", (ROOT / "integrations" / "web_extract.py").read_text())
        self.assertIn(
            "/api/nodes/web_extract/test",
            (ROOT / "src" / "workflow_web_extract_api.rs").read_text(),
        )

    def test_guide_documents_web_extract_and_edge_insert(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Add Web Extract Node", guide)
        self.assertIn("schema 25", guide.lower())
        self.assertIn("Web Research & Digest Agent", guide)
        self.assertIn("Test Extract", guide)
        self.assertIn("/api/nodes/web_extract/test", guide)
        self.assertIn("Quick Insert Node", guide)
        self.assertIn("pesquisa web", guide)
        self.assertIn("raspar", guide)


if __name__ == "__main__":
    unittest.main()
