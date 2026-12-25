"""Contract checks for schema-21 guardrail nodes and cost/budget tracking."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyThreeContractTests(unittest.TestCase):
    def test_studio_exposes_guardrail_and_budget_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-guardrail-node"', html)
        self.assertIn('data-kind="guardrail"', html)
        self.assertIn('id="guardrail-fields"', html)
        self.assertIn('id="guardrail-test-policy"', html)
        self.assertIn("Test Policy", html)
        self.assertIn("Costs &amp; Budget", html)
        self.assertIn('id="provider-input-cost"', html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Guardrail Node", editor)
        self.assertIn("guardrail-studio.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Policy and PII filter", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/guardrail-studio.js", server)
        self.assertIn("/api/nodes/guardrail/test", (ROOT / "src" / "workflow_guardrail_api.rs").read_text())
        self.assertIn("/api/analytics/costs", (ROOT / "src" / "studio_budget_api.rs").read_text())
        self.assertIn("/api/workspaces/{id}/budget", (ROOT / "src" / "studio_budget_api.rs").read_text())
        guardrail = (ROOT / "src" / "workflow_guardrail.rs").read_text()
        self.assertIn("pii-safe-abliterated-pipeline", guardrail)
        self.assertIn("[REDACTED_EMAIL]", guardrail)
        analytics = (ROOT / "web" / "studio-analytics.js").read_text()
        self.assertIn("/api/analytics/costs", analytics)
        replay = (ROOT / "web" / "run-replay.js").read_text()
        self.assertIn("cost-pill", replay)

    def test_guide_documents_guardrail_and_budget(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Guardrail Node", guide)
        self.assertIn("schema 21", guide.lower())
        self.assertIn("PII-Safe Abliterated Pipeline", guide)
        self.assertIn("Test Policy", guide)
        self.assertIn("/api/analytics/costs", guide)
        self.assertIn("monthly_limit_usd", guide)
        self.assertIn("mascarar", guide)


if __name__ == "__main__":
    unittest.main()
