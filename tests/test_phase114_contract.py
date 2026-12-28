"""Admission, not a late stream callback, owns ACP thread exclusivity."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


def body(text, begin, end):
    return text[text.index(begin):text.index(end, text.index(begin))]


class Phase114Contract(unittest.TestCase):
    def test_reservation_precedes_user_row_inside_store_lock(self):
        chat = read("src/studio_chat_api.rs")
        admit = body(chat, "async fn admit_user_message", "async fn post_message")
        order = ["db(store, move |store|", "harness_api::running", "store.chat_session",
                 "Turn::claim", "store.insert_chat_message"]
        self.assertEqual([admit.index(x) for x in order], sorted(admit.index(x) for x in order))
        stream = body(chat, "async fn stream_message", "async fn fork_session")
        self.assertIn("crate::spawn_as_caller", stream)
        self.assertLess(stream.index("admit_user_message"), stream.index("spawn_as_caller"))
        self.assertLess(stream.index("store.finish_harness_turn_with_reply"), stream.index("drop(harness)"))
        self.assertLess(stream.index("drop(harness)"), stream.index("token_streams::send_last(&sender, last)"))
        harness = body(read("src/harness_api.rs"), "pub(crate) async fn stream_turn", "async fn list")
        self.assertNotIn("Turn::claim(", harness)
        self.assertIn("reservation.matches", harness)

    def test_mutations_and_maintenance_do_not_race_admission(self):
        chat = read("src/studio_chat_api.rs")
        for begin, end in [("async fn update_session", "async fn delete_session"),
                           ("async fn delete_session", "struct HarnessAdmission")]:
            handler = body(chat, begin, end)
            self.assertLess(handler.index("db("), handler.index("harness_api::busy"))
        harness = read("src/harness_api.rs")
        mode = body(harness, "async fn set_mode", "struct AnswerBody")
        self.assertLess(mode.index("db(store"), mode.index("busy(&id)"))
        self.assertLess(mode.index("busy(&id)"), mode.index("store.set_harness_mode"))
        sandbox = read("src/sandbox_api.rs")
        self.assertGreaterEqual(sandbox.count("harness_api::maintenance("), 2)
        self.assertIn("current != expected", sandbox)

    def test_scope_of_the_phase_is_documented(self):
        self.assertIn("python3 tests/studio_phase114_harness_admission_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("Phase 114", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Phase 114", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))


if __name__ == "__main__":
    unittest.main()
