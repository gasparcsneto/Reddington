"""Contract checks for the operational protection layer: member changes,
relay fencing, bounded queues, retention and where limits are read from."""
import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from rades import handoff, ledger  # noqa: E402


def source(name):
    return (ROOT / "src" / name).read_text()


class Phase50ContractTests(unittest.TestCase):
    def test_sign_in_and_member_changes_share_one_lock_domain(self):
        identity = source("identity.rs")
        sign_in = identity[identity.index("fn sign_in("):identity.index("fn sign_in(") + 1800]
        # The session is issued while the members are held for reading.
        self.assertLess(sign_in.index(".read()"), sign_in.index("self.issue("))
        adopt = identity[identity.index("    fn adopt("):identity.index("    fn live_owner(")]
        # Members are held for writing from the owner check until old sessions are revoked,
        # and the audit record is committed before anything changes.
        order = [adopt.index(mark) for mark in (
            ".write()", "commit(&change)", "*current = next_accounts;", "session.revoked.store(true", "drop(current);")]
        self.assertEqual(order, sorted(order))
        self.assertIn("fn lock_auth_file(", identity)
        self.assertGreaterEqual(identity.count("lock_auth_file("), 3)

    def test_member_changes_are_audited_with_their_outcome(self):
        api = source("access_api.rs")
        for field in ('"outcome"', '"actor"', '"actor_role"', '"from_role"', '"to_role"'):
            self.assertIn(field, api)
        self.assertIn("fn record_attempt(", api)
        self.assertNotIn("let _ = store.record_audit", api)

    def test_relay_rows_are_fenced_by_attempt_in_the_same_transaction(self):
        relay = source("run_token_relay.rs")
        self.assertIn("epoch INTEGER NOT NULL", relay)
        append = relay[relay.index("pub fn append_run_token_chunks("):relay.index("pub fn latest_run_token_chunk_id(")]
        self.assertIn("TransactionBehavior::Immediate", append)
        self.assertIn("FROM steps WHERE run_id=?1 AND node_id=?2 AND epoch=?3", append)
        self.assertIn("deadline_ms<=?4", append)
        self.assertLess(append.index("FROM steps WHERE"), append.index("INSERT INTO run_token_chunks"))
        self.assertLess(append.index("INSERT INTO run_token_chunks"), append.index("tx.commit()"))
        # A worker's claim announces a streaming attempt in the claim transaction itself.
        sqlite = source("sqlite.rs")
        claim = sqlite[sqlite.index("crate::queue_workers::record_claim(&tx, worker, now)?;"):]
        self.assertLess(claim.index("crate::run_token_relay::announce(&tx"), claim.index("tx.commit()"))

    def test_live_text_is_fenced_again_in_memory_and_bounded(self):
        streams = source("token_streams.rs")
        self.assertIn("fn admit(runs: &mut Runs, run_id: i64, node_id: &str, epoch: i64) -> bool", streams)
        for function in ("hub_publish", "hub_finish", "hub_gap"):
            self.assertIn(f"fn {function}(run_id: i64, node_id: &str, epoch: i64", streams)
        self.assertNotIn("unbounded_channel", streams)
        self.assertIn("limits.stream_queue_bytes", streams)
        self.assertIn("limits.stream_queue_events", streams)
        self.assertIn("ops_guard::limits().stream_runs", streams)
        self.assertIn("ops_guard::limits().stream_bytes", streams)
        self.assertIn("impl Drop for LiveAttempt", streams)
        self.assertIn("if !access.active()", streams[streams.index("fn guarded<"):])

    def test_retention_runs_on_a_timer_and_backups_carry_no_relay(self):
        streams = source("token_streams.rs")
        janitor = streams[streams.index("pub(crate) async fn janitor("):]
        janitor = janitor[:janitor.index("\n}\n")]
        self.assertIn("purge_run_token_chunks", janitor)
        self.assertIn("purge_expired_cache_everywhere", janitor)
        self.assertIn("janitor_interval_ms", janitor)
        main = source("main.rs")
        self.assertIn("tokio::spawn(token_streams::janitor(store.clone()))", main)
        self.assertIn("token_streams::drain_relay(&store", main)
        # The server, the worker process and the headless run each configure it.
        self.assertEqual(main.count("reddington::ops_guard::configure()?"), 3)
        relay = source("run_token_relay.rs")
        purge = relay[relay.index("pub fn purge_run_token_chunks("):]
        self.assertIn('"secure_delete", 1', purge)
        self.assertIn("wal_checkpoint(TRUNCATE)", purge)
        self.assertIn("crate::run_token_relay::sanitize_backup(&snapshot)?", source("backup.rs"))

    def test_limits_are_read_in_one_place_and_shown_in_health(self):
        guard = source("ops_guard.rs")
        doc = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        env = (ROOT / ".env.example").read_text()
        table = guard[guard.index("pub const VARIABLES"):]
        table = table[:table.index("];")]
        variables = [line.split('"')[1] for line in table.splitlines() if line.strip().startswith('("REDDINGTON_')]
        # 16 until Phase 100, which added REDDINGTON_RETAIN_RUN_DAYS; 20 until
        # Phase 169, which added REDDINGTON_STREAM_READER_WAIT_SECS.
        self.assertEqual(len(variables), 21)
        for variable in variables:
            self.assertIn(f"`{variable}`", doc, variable)
            self.assertIn(variable, env, variable)
        self.assertIn("pub protection: serde_json::Value", source("studio_system.rs"))

    def test_web_shows_a_new_attempt_and_an_incomplete_preview(self):
        client = (ROOT / "web" / "token-stream.js").read_text()
        self.assertIn("name === 'node_begin'", client)
        self.assertIn("name === 'gap'", client)
        self.assertIn("Live preview is incomplete. The stored output is complete.", client)

    def test_rades_records_this_work_apart_from_earlier_plans(self):
        plan = json.loads((ROOT / "docs" / "rades" / "operational-protection-plan.json").read_text())
        state = json.loads((ROOT / "docs" / "rades" / "operational-protection-state.json").read_text())
        ledger.validate_plan(plan)
        self.assertEqual(state["plan_digest"], ledger.digest(ledger.canonical(plan)))
        ids = {task["id"] for task in plan["tasks"]}
        self.assertTrue(all(task_id.startswith("OP-") for task_id in ids))
        self.assertLessEqual(set(state["completed"]), ids)
        for evidence in state["completed"].values():
            self.assertTrue((ROOT / evidence).is_file(), evidence)
        # Tasks that need an owner decision stay open: they are in the plan and not marked done.
        open_tasks = [task for task in plan["tasks"] if task["id"] not in state["completed"]]
        self.assertTrue(open_tasks)
        self.assertTrue(all(task["role"] == "Owner" for task in open_tasks), open_tasks)
        # No other plan or checkpoint mentions these tasks: earlier progress is untouched.
        for path in (ROOT / "docs" / "rades").glob("*.json"):
            if not path.name.startswith("operational-protection-"):
                self.assertNotIn('"OP-', path.read_text(), path.name)
        import os
        previous = os.getcwd()
        os.chdir(ROOT)
        try:
            self.assertIn(handoff.check_checkpoint(state, plan), {task["id"] for task in open_tasks})
        finally:
            os.chdir(previous)

    def test_ci_and_docs(self):
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase50_identity_gate_smoke.py", workflow)
        self.assertIn("python3 tests/studio_phase50_relay_protection_smoke.py", workflow)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 50 operational protection", guide)
        doc = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        for heading in ("## 1. Findings", "## 5. Measurements", "## 6. What deletion means here", "## 7. Open, and why"):
            self.assertIn(heading, doc)
        self.assertIn("**Not claimed**", doc)
        self.assertIn("SQLite `user_version` is 60", (ROOT / "CHANGELOG.md").read_text())


if __name__ == "__main__":
    unittest.main()
