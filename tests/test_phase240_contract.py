"""Safeguards for immutable selections and retained operational evidence."""

from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[1]


class HistoryOperationsContract(unittest.TestCase):
    def test_history_maintenance_requires_owner_and_confirmed_selection(self):
        roles = (ROOT / "src/access_roles.rs").read_text()
        routes = (ROOT / "src/run_history_ops_api.rs").read_text()
        self.assertIn('("/api/run-history/actions", Owner, Owner)', roles)
        self.assertIn('("/api/run-history/presets", Editor, Editor)', roles)
        self.assertIn("identity.with_live_operator", routes)
        self.assertIn("store.advance_history_action", routes)
        self.assertIn("supervisor.is_some()", routes)

    def test_removal_keeps_operational_receipts_and_replay_settlement_is_atomic(self):
        code = (ROOT / "src/run_history_ops.rs").read_text()
        self.assertIn("crate::run_expiry::remove(tx, run, now)", code)
        self.assertIn("run.history_removed", code)
        self.assertNotIn("DELETE FROM workflow_dispatch_receipts", code)
        self.assertNotIn("DELETE FROM effects", code)
        advance = code.split("pub fn advance_history_action(", 1)[1]
        self.assertLess(advance.index("let tx = self.write()?"), advance.index("replay_run(&tx"))
        self.assertLess(advance.index("replay_run(&tx"), advance.index("UPDATE run_history_targets"))
        self.assertLess(advance.index("UPDATE run_history_targets"), advance.index("tx.commit()?"))

    def test_gate_uses_browser_and_shared_history_module(self):
        jobs = (ROOT / ".github/workflows/phase-0.yml").read_text()
        self.assertIn("tests/studio_phase240_history_operations_smoke.py --browser", jobs)
        self.assertIn("node --input-type=module --check < web/run-history-ops.js", jobs)
        ui = (ROOT / "web/trigger-runtime.js").read_text()
        self.assertIn("historyOps.pick(item)", ui)
        self.assertIn("getFilters: () => historyFilters().toString()", ui)
