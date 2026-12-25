"""Contract checks for Phase 35 clean N8N-style Studio shell."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyFiveContractTests(unittest.TestCase):
    def test_studio_exposes_clean_n8n_shell(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn("What happens next?", html)
        self.assertIn('id="node-drawer"', html)
        self.assertIn('id="studio-rail"', html)
        self.assertIn('id="node-editor-modal"', html)
        self.assertIn("Back to canvas", html)
        self.assertIn("Execute workflow", html)
        self.assertIn('id="canvas-logs-bar"', html)
        self.assertIn('id="header-overflow-menu"', html)
        self.assertIn('class="masthead n8n-header"', html)
        self.assertIn('id="node-palette-search"', html)
        self.assertIn('id="save"', html)
        self.assertIn('id="run"', html)
        self.assertIn('id="agent-step-trace-inspector"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("n8n-shell.js", editor)
        css = (ROOT / "web" / "n8n-shell.css").read_text()
        self.assertIn("--n8n-coral", css)
        self.assertIn(".studio-rail", css)
        shell = (ROOT / "web" / "n8n-shell.js").read_text()
        self.assertIn("What happens next?", html)
        self.assertIn("/api/expressions/preview", shell)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/n8n-shell.js", server)
        self.assertIn("/n8n-shell.css", server)
        self.assertEqual(
            (ROOT / "src" / "studio_system.rs").read_text().split("STUDIO_PHASE: u32 = ")[1][:2],
            "35",
        )

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("Phase 35", guide)
        self.assertIn("What happens next?", guide)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
