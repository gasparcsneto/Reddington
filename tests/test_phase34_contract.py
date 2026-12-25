"""Contract checks for Phase 34 agent traces and workspace audit."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseThirtyFourContractTests(unittest.TestCase):
    def test_studio_exposes_agent_trace_and_audit(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="agent-step-trace-inspector"', html)
        self.assertIn('id="agent-step-trace-replay"', html)
        self.assertIn("Agent Step Trace", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("agent-trace.js", editor)
        self.assertIn("audit-feed.js", editor)
        explorer = (ROOT / "web" / "visual-explorer.js").read_text()
        self.assertIn("Audit", explorer)
        feed = (ROOT / "web" / "audit-feed.js").read_text()
        self.assertIn("Export JSON", feed)
        self.assertIn("Export CSV", feed)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/agent-trace.js", server)
        self.assertIn("/audit-feed.js", server)
        self.assertIn("/api/runs/{id}/agent-steps", (ROOT / "src" / "run_agent_steps_api.rs").read_text())
        self.assertIn("/api/audit", (ROOT / "src" / "studio_audit_api.rs").read_text())
        self.assertIn("run_agent_steps", (ROOT / "src" / "run_agent_steps.rs").read_text())
        self.assertIn("audit_events", (ROOT / "src" / "studio_audit.rs").read_text())

    def test_docs_keep_schema_26_and_secret_hygiene(self):
        readme = (ROOT / "README.md").read_text()
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("schema-26", guide.lower() + readme.lower())
        self.assertIn("/api/runs/{run_id}/agent-steps", guide)
        self.assertIn("/api/audit", guide)
        self.assertNotIn("sk-", readme)


if __name__ == "__main__":
    unittest.main()
