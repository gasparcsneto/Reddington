"""Contract checks for Phase 30 palette search, system health, and deploy kit."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyContractTests(unittest.TestCase):
    def test_studio_exposes_palette_search_and_health_dashboard(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="node-palette-search"', html)
        self.assertIn("Search Nodes", html)
        self.assertIn('data-palette-category="io"', html)
        self.assertIn("Triggers &amp; I/O", html)
        self.assertIn("AI &amp; Agents", html)
        self.assertIn("Data &amp; Memory", html)
        self.assertIn("Flow &amp; Control", html)
        self.assertIn("Safety &amp; Ops", html)
        self.assertIn('data-kind="data_table"', html)
        self.assertIn('data-kind="web_extract"', html)
        self.assertIn('id="system-health-open"', html)
        self.assertIn("Healthy • 28 Nodes", html)
        self.assertIn("System Health &amp; Readiness", html)
        self.assertIn("Run Self-Check", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open System Health Dashboard", editor)
        self.assertIn("node-palette.js", editor)
        self.assertIn("system-health.js", editor)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/node-palette.js", server)
        self.assertIn("/system-health.js", server)
        self.assertIn("/api/system/health", (ROOT / "src" / "studio_system_api.rs").read_text())
        self.assertIn("/api/system/self-check", (ROOT / "src" / "studio_system_api.rs").read_text())

    def test_docs_and_docker_kit_exist(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("studio_phase: 30", guide)
        self.assertIn("/api/system/health", readme)
        self.assertIn("/api/system/health", guide)
        self.assertIn("Search Nodes", guide)
        self.assertTrue((ROOT / "Dockerfile").is_file())
        self.assertTrue((ROOT / "docker-compose.yml").is_file())
        env_example = (ROOT / ".env.example").read_text()
        self.assertIn("OPENAI_API_KEY=", env_example)
        self.assertIn("ANTHROPIC_API_KEY=", env_example)
        self.assertIn("XAI_API_KEY=", env_example)
        self.assertIn("OLLAMA_BASE_URL=http://localhost:11434", env_example)
        self.assertIn("REDDINGTON_DATA_DIR=./data", env_example)
        self.assertNotIn("sk-", env_example)
        compose = (ROOT / "docker-compose.yml").read_text()
        self.assertIn('profiles: ["local-ai"]', compose)
        self.assertIn("3217:3217", compose)


if __name__ == "__main__":
    unittest.main()
