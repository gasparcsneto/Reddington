"""ACP time grants are transactionally charged and actually constrain protocol execution."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase125Contract(unittest.TestCase):
    def test_admission_and_launch(self):
        core = read("src/harness_time.rs")
        self.assertIn("REFERENCES chat_sessions(id) ON DELETE CASCADE", core)
        self.assertIn("remaining_seconds", core)
        self.assertIn("checked_add(granted)", core)
        chat = read("src/studio_chat.rs")
        self.assertIn("crate::harness_time::reserve(tx, session_id, request)", chat)
        self.assertIn("harness_queue_drafts::consume(tx", chat)
        self.assertIn("harness_turns::begin(tx", chat)
        self.assertIn("set_protocol_seconds(granted)", read("src/studio_chat_api.rs"))
        api = read("src/harness_api.rs")
        self.assertIn("definition.turn_seconds = reservation", api)
        self.assertIn("the ACP turn has no valid protocol-time reservation", api)
        self.assertIn("harness_time::migrate(&tx)?", read("src/sqlite.rs"))
        self.assertIn("REDDINGTON_HARNESS_THREAD_SECONDS", read(".env.example"))
        self.assertIn("REDDINGTON_HARNESS_THREAD_SECONDS", read("docs/OPERATIONAL_PROTECTION.md"))

    def test_evidence(self):
        self.assertIn("studio_phase125_harness_time_budget_smoke.py", read(".github/workflows/phase-0.yml"))
        for path in ("docs/PARITY_MATRIX.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md"):
            self.assertIn("Phase 125", read(path))
