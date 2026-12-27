"""The terminal ACP archive is bounded, typed, and inert."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase120Contract(unittest.TestCase):
    def test_archive_is_transactional_and_fenced(self):
        archive = read("src/harness_event_archive.rs")
        self.assertIn("REFERENCES chat_harness_turns(user_message_id) ON DELETE CASCADE", archive)
        self.assertIn("WHERE t.session_id=?1 AND t.user_message_id=?2", archive)
        self.assertIn("MAX_WINDOWS: usize = 1024", archive)
        self.assertIn("MAX_EVENTS: usize = 128", archive)
        self.assertIn("harness_event_archive::record(tx,", read("src/harness.rs"))
        self.assertIn("harness_event_archive::record(&tx,", read("src/harness_turns.rs"))
        self.assertIn("harness_event_archive::migrate(&tx)?", read("src/sqlite.rs"))

    def test_history_does_not_recreate_live_permissions(self):
        archive = read("src/harness_event_archive.rs")
        self.assertIn('"permission" => Kind::Permission', archive)
        self.assertNotIn("request_id: String", archive)
        self.assertNotIn("delta: String", archive)
        self.assertIn('"/api/chat/sessions/{id}/harness/turns/{user}/events"', read("src/harness_api.rs"))
        self.assertIn("Recorded event metadata", read("web/cloudroom-chat.js"))
        self.assertIn("studio_phase120_harness_archive_smoke.py", read(".github/workflows/phase-0.yml"))
