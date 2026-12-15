import json
from pathlib import Path
import sqlite3
import unittest
from unittest.mock import patch

from rades import handoff, ledger


class HandoffTests(unittest.TestCase):
    def setUp(self):
        self.plan = json.loads(Path("docs/rades/continuity-006-plan.json").read_text())
        self.checkpoint = json.loads(Path("docs/rades/continuity-006-state.json").read_text())
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.row_factory = sqlite3.Row
        self.db.executescript(ledger.SCHEMA)

    def test_reconcile_select_and_prevent_duplicate_claim(self):
        self.assertEqual(handoff.check_checkpoint(self.checkpoint, self.plan), "F1-IDENTITY")
        handoff.reconcile(self.db, self.plan, self.checkpoint, 10)
        first = handoff.claim(self.db, 10)
        self.assertEqual(first["id"], "F1-IDENTITY")
        self.assertIsNone(handoff.claim(self.db, 11))
        ledger.transition(self.db, first["id"], "fail", 12, lease=first["lease"],
                          failure="test", note="fixture")
        with self.assertRaisesRegex(ValueError, "different corrective hypothesis"):
            handoff.claim(self.db, 13)

    def test_bad_plan_and_nonlocal_evidence_fail(self):
        self.checkpoint["completed"]["C6-OFFLINE"] = str(Path("/etc/passwd"))
        with self.assertRaisesRegex(ValueError, "Phase 1 artifact"):
            handoff.check_checkpoint(self.checkpoint, self.plan)
        self.checkpoint["plan_digest"] = "mismatch"
        with self.assertRaisesRegex(ValueError, "differs"):
            handoff.check_checkpoint(self.checkpoint, self.plan)

    def test_latest_exact_ci_and_owner_are_required(self):
        sha = "d" * 40
        prs = [{"number": 3, "isDraft": True, "headRefOid": sha}]
        directive = {"id": handoff.DIRECTIVE, "user": {"login": handoff.OWNER},
                     "author_association": "OWNER",
                     "issue_url": f"https://api.github.com/repos/{handoff.REPOSITORY}/issues/2"}
        with patch.object(handoff, "query", side_effect=[prs, directive, {
            "workflow_runs": [{"head_sha": "a" * 40, "conclusion": "success"}]
        }]):
            with self.assertRaisesRegex(ValueError, "CI"):
                handoff.github(3)
        with patch.object(handoff, "query", side_effect=[prs, {**directive, "author_association": "NONE"}]):
            with self.assertRaisesRegex(ValueError, "owner"):
                handoff.github(3)

    def test_github_receipt_is_bound_to_the_task_and_commit(self):
        ref = "refs/heads/rades/claims/f1-identity"
        sha = "a" * 40
        with patch.object(handoff, "query", return_value={"ref": ref, "object": {"sha": sha}}) as api:
            handoff.reserve_github("F1-IDENTITY", sha)
            api.assert_called_once_with("api", "--method", "POST",
                                        f"repos/{handoff.REPOSITORY}/git/refs",
                                        "-f", f"ref={ref}", "-f", f"sha={sha}")
        with patch.object(handoff, "query", return_value={"ref": ref, "object": {"sha": "b" * 40}}):
            with self.assertRaisesRegex(ValueError, "creation"):
                handoff.reserve_github("F1-IDENTITY", sha)
