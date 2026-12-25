"""Contract checks for schema-12 retry, telemetry overlay, templates, and export."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseSevenContractTests(unittest.TestCase):
    def test_studio_exposes_retry_overlay_templates_and_export_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="node-max-retries"', html)
        self.assertIn('id="node-on-error"', html)
        self.assertIn('id="export-workflow"', html)
        self.assertIn('id="import-workflow"', html)
        self.assertIn('id="run-telemetry-list"', html)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Templates", explorer)
        self.assertIn("Use Template", explorer)
        overlay = (ROOT / "web" / "workflow-resilience.js").read_text()
        self.assertIn("/telemetry", overlay)
        self.assertIn("run-ok", overlay)

    def test_export_import_and_connectors_keep_env_references_only(self):
        source = (ROOT / "src" / "workflow_resilience.rs").read_text()
        self.assertIn("api_key_env", source)
        self.assertIn("reject_secrets", source)
        html = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("sk-", html)


if __name__ == "__main__":
    unittest.main()
