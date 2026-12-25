"""Contract checks for workflow version history, pinning, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwelveContractTests(unittest.TestCase):
    def test_studio_exposes_version_history_and_pinning(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="version-history"', html)
        self.assertIn('id="version-history-open"', html)
        self.assertIn('id="pin-fields"', html)
        self.assertIn("Pin Last Output", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open Version History", editor)
        self.assertIn("Pin Selected Node Output", editor)
        self.assertIn("Unpin All Nodes", editor)
        self.assertIn("workflow-history.js", editor)
        self.assertIn("node-pinning.js", editor)
        self.assertIn("PIN", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("History", explorer)
        history = (ROOT / "web" / "workflow-history.js").read_text()
        self.assertIn("/versions", history)
        self.assertIn("Restore", history)
        pinning = (ROOT / "web" / "node-pinning.js").read_text()
        self.assertIn("pinLastOutput", pinning)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/workflow-history.js", server)
        self.assertIn("/node-pinning.js", server)
        api = (ROOT / "src" / "workflow_versions_api.rs").read_text()
        self.assertIn("/api/workflows/{id}/versions", api)
        self.assertIn("/diff", api)
        self.assertIn("/restore", api)

    def test_guide_documents_history_and_pinning(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Open Version History", guide)
        self.assertIn("pinned_output", guide)
        self.assertIn("/api/workflows/{id}/versions", guide)
        self.assertIn("Pin Last Output", guide)


if __name__ == "__main__":
    unittest.main()
