"""Contract checks for live SSE events, approvals inbox, and workspace switcher."""

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


class PhaseEightContractTests(unittest.TestCase):
    def test_studio_exposes_live_approvals_and_workspace_controls(self):
        html = (ROOT / "web" / "index.html").read_text()
        self.assertIn('id="workspace-switcher"', html)
        self.assertIn('id="workspace-create"', html)
        self.assertIn('id="toggle-approvals"', html)
        self.assertIn('id="approvals-inbox"', html)
        self.assertIn('id="approvals-badge"', html)
        live = (ROOT / "web" / "studio-live.js").read_text()
        self.assertIn("/api/approvals", live)
        self.assertIn("/api/workspaces", live)
        self.assertIn("Approve & Resume", live)
        self.assertIn("text/event-stream", live)
        editor = (ROOT / "web" / "editor.js").read_text()
        self.assertIn("studio-live.js", editor)
        self.assertIn("watchRun", editor)

    def test_runtime_redacts_live_events_and_seeds_default_workspace(self):
        events = (ROOT / "src" / "run_events.rs").read_text()
        self.assertIn("approval_required", events)
        self.assertIn("[redacted]", events)
        workspaces = (ROOT / "src" / "studio_workspaces.rs").read_text()
        self.assertIn("DEFAULT_WORKSPACE", workspaces)
        self.assertIn("studio_workspaces", workspaces)
        html = (ROOT / "web" / "index.html").read_text()
        self.assertNotIn("sk-", html)


if __name__ == "__main__":
    unittest.main()
