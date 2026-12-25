"""Contract checks for Phase 33 Model Arena and workflow tests."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyThreeContractTests(unittest.TestCase):
    def test_studio_exposes_arena_and_workflow_tests(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="model-arena"', html)
        self.assertIn("Run Arena", html)
        self.assertIn("Apply to Canvas Node", (ROOT / "web" / "model-arena.js").read_text())
        self.assertIn("Pick Winner", (ROOT / "web" / "model-arena.js").read_text())
        self.assertIn('id="workflow-tests"', html)
        self.assertIn("Run All Tests", html)
        self.assertIn('id="workflow-tests-pill"', html)
        self.assertIn('id="arena-candidate-list"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("model-arena.js", editor)
        self.assertIn("workflow-tests.js", editor)
        self.assertIn("Open Model Arena", editor)
        self.assertIn("Open Workflow Tests", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Tests", explorer)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/model-arena.js", server)
        self.assertIn("/workflow-tests.js", server)
        self.assertIn("/api/arena/run", (ROOT / "src" / "studio_arena_api.rs").read_text())
        self.assertIn("/api/workflows/{workflow_id}/tests", (ROOT / "src" / "workflow_tests_api.rs").read_text())
        self.assertIn("arena_runs", (ROOT / "src" / "studio_arena.rs").read_text())
        self.assertIn("workflow_tests", (ROOT / "src" / "studio_arena.rs").read_text())

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("/api/arena/run", guide)
        self.assertIn("/api/workflows/{workflow_id}/tests", guide)
        self.assertIn("api_key_env", readme)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
