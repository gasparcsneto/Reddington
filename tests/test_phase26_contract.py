"""Contract checks for schema-23 notify nodes and run comparison."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseTwentySixContractTests(unittest.TestCase):
    def test_studio_exposes_notify_feed_and_run_diff(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="add-notify-node"', html)
        self.assertIn('data-kind="notify"', html)
        self.assertIn('id="notify-fields"', html)
        self.assertIn("Test / Preview Payload", html)
        self.assertIn('id="notifications-open"', html)
        self.assertIn("Notifications Feed", html)
        self.assertIn('id="compare-runs"', html)
        self.assertIn("Visual Run Diff", html)
        self.assertNotIn("sk-", html)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("Insert Notify Node", editor)
        self.assertIn("Open Notifications Feed", editor)
        self.assertIn("Compare Recent Runs", editor)
        self.assertIn("notify-studio.js", editor)
        self.assertIn("notifications-feed.js", editor)
        self.assertIn("run-diff.js", editor)
        palette = (ROOT / "web" / "command-palette.js").read_text()
        self.assertIn("Notify / Alert", palette)
        server = (ROOT / "src" / "main.rs").read_text()
        self.assertIn("/notify-studio.js", server)
        self.assertIn("/notifications-feed.js", server)
        self.assertIn("/run-diff.js", server)
        notify = (ROOT / "src" / "workflow_notify.rs").read_text()
        self.assertIn("webhook_url_env", notify)
        self.assertIn("bot_token_env", notify)
        self.assertIn("alert-triage-automation", notify)
        self.assertIn("/api/nodes/notify/test", (ROOT / "src" / "workflow_notify_api.rs").read_text())
        self.assertIn("/api/runs/compare", (ROOT / "src" / "run_compare_api.rs").read_text())

    def test_guide_documents_notify_and_run_diff(self):
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("Insert Notify Node", guide)
        self.assertIn("schema 23", guide.lower())
        self.assertIn("Alert & Triage Automation", guide)
        self.assertIn("Test / Preview Payload", guide)
        self.assertIn("/api/notifications", guide)
        self.assertIn("Open Notifications Feed", guide)
        self.assertIn("Compare Recent Runs", guide)
        self.assertIn("notificar", guide)
        self.assertIn("webhook_url_env", guide)


if __name__ == "__main__":
    unittest.main()
