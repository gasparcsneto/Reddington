import concurrent.futures
import csv
import json
import sqlite3
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from rades.ledger import MAX_LEASE_SECONDS, checkpoint, claim, status, transition, validate_plan


ROOT = Path(__file__).resolve().parents[1]


class LedgerTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        folder = Path(self.directory.name)
        self.db = folder / "state.sqlite"
        self.plan = folder / "plan.json"
        self.plan.write_text(json.dumps({
            "objective": "Audit",
            "tasks": [
                {"id": "A", "title": "Read", "acceptance": "Snapshot recorded",
                 "priority": 1, "after": [], "role": "Researcher"},
                {"id": "B", "title": "Compare", "acceptance": "Evidence linked",
                 "priority": 0, "after": ["A"], "role": "Auditor"},
                {"id": "C", "title": "Independent", "acceptance": "Review logged",
                 "priority": 2, "after": [], "role": "QA"},
            ],
        }))
        self.run_cli("init", self.plan)

    def invoke(self, *args):
        return subprocess.run(
            [sys.executable, "-m", "rades.ledger", "--db", str(self.db), *map(str, args)],
            cwd=ROOT, capture_output=True, text=True, timeout=15,
        )

    def run_cli(self, *args):
        result = self.invoke(*args)
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def test_dependencies_priority_checkpoint_and_persistent_resume(self):
        self.assertEqual(self.run_cli("status")["next"]["id"], "A")
        claim = self.run_cli("start", "Inspect pinned revision")
        self.assertEqual(claim["id"], "A")
        lease = claim["lease"]
        self.assertRegex(lease, r"^[0-9a-f]{48}$")
        self.run_cli("checkpoint", "A", "audit/sources.md", "--lease", lease)
        status = self.run_cli("status")
        self.assertIsNone(status["next"])
        self.assertNotIn(lease, json.dumps(status))
        self.assertEqual(status["events"][-1]["kind"], "checkpoint")
        wrong = self.invoke("done", "A", "audit/sources.md", "--lease", "wrong")
        self.assertNotEqual(wrong.returncode, 0)
        self.run_cli("done", "A", "audit/sources.md", "--lease", lease)
        self.assertEqual(self.run_cli("status")["next"]["id"], "B")

    def test_concurrent_claim_allows_one_owner(self):
        with concurrent.futures.ThreadPoolExecutor(2) as pool:
            results = list(pool.map(lambda n: self.invoke("start", f"worker {n}"), range(2)))
        self.assertEqual(sum(r.returncode == 0 for r in results), 1)
        self.assertEqual(len(self.run_cli("status")["events"]), 1)

    def test_expiry_fences_old_worker_and_preserves_checkpoint(self):
        import sqlite3

        claim = self.run_cli("start", "Original")
        self.run_cli("checkpoint", "A", "check:partial", "--lease", claim["lease"])
        refused = self.invoke("recover", "A", "No worker can finish this lease")
        self.assertNotEqual(refused.returncode, 0)
        with sqlite3.connect(self.db) as connection:
            connection.execute("UPDATE task SET lease_until=0 WHERE id='A'")
        self.run_cli("recover", "A", "Inspected partial artifact; isolated old process")
        renewed = self.run_cli("start", "Resume after reconciliation")
        stale = self.invoke("done", "A", "check:partial", "--lease", claim["lease"])
        self.assertNotEqual(stale.returncode, 0)
        self.run_cli("done", "A", "check:complete", "--lease", renewed["lease"])
        self.assertEqual(
            [e["kind"] for e in self.run_cli("status")["events"]],
            ["start", "checkpoint", "recover", "start", "done"],
        )

    def test_checkpoint_renewal_preserves_owner_and_attempt_limit(self):
        claim = self.run_cli("start", "Validate pinned candidate", "--seconds", 30)
        lease = claim["lease"]
        with sqlite3.connect(self.db) as db:
            db.row_factory = sqlite3.Row
            start = db.execute("SELECT timestamp FROM event WHERE kind='start'").fetchone()[0]
            with self.assertRaisesRegex(ValueError, "unexpired lease"):
                checkpoint(db, "A", "wrong", "CI in progress", start + 1, renew_seconds=60)
            with self.assertRaisesRegex(ValueError, "extend"):
                checkpoint(db, "A", lease, "CI in progress", start + 1, renew_seconds=1)
            with self.assertRaisesRegex(ValueError, "86400"):
                checkpoint(db, "A", lease, "CI in progress", start + 1, renew_seconds=MAX_LEASE_SECONDS)
            renewed = checkpoint(db, "A", lease, "CI in progress on the same candidate",
                                 start + 1, renew_seconds=59)
            self.assertEqual(renewed["previous_lease_until"], start + 30)
            self.assertEqual(renewed["lease_until"], start + 60)
            checkpoint(db, "A", lease, "Still waiting", start + 40)
            with self.assertRaisesRegex(ValueError, "unexpired lease"):
                checkpoint(db, "A", lease, "Cannot resurrect an expired lease", start + 60,
                           renew_seconds=60)
        status = self.run_cli("status")
        self.assertIsNone(status["next"])
        self.assertEqual(status["tasks"][0]["attempts"], 1)
        self.assertEqual(status["tasks"][0]["lease_until"], start + 60)
        self.assertNotIn(lease, json.dumps(status))

    def test_checkpoint_cli_can_record_an_extended_deadline(self):
        claim = self.run_cli("start", "Wait for CI", "--seconds", 30)
        result = self.run_cli("checkpoint", "A", "CI pending at candidate SHA",
                              "--lease", claim["lease"], "--renew-seconds", 60)
        self.assertIn("lease_until", result)
        self.assertNotIn(claim["lease"], json.dumps(result))

    def test_deferred_checkpoint_hands_off_slot_and_resumes_same_attempt(self):
        with sqlite3.connect(self.db) as db:
            db.row_factory = sqlite3.Row
            original = claim(db, "Validate candidate", 30, 100)
            lease = original["lease"]
            for options in (
                {"defer_seconds": 0},
                {"defer_seconds": MAX_LEASE_SECONDS + 1},
                {"defer_seconds": 60, "renew_seconds": 50},
            ):
                with self.assertRaisesRegex(ValueError, "Defer the checkpoint"):
                    checkpoint(db, "A", lease, "CI on pinned SHA", 101, **options)
            with self.assertRaisesRegex(ValueError, "unexpired lease"):
                checkpoint(db, "A", "wrong", "CI on pinned SHA", 101, defer_seconds=60)
            deferred = checkpoint(db, "A", lease, "CI on pinned SHA", 101, defer_seconds=60)
            self.assertEqual(deferred["resume_after"], 161)

        with sqlite3.connect(self.db) as db:
            db.row_factory = sqlite3.Row
            waiting = status(db, now=102)
            self.assertEqual(waiting["tasks"][0]["resume_after"], 161)
            self.assertEqual(waiting["tasks"][0]["attempts"], 1)
            self.assertIsNone(waiting["tasks"][0]["lease_until"])
            self.assertEqual(waiting["next"]["id"], "C")
            independent = claim(db, "Review independent evidence", 30, 102)
            self.assertEqual(independent["id"], "C")
            transition(db, "C", "done", 103, lease=independent["lease"], evidence="test:C")
            self.assertIsNone(status(db, now=160)["next"])
            self.assertIsNone(claim(db, "Validate candidate", 30, 160))
            resumed = claim(db, "Validate candidate", 30, 161)
            self.assertEqual(resumed["attempt"], original["attempt"])
            self.assertEqual(resumed["resume_from"], "CI on pinned SHA")
            self.assertNotEqual(resumed["lease"], lease)
            self.assertNotIn("resume_after", status(db, now=161)["tasks"][0])
            with self.assertRaisesRegex(ValueError, "unexpired lease"):
                transition(db, "A", "done", 162, lease=lease, evidence="test:stale")
            self.assertEqual(checkpoint(db, "A", resumed["lease"], "Still waiting", 162,
                                        renew_seconds=40)["lease_until"], 202)
            transition(db, "A", "done", 163, lease=resumed["lease"], evidence="test:A")
            finished = status(db, now=163)
            self.assertEqual(finished["next"]["id"], "B")
            self.assertEqual(finished["tasks"][0]["attempts"], 1)
            self.assertNotIn(lease, json.dumps(finished))
            self.assertNotIn(resumed["lease"], json.dumps(finished))

    def test_checkpoint_cli_defers_next_selection_without_leaking_token(self):
        original = self.run_cli("start", "Qualify pinned candidate")
        deferred = self.run_cli("checkpoint", "A", "Candidate and CI reference",
                                "--lease", original["lease"], "--defer-seconds", 300)
        self.assertNotIn(original["lease"], json.dumps(deferred))
        status_result = self.run_cli("status")
        self.assertEqual(status_result["tasks"][0]["resume_after"], deferred["resume_after"])
        self.assertEqual(status_result["next"]["id"], "C")

    def test_three_attempts_and_distinct_hypotheses(self):
        for attempt in range(3):
            claim = self.run_cli("start", f"Corrective hypothesis {attempt}")
            self.assertEqual(claim["attempt"], attempt + 1)
            self.run_cli("fail", "A", "Checked public artifact",
                         "--failure", "transient", "--lease", claim["lease"])
            if attempt < 2:
                repeated = self.invoke("start", f"Corrective hypothesis {attempt}")
                self.assertNotEqual(repeated.returncode, 0)
        status = self.run_cli("status")
        self.assertEqual(status["tasks"][0]["state"], "blocked")
        self.assertEqual(status["next"]["id"], "C")

    def test_human_gate_blocks_on_first_failure(self):
        claim = self.run_cli("start", "Confirm authorized legal decision")
        result = self.run_cli("fail", "A", "Decision pending",
                              "--failure", "human", "--lease", claim["lease"])
        self.assertEqual(result["state"], "blocked")

    def test_init_idempotent_and_plan_cannot_overwrite_history(self):
        self.run_cli("start", "Assess snapshot")
        initial = self.run_cli("init", self.plan)
        self.assertEqual(initial["tasks"][0]["state"], "running")
        self.plan.write_text(self.plan.read_text().replace("Audit", "Different objective", 1))
        self.assertNotEqual(self.invoke("init", self.plan).returncode, 0)
        self.assertEqual(self.run_cli("status")["objective"]["description"], "Audit")

    def test_invalid_dag_rejected(self):
        plan = json.loads(self.plan.read_text())
        plan["tasks"][0]["after"] = ["B"]
        with self.assertRaisesRegex(ValueError, "cycle"):
            validate_plan(plan)
        plan["tasks"][0]["after"] = ["missing"]
        with self.assertRaisesRegex(ValueError, "Unknown prerequisite"):
            validate_plan(plan)


class AuditArtifactsTest(unittest.TestCase):
    def test_versioned_plan_is_valid(self):
        plan = json.loads((ROOT / "docs/rades/phase-0-plan.json").read_text())
        validate_plan(plan)

    def test_matrix_has_unique_ids_and_pinned_evidence(self):
        with (ROOT / "audit/feature-parity/matrix.csv").open(encoding="utf-8", newline="") as f:
            rows = list(csv.DictReader(f))
        ids = set()
        projects = set()
        for row in rows:
            self.assertNotIn(None, row, row["id"])
            self.assertNotIn(None, row.values(), row["id"])
            self.assertNotIn(row["id"], ids)
            ids.add(row["id"])
            projects.add(row["origem"])
            self.assertRegex(row["sha"], r"^[0-9a-f]{40}$")
            for url in row["evidencia"].split():
                self.assertIn(f"/{row['sha']}/", url)
            self.assertTrue(row["teste_aceitacao"])
            self.assertTrue(row["implementacao_independente"])
            self.assertTrue(row["estado_verificacao"])
        self.assertEqual(projects, {"n8n", "hermes"})


if __name__ == "__main__":
    unittest.main()
