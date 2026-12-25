"""Contract checks for schema-16 crew orchestration and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseEighteenContractTests(unittest.TestCase):
    def test_studio_exposes_crew_node_and_transcript(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-crew-node"', html)
        self.assertIn('data-kind="crew"', html)
        self.assertIn('id="crew-fields"', html)
        self.assertIn('id="crew-transcript-chat"', html)
        self.assertIn('id="crew-transcript-output"', html)
        self.assertIn('id="crew-transcript-replay"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Crew Node", editor)
        self.assertIn("crew-studio.js", editor)
        self.assertIn("add-crew-node", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Crew", palette)
        crew = (ROOT / "web" / "crew-studio.js").read_text()
        self.assertIn("Team Transcript / Handoff Viewer", crew)
        self.assertIn("parallel_merge", crew)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/crew-studio.js", server)
        node = (ROOT / "src" / "workflow_crew.rs").read_text()
        self.assertIn("multi-agent-research-critique-crew", node)
        self.assertIn("step.crew_handoff", node)

    def test_guide_documents_crew_orchestration(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Crew Node", guide)
        self.assertIn("schema 16", guide.lower())
        self.assertIn("Team Transcript", guide)
        self.assertIn("parallel_merge", guide)
        self.assertIn("Multi-Agent Research & Critique Crew", guide)


if __name__ == "__main__":
    unittest.main()
