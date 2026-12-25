"""Contract checks for Phase 31 expression picker and dead-letter queue."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyOneContractTests(unittest.TestCase):
    def test_studio_exposes_expression_picker_and_dlq(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="dlq-open"', html)
        self.assertIn("Dead-Letter Queue", html)
        self.assertIn('id="expression-picker"', html)
        self.assertIn("Map Data", html)
        self.assertIn('id="error-workflow-id"', html)
        self.assertIn("Error Fallback Workflow", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("expression-picker.js", editor)
        self.assertIn("dlq-studio.js", editor)
        self.assertIn("Open Dead-Letter Queue", editor)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/expression-picker.js", server)
        self.assertIn("/dlq-studio.js", server)
        self.assertIn("/api/expressions/preview", (ROOT / "src" / "studio_expressions_api.rs").read_text())
        self.assertIn("/api/dlq", (ROOT / "src" / "studio_dlq_api.rs").read_text())
        self.assertIn("dlq_entries", (ROOT / "src" / "studio_dlq.rs").read_text())

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("/api/expressions/preview", guide)
        self.assertIn("/api/dlq", guide)
        self.assertIn("api_key_env", readme)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
