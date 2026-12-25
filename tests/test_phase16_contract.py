"""Contract checks for published workflow apps, OpenAI APIs, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseSixteenContractTests(unittest.TestCase):
    def test_studio_exposes_publish_runner_and_openai_routes(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="publish-open"', html)
        self.assertIn('id="publish-workflow"', html)
        self.assertIn('id="chat-open-publish"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Publish Current Workflow", editor)
        self.assertIn("Open Published Apps", editor)
        self.assertIn("published-apps.js", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Published", explorer)
        published = (ROOT / "web" / "published-apps.js").read_text()
        self.assertIn("/api/workflows/", published)
        self.assertIn("/v1/chat/completions", published)
        runner = (ROOT / "web" / "app-runner.js").read_text()
        self.assertIn("/api/run/", runner)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/published-apps.js", server)
        api = (ROOT / "src" / "published_apps_api.rs").read_text()
        self.assertIn("/api/published", api)
        self.assertIn("/api/run/{slug}", api)
        self.assertIn("/v1/chat/completions", api)
        self.assertIn("/v1/models", api)
        self.assertIn("/app/{slug}", api)
        store = (ROOT / "src" / "published_apps.rs").read_text()
        self.assertIn("published_apps", store)
        self.assertIn("auth_env_var", store)

    def test_guide_documents_published_apis(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Publish Current Workflow", guide)
        self.assertIn("/v1/chat/completions", guide)
        self.assertIn("/api/run/{slug}", guide)
        self.assertIn("/app/{slug}", guide)


if __name__ == "__main__":
    unittest.main()
