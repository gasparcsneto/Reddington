"""Durable drafts remain inert until renewed authority; receipt consumes atomically."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase124Contract(unittest.TestCase):
    def test_durable_consent_and_atomic_admission(self):
        core = read("src/harness_queue_drafts.rs")
        for text in ("MAX_PER_THREAD: usize = 8", "MAX_TOTAL: usize = 64 * MAX_PER_THREAD",
                     "REFERENCES chat_sessions(id) ON DELETE CASCADE",
                     "SET state='recovered' WHERE state='live'",
                     "state='recovered'", "AND actor=?3 AND content=?4 AND state='live'",
                     "fingerprint(provider)"):
            self.assertIn(text, core)
        self.assertNotIn("identity::Access", core)
        self.assertNotIn("std::env", core)
        queue = read("src/harness_queue.rs")
        self.assertIn("draft.actor != actor", queue)
        self.assertIn("draft.matches_configuration", queue)
        self.assertIn("store.activate_harness_draft", queue)
        chat = read("src/studio_chat.rs")
        self.assertIn("harness_queue_drafts::consume(tx", chat)
        self.assertIn("harness_turns::begin(tx", chat)
        main = read("src/main.rs")
        self.assertLess(main.index("harness_turns::lock_studio"), main.index("database.recover_harness_drafts"))
        self.assertIn("harness_queue_drafts::migrate(&tx)?", read("src/sqlite.rs"))

    def test_evidence(self):
        self.assertIn("Requeue at end", read("web/cloudroom-chat.js"))
        self.assertIn("studio_phase124_harness_queue_recovery_smoke.py", read(".github/workflows/phase-0.yml"))
        for path in ("docs/PARITY_MATRIX.md", "docs/CONSOLIDATION_STUDIO_GUIDE.md"):
            self.assertIn("Phase 124", read(path))
