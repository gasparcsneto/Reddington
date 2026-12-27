"""Contract checks for schema-24 cache nodes and the canvas execution profiler."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentySevenContractTests(unittest.TestCase):
    def test_studio_exposes_cache_and_profiler(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-cache-node"', html)
        self.assertIn('data-kind="cache"', html)
        self.assertIn('id="cache-fields"', html)
        self.assertIn("Preview Cache Action", html)
        self.assertIn('id="cache-manager-open"', html)
        self.assertIn("Clear Workspace Cache", html)
        self.assertIn('id="toggle-profiler"', html)
        self.assertIn("⏱ Profiler", html)
        self.assertIn('id="profiler-summary-bar"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Cache Node", editor)
        self.assertIn("Toggle Execution Profiler", editor)
        self.assertIn("Open Workspace Cache", editor)
        self.assertIn("cache-studio.js", editor)
        self.assertIn("cache-manager.js", editor)
        self.assertIn("run-profiler.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Cache / TTL", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/cache-studio.js", server)
        self.assertIn("/cache-manager.js", server)
        self.assertIn("/run-profiler.js", server)
        cache = (ROOT / "src" / "workflow_cache.rs").read_text()
        self.assertIn("workspace_cache", cache)
        self.assertIn("cached-smart-ai-pipeline", cache)
        self.assertIn("get_or_pass", cache)
        self.assertIn("/api/nodes/cache/test", (ROOT / "src" / "workflow_cache_api.rs").read_text())
        self.assertIn("/api/runs/{id}/profile", (ROOT / "src" / "run_profile_api.rs").read_text())

    def test_guide_documents_cache_and_profiler(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Cache Node", guide)
        self.assertIn("schema 24", guide.lower())
        self.assertIn("Cached Smart AI Pipeline", guide)
        self.assertIn("Preview Cache Action", guide)
        self.assertIn("/api/cache", guide)
        self.assertIn("Toggle Execution Profiler", guide)
        self.assertIn("Open Workspace Cache", guide)
        self.assertIn("memorizar resposta", guide)
        self.assertIn("gargalo", guide)


if __name__ == "__main__":
    unittest.main()
