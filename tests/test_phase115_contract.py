"""A durable receipt is only a record of an actual streamed ACP attempt."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase115Contract(unittest.TestCase):
    def test_receipts_share_message_transactions_and_recover_only_on_server(self):
        chat = read("src/studio_chat.rs")
        self.assertIn("crate::harness_turns::begin(tx,", chat)
        self.assertLess(chat.index("receipt(&tx, &id, now)?"), chat.index("tx.commit()?", chat.index("receipt(&tx, &id, now)?")))
        harness = read("src/harness.rs")
        self.assertIn("crate::harness_turns::finish(tx,", harness)
        main = read("src/main.rs")
        self.assertGreater(main.index("database.interrupt_harness_turns(now_ms())?"), main.index("let listener = tokio::net::TcpListener::bind"))
        self.assertNotIn("interrupt_harness_turns(", read("src/sqlite.rs"))
        self.assertGreater(main.index("harness_turns::lock_studio"), main.index("if worker_only {"))
        self.assertLess(main.index("harness_turns::lock_studio"), main.index("database.interrupt_harness_turns(now_ms())?"))
        self.assertIn("crate::harness_turns::migrate(&tx)?", read("src/sqlite.rs"))
        receipts = read("src/harness_turns.rs")
        self.assertIn("WHERE state='running'", receipts)
        self.assertIn("acp_session_id=NULL", receipts)
        self.assertIn("REFERENCES chat_messages(id) ON DELETE CASCADE", receipts)

    def test_no_claim_of_detached_execution_or_new_external_service(self):
        self.assertIn("sender.closed()", read("src/harness_api.rs"))
        self.assertIn("Phase 115", read("docs/PARITY_MATRIX.md"))
        self.assertIn("Phase 115", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("python3 tests/studio_phase115_harness_receipts_smoke.py", read(".github/workflows/phase-0.yml"))


if __name__ == "__main__":
    unittest.main()
