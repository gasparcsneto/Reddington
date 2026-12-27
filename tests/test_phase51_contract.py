"""Contract checks for opt-in history retention."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]


class Phase51ContractTests(unittest.TestCase):
    def test_retention_is_off_unless_asked_for(self):
        guard = (ROOT / "src" / "ops_guard.rs").read_text()
        defaults = guard[guard.index("impl Default for Limits"):guard.index("pub const VARIABLES")]
        for field in ("retain_chat_days", "retain_trace_days", "retain_audit_days"):
            self.assertRegex(defaults, rf"{field}: None")
        retention = (ROOT / "src" / "history_retention.rs").read_text()
        purge = retention[retention.index("pub fn purge_history("):]
        # With no keep time, of the instance or of a workflow (Phase 108), the
        # call reads which workflows ask for one and returns before it writes
        # or takes a lock.
        outer = purge[:purge.index("fn purge_history_in_transaction(")]
        self.assertLess(outer.index("crate::workflow_run_keep::refresh("), outer.index("policy.is_off()"))
        self.assertLess(outer.index("policy.is_off()"), outer.index('execute_batch("BEGIN IMMEDIATE")'))
        self.assertLess(outer.index("policy.is_off()"), outer.index("secure_delete"))
        self.assertLess(outer.index("return Ok(Purged::default());", outer.index("policy.is_off()")),
                        outer.index('execute_batch("BEGIN IMMEDIATE")'))
        janitor = (ROOT / "src" / "token_streams.rs").read_text()
        janitor = janitor[janitor.index("pub(crate) async fn janitor("):]
        self.assertIn("s.purge_history(now_ms(), &policy, ops_guard::HISTORY_BATCH_ROWS)", janitor)
        # The example environment does not switch it on.
        env = (ROOT / ".env.example").read_text()
        for line in env.splitlines():
            if "REDDINGTON_RETAIN_" in line:
                self.assertTrue(line.startswith("# "), line)

    def test_what_is_never_removed_and_how_a_pass_is_recorded(self):
        retention = (ROOT / "src" / "history_retention.rs").read_text()
        rules = retention[retention.index("const RULES"):retention.index("fn known_workspace")]
        tables = re.findall(r'table: "([a-z_]+)"', rules)
        self.assertEqual(len(tables), len(set(tables)))
        # The run ledger is not covered by any keep time.
        for ledger in ("runs", "steps", "events", "effects", "revisions", "workflow_inputs"):
            self.assertNotIn(ledger, tables)
        self.assertRegex(rules, r'table: "chat_sessions",\s*stamp: "updated_at",\s*eligible: "pinned=0"')
        self.assertRegex(rules, r'table: "dlq_entries",\s*stamp: "updated_at",\s*eligible: "status<>\'open\'"')
        # Deletes and their audit entries are one transaction, with overwritten pages.
        purge = retention[retention.index("pub fn purge_history("):retention.index("fn purge_history_in_transaction(")]
        order = [purge.index(mark) for mark in ('"secure_delete", 1', '"BEGIN IMMEDIATE"', "purge_history_in_transaction(now", '"COMMIT"')]
        self.assertEqual(order, sorted(order))
        self.assertIn('"ROLLBACK"', purge)
        inner = retention[retention.index("fn purge_history_in_transaction("):]
        self.assertIn("self.record_audit(", inner)
        self.assertIn('entity_id: "history-retention"', inner)
        # No SQL is built from row data: only from the constants of the rules.
        self.assertNotRegex(inner, r"format!\([^)]*\{workspace\}[^)]*DELETE")

    def test_audit_ids_do_not_depend_on_the_row_count(self):
        audit = (ROOT / "src" / "studio_audit.rs").read_text()
        record = audit[audit.index("pub fn record_audit("):]
        record = record[:record.index("INSERT INTO audit_events")]
        self.assertIn("MAX(rowid)", record)
        self.assertNotIn("COUNT(*)", record)

    def test_studio_ci_and_docs(self):
        health = (ROOT / "web" / "system-health.js").read_text()
        self.assertIn("['History retention', retentionLine(report.protection?.retention)]", health)
        workflow = (ROOT / ".github" / "workflows" / "phase-0.yml").read_text()
        self.assertIn("python3 tests/studio_phase51_history_retention_smoke.py", workflow)
        guide = (ROOT / "docs" / "CONSOLIDATION_STUDIO_GUIDE.md").read_text()
        self.assertIn("## Phase 51 history retention", guide)
        doc = (ROOT / "docs" / "OPERATIONAL_PROTECTION.md").read_text()
        self.assertIn("## 8. History retention (Phase 51)", doc)
        self.assertIn("off by default", doc)
        for variable in ("REDDINGTON_RETAIN_CHAT_DAYS", "REDDINGTON_RETAIN_TRACE_DAYS", "REDDINGTON_RETAIN_AUDIT_DAYS"):
            self.assertIn(f"`{variable}`", doc)
            self.assertIn(f"`{variable}`", guide)
        self.assertIn("### History retention (Phase 51)", (ROOT / "CHANGELOG.md").read_text())


if __name__ == "__main__":
    unittest.main()
