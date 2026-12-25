"""Contract checks for schema-11 switch/subworkflow nodes and Studio registries."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseSixContractTests(unittest.TestCase):
    def test_schema_eleven_nodes_and_registry_tabs_are_declared_in_studio(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('data-kind="switch"', html)
        self.assertIn('data-kind="subworkflow"', html)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Tools / MCP", explorer)
        self.assertIn("/api/studio-skills", (ROOT / "web" / "skill-registry.js").read_text())
        self.assertIn("/api/mcp-connectors", (ROOT / "web" / "mcp-connectors.js").read_text())

    def test_mcp_connector_registry_keeps_env_references_only(self):
        source = (ROOT / "src" / "mcp_connectors.rs").read_text()
        self.assertIn("api_key_env", source)
        self.assertNotIn("std::env::var(", source)
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn("API key environment variable", html)
        self.assertNotIn("sk-", html)


if __name__ == "__main__":
    unittest.main()
