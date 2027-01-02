"""Contract checks: the keep time of run data."""
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def read(path):
    return (ROOT / path).read_text()


class Phase100ContractTests(unittest.TestCase):
    def test_a_run_keeps_its_rows_and_loses_its_content(self):
        expiry = read("src/run_expiry.rs")
        self.assertIn('pub const EVENT: &str = "run.expired";', expiry)
        removals = expiry[expiry.index("const REMOVALS: &[&str] = &["):expiry.index("];", expiry.index("const REMOVALS"))]
        # Nothing removes a run, a step or an event.
        for table in ("runs", "steps", "events", "run_model_spend"):
            self.assertNotIn(f"DELETE FROM {table} ", removals)
        self.assertIn("UPDATE runs SET input='{}' WHERE id=?1", removals)
        self.assertIn("UPDATE steps SET output=NULL, failure=NULL WHERE run_id=?1", removals)
        self.assertNotIn("run_model_spend", removals)
        self.assertNotIn("dlq_entries", removals)
        self.assertNotIn("session_checkpoints", removals)
        # Every statement is for one run.
        for line in removals.splitlines()[1:]:
            if line.strip():
                self.assertRegex(line.strip(), r'^"(UPDATE|DELETE FROM) \w+ .*(id|run_id)=\?1",$')

    def test_only_ended_runs_nothing_still_reads(self):
        expiry = read("src/run_expiry.rs")
        due = expiry[expiry.index("const DUE: &str"):expiry.index("const REMOVALS")]
        self.assertIn("r.finished_ms IS NOT NULL AND r.finished_ms < ?1 AND r.finished_ms >= ?3", due)
        self.assertIn("e.kind='run.expired'", due)
        self.assertIn("c.child_run_id=r.id AND p.finished_ms IS NULL", due)
        self.assertIn("r.state<>'dead_letter'", due)
        self.assertIn("ORDER BY r.finished_ms, r.id LIMIT ?2", due)
        self.assertIn("const FULL_EVERY: u32 = 120;", expiry)

    def test_it_is_part_of_the_audited_retention_pass(self):
        retention = read("src/history_retention.rs")
        self.assertIn("pub run_ms: Option<i64>,", retention)
        self.assertIn("&& self.run_ms.is_none()", retention)
        self.assertIn('"run_days": days(self.run_ms),', retention)
        body = retention[retention.index("fn purge_history_in_transaction("):]
        # The runs are expired before the audit entries of the pass are written, in its transaction.
        self.assertLess(body.index("crate::run_expiry::expire("), body.index("self.record_audit("))
        # The watermark moves only once the pass is committed.
        outer = retention[retention.index("pub fn purge_history("):retention.index("fn purge_history_in_transaction(")]
        self.assertLess(outer.index('execute_batch("COMMIT")'), outer.index("self.run_expiry = progress;"))
        guard = read("src/ops_guard.rs")
        self.assertIn('("REDDINGTON_RETAIN_RUN_DAYS", 1, 3_650),', guard)
        self.assertIn(".with_run_days(self.retain_run_days)", guard)
        self.assertIn("retain_run_days: None,", guard)

    def test_what_needs_the_content_is_refused(self):
        store = read("src/sqlite.rs")
        replay = store[store.index("pub(crate) fn read_replay_request("):store.index("fn replay_run(")]
        self.assertIn("crate::run_expiry::require_content(", replay)
        self.assertIn("Self::read_replay_request(&self.connection, id)?", store)
        self.assertIn("SqliteStore::read_replay_request(tx, run)", read("src/run_history_ops.rs"))
        submit = store[store.index("fn submit_run("):store.index("pub(crate) fn read_replay_request(")]
        self.assertLess(submit.index("crate::run_expiry::require_content("), submit.index("if previous_input != input"))
        self.assertIn("let expired_ms = crate::run_expiry::expired_ms(&tx, id)?;", store)
        model = read("src/model.rs")
        self.assertIn("pub expired_ms: Option<i64>,", model)

    def test_the_studio_shows_it(self):
        editor = read("web/editor.js")
        self.assertIn("const expired = Number.isInteger(run.expired_ms)", editor)
        # Continuations and saved-input runs cannot replay from the beginning either.
        guard = next(line for line in editor.splitlines()
                     if "byId('replay-run').hidden =" in line and "!terminal.has(run.state)" in line)
        for condition in ("Boolean(run.resume_after)", "expired", "run.used_saved_inputs"):
            self.assertIn(f"|| {condition}", guard)
        self.assertIn("${expired ? ' · data removed' : ''}", editor)
        self.assertIn("Number.isInteger(retention.run_days)", read("web/system-health.js"))

    def test_wiring(self):
        self.assertIn("python3 tests/studio_phase100_run_keep_time_smoke.py", read(".github/workflows/phase-0.yml"))
        self.assertIn("# REDDINGTON_RETAIN_RUN_DAYS=30", read(".env.example"))
        self.assertIn("(Phase 100)", read("CHANGELOG.md"))
        self.assertIn("## Phase 100: a keep time for run data", read("docs/CONSOLIDATION_STUDIO_GUIDE.md"))
        self.assertIn("### Run data (Phase 100)", read("docs/OPERATIONAL_PROTECTION.md"))
        self.assertIn("### Limits of the run keep time (Phase 100)", read("docs/RELEASE_READINESS.md"))
        self.assertIn("`REDDINGTON_RETAIN_RUN_DAYS`", read("docs/PARITY_MATRIX.md"))
        self.assertIn('#[path = "durable/phase100.rs"]\nmod phase100;', read("tests/durable.rs"))


if __name__ == "__main__":
    unittest.main()
