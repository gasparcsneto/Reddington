"""Reviewed compaction never rewrites transcript or auto-applies model drafts."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase122Contract(unittest.TestCase):
    def test_anchor_and_fresh_session(self):
        core = read("src/harness_compaction.rs")
        self.assertIn("REFERENCES chat_messages(id) ON DELETE CASCADE", core)
        self.assertIn("latest.as_deref() != Some(through)", core)
        self.assertIn("UPDATE chat_harness_sessions SET acp_session_id=NULL", core)
        self.assertNotIn("DELETE FROM chat_messages", core)
        self.assertIn("harness_compaction::migrate(&tx)?", read("src/sqlite.rs"))
        self.assertIn("harness_prior_messages", read("src/harness_api.rs"))

    def test_draft_is_local_and_reviewed(self):
        api = read("src/harness_api.rs")
        self.assertIn("Locality::Local", api)
        self.assertIn('"applied": false', api)
        self.assertIn("workflow_model::dispatch(&request)", api)
        self.assertIn("Apply reviewed summary", read("web/cloudroom-chat.js"))
        self.assertIn("studio_phase122_harness_compaction_smoke.py", read(".github/workflows/phase-0.yml"))
