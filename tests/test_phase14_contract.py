"""Contract checks for HTTP/transform nodes, workspace variables, and Studio navigation."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseFourteenContractTests(unittest.TestCase):
    def test_studio_exposes_http_transform_and_variables(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-http-node"', html)
        self.assertIn('data-kind="http"', html)
        self.assertIn('id="add-transform-node"', html)
        self.assertIn('data-kind="transform"', html)
        self.assertIn('id="http-fields"', html)
        self.assertIn('id="transform-fields"', html)
        self.assertIn('id="variables-panel"', html)
        self.assertIn('id="variables-env-status"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Open Variables", editor)
        self.assertIn("workspace-variables.js", editor)
        self.assertIn("add-http-node", editor)
        self.assertIn("add-transform-node", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Variables", explorer)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("HTTP request", palette)
        self.assertIn("Transform", palette)
        variables = (ROOT / "web" / "workspace-variables.js").read_text()
        self.assertIn("/api/variables", variables)
        self.assertIn("/api/variables/env-status", variables)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/workspace-variables.js", server)
        api = (ROOT / "src" / "workspace_vars_api.rs").read_text()
        self.assertIn("/api/variables", api)
        self.assertIn("/api/variables/env-status", api)
        http = (ROOT / "src" / "workflow_http.rs").read_text()
        self.assertIn("auth_env_var", http)
        self.assertIn("allow_private_hosts", http)
        transform = (ROOT / "src" / "workflow_transform.rs").read_text()
        self.assertIn("filter_array", transform)

    def test_guide_documents_http_transform_and_variables(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Open Variables", guide)
        self.assertIn("/api/variables", guide)
        self.assertIn("auth_env_var", guide)
        self.assertIn("schema 14", guide.lower())


if __name__ == "__main__":
    unittest.main()
