"""Contract checks for schema-18 human input and workflow preflight."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyContractTests(unittest.TestCase):
    def test_studio_exposes_human_input_and_preflight_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-human-input-node"', html)
        self.assertIn('data-kind="human_input"', html)
        self.assertIn('id="human-input-fields"', html)
        self.assertIn('id="human-tasks-inbox-list"', html)
        self.assertIn('id="preflight-open"', html)
        self.assertIn('id="preflight-health"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Human Input Node", editor)
        self.assertIn("Run Workflow Preflight Check", editor)
        self.assertIn("human-input-studio.js", editor)
        self.assertIn("preflight-health.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Human input", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/human-input-studio.js", server)
        self.assertIn("/preflight-health.js", server)
        node = (ROOT / "src" / "workflow_human_input.rs").read_text()
        self.assertIn("human-reviewed-ai-draft-publish", node)
        self.assertIn("waiting_human", node)
        preflight = (ROOT / "src" / "workflow_preflight.rs").read_text()
        self.assertIn("missing_provider", preflight)
        self.assertIn("api_key_env", preflight)

    def test_guide_documents_human_input_and_preflight(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Human Input Node", guide)
        self.assertIn("schema 18", guide.lower())
        self.assertIn("human_input", guide)
        self.assertIn("/api/human-tasks", guide)
        self.assertIn("/api/workflows/preflight", guide)
        self.assertIn("Human-Reviewed AI Draft & Publish", guide)
        self.assertIn("Run Workflow Preflight Check", guide)
        self.assertIn("Jump to Node", guide)


if __name__ == "__main__":
    unittest.main()
