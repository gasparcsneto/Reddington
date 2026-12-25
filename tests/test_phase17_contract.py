"""Contract checks for workflow generation, visual replay, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseSeventeenContractTests(unittest.TestCase):
    def test_studio_exposes_generator_and_replay(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="generate-open"', html)
        self.assertIn('id="generate-workflow"', html)
        self.assertIn('id="generate-apply"', html)
        self.assertIn('id="replay-bar"', html)
        self.assertIn('id="replay-pin"', html)
        self.assertIn('id="chat-open-generate"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Generate Workflow from Prompt", editor)
        self.assertIn("Replay Last Run", editor)
        self.assertIn("/generate", editor)
        self.assertIn("workflow-generate.js", editor)
        self.assertIn("run-replay.js", editor)
        generate = (ROOT / "web" / "workflow-generate.js").read_text()
        self.assertIn("/api/workflows/generate", generate)
        replay = (ROOT / "web" / "run-replay.js").read_text()
        self.assertIn("/timeline", replay)
        self.assertIn("Pin Step Output", html)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/workflow-generate.js", server)
        self.assertIn("/run-replay.js", server)
        api = (ROOT / "src" / "workflow_generate_api.rs").read_text()
        self.assertIn("/api/workflows/generate", api)
        timeline = (ROOT / "src" / "run_timeline_api.rs").read_text()
        self.assertIn("/api/runs/{id}/timeline", timeline)

    def test_guide_documents_generator_and_replay(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Generate Workflow from Prompt", guide)
        self.assertIn("/api/workflows/generate", guide)
        self.assertIn("/api/runs/{id}/timeline", guide)
        self.assertIn("Replay Last Run", guide)
        self.assertIn("/generate", guide)


if __name__ == "__main__":
    unittest.main()
