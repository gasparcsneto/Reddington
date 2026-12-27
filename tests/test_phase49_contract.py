"""Contract checks for relaying streamed model text from a worker process."""
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase49ContractTests(unittest.TestCase):
    def test_relay_table_is_a_clean_migration(self):
        relay = (ROOT / "src" / "run_token_relay.rs").read_text()
        # Phase 50 rebuilt the table with the attempt's fencing token (version 60).
        self.assertIn("SCHEMA_VERSION: i64 = 60", relay)
        self.assertIn("PRAGMA user_version=60;", relay)
        self.assertIn("CREATE TABLE IF NOT EXISTS run_token_chunks", relay)
        self.assertIn("pub fn purge_run_token_chunks(", relay)
        sqlite = (ROOT / "src" / "sqlite.rs").read_text()
        # Phase 54 added the newest migration; the relay keeps its own version.
        self.assertIn("SCHEMA_VERSION: i64 = crate::compute_rental::RECONCILIATION_SCHEMA_VERSION", sqlite)
        self.assertLess(sqlite.index("crate::studio_packages::migrate(&tx)?"), sqlite.index("crate::run_token_relay::migrate(&tx)?"))
        durable = (ROOT / "tests" / "durable.rs").read_text()
        self.assertIn("const CURRENT_SCHEMA_VERSION: i64 = 66;", durable)

    def test_only_a_worker_process_writes_and_the_server_republishes(self):
        main = (ROOT / "src" / "main.rs").read_text()
        worker = main[main.index("    if worker_only {"):main.index("    let identity = identity::Identity::load()?;")]
        self.assertIn("token_streams::start_relay(store.clone())", worker)
        self.assertEqual(main.count("token_streams::start_relay("), 1)
        self.assertIn("tokio::spawn(token_streams::bridge(store.clone()))", main)
        streams = (ROOT / "src" / "token_streams.rs").read_text()
        for function in ("begin_run_node", "publish_run", "finish_run_node", "abandon_run_node"):
            body = streams[streams.index(f"pub(crate) fn {function}("):]
            self.assertIn("relay(run_id,", body[:260], function)
        # Streams wait for relayed text before they end, on the canvas and in chat.
        watch = streams[streams.index("async fn watch_run_tokens("):]
        self.assertLess(watch.index("settle_relay(store.clone(), id).await"), watch.index('event("end"'))
        chat = (ROOT / "src" / "studio_chat_api.rs").read_text()
        self.assertIn("token_streams::settle_relay(store.clone(), run_id).await", chat)

    def test_ci_and_docs(self):
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase49_external_worker_streaming_smoke.py", workflow)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 49 token streaming from a separate worker process", guide)
        self.assertNotIn("Still not streamed: runs executed by an external worker", guide)


if __name__ == "__main__":
    unittest.main()
