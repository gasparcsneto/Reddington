"""Contract checks for the unified Studio command palette and consolidation docs."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTenContractTests(unittest.TestCase):
    def test_studio_exposes_command_palette_and_keyboard_entry(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="command-palette"', html)
        self.assertIn('id="command-palette-trigger"', html)
        self.assertIn('id="command-palette-query"', html)
        self.assertIn('id="command-palette-results"', html)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("ctrlKey", palette)
        self.assertIn("metaKey", palette)
        self.assertIn("Ctrl K", html)
        self.assertIn("ArrowDown", palette)
        self.assertIn("ArrowUp", palette)
        self.assertIn("Escape", palette)
        self.assertIn("mcp_pure", palette)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("command-palette.js", editor)
        self.assertIn("Run Plan Preview", editor)
        self.assertIn("Open Approvals Inbox", editor)
        self.assertIn("Switch View: Split", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("focusItem", explorer)
        live = (ROOT / "web" / "studio-live.js").read_text()
        self.assertIn("openInbox", live)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/command-palette.js", server)

    def test_readme_and_guide_describe_consolidated_studio(self):
        readme = (ROOT / "README.md").read_text()
        self.assertIn("Consolidated Visual Studio (N8N Graph + Cloudroom Chat)", readme)
        self.assertIn("docs/CONSOLIDATION_STUDIO_GUIDE.md", readme)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Command Palette", guide)
        self.assertIn("Ctrl+K", guide)
        html = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("sk-", html)


if __name__ == "__main__":
    unittest.main()
