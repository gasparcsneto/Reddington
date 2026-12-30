"""Contract checks for live webhook/schedule triggers and run history."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentyFourContractTests(unittest.TestCase):
    def test_studio_exposes_trigger_runtime_and_history_panel(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="triggers-history-open"', html)
        self.assertIn('id="triggers-history-panel"', html)
        self.assertIn("Triggers &amp; Run History", html)
        self.assertIn('id="trigger-runtime-fields"', html)
        self.assertIn('id="trigger-sync"', html)
        self.assertIn('id="trigger-test-fire"', html)
        self.assertIn("Publish triggers", html)
        self.assertIn("Unpublish triggers", html)
        self.assertIn("Replay in Canvas", (ROOT / "web" / "trigger-runtime.js").read_text())
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("trigger-runtime.js", editor)
        self.assertIn("Open Triggers & Run History", editor)
        self.assertIn("Register Active Workflow Triggers", editor)
        self.assertIn("WEBHOOK • LIVE", (ROOT / "web" / "trigger-runtime.js").read_text())
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/trigger-runtime.js", server)
        api = (ROOT / "src" / "studio_triggers_api.rs").read_text()
        self.assertIn("/api/triggers", api)
        self.assertIn("/api/webhooks/{*webhook_path}", api)
        self.assertIn("/api/runs/history", api)
        self.assertIn("/api/triggers/tick", api)
        runtime = (ROOT / "src" / "studio_triggers.rs").read_text()
        self.assertIn("trigger_registrations", runtime)
        self.assertIn("trigger_events", runtime)
        self.assertIn("webhook-triage-smart-router", runtime)
        self.assertIn("auth_env_var", runtime)

    def test_guide_documents_live_triggers_and_history(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Live webhook and schedule trigger runtime", guide)
        self.assertIn("/api/webhooks/{path}", guide)
        self.assertIn("/api/runs/history", guide)
        self.assertIn("Webhook Triage & Smart Router", guide)
        self.assertIn("Open Triggers & Run History", guide)
        self.assertIn("agendado", guide)
        self.assertIn("secret_env", guide)


if __name__ == "__main__":
    unittest.main()
