from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from rades import ledger, studio_chain


def run(run_id, event, head, *, status="completed", conclusion="success", workflow=50):
    return {"id": run_id, "event": event, "head_sha": head, "workflow_id": workflow,
            "status": status, "conclusion": conclusion}


class StudioChainTests(unittest.TestCase):
    def test_exact_head_requires_independent_push_and_pull_request(self):
        head = "a" * 40
        rows = [run(1, "push", head), run(2, "pull_request", "b" * 40),
                run(3, "pull_request", head, workflow=51)]
        result = studio_chain.exact_ci(rows, head, 50)
        self.assertFalse(result["both_passed"])
        self.assertEqual(result["events"]["pull_request"]["status"], "missing")
        rows.append(run(4, "pull_request", head))
        self.assertTrue(studio_chain.exact_ci(rows, head, 50)["both_passed"])
        rows.append(run(5, "push", head, status="in_progress", conclusion=None))
        self.assertEqual(studio_chain.exact_ci(rows, head, 50)["events"]["push"]["status"], "in_progress")
        rows.append(run(6, "push", head, conclusion="cancelled"))
        self.assertFalse(studio_chain.exact_ci(rows, head, 50)["both_passed"])

    def test_new_attempt_supersedes_the_same_run_in_either_order(self):
        head = "a" * 40
        failed = {**run(7, "push", head, conclusion="failure"), "run_attempt": 1}
        passed = {**run(7, "push", head), "run_attempt": 2}
        running = {**run(7, "push", head, status="in_progress", conclusion=None), "run_attempt": 3}
        pr = run(8, "pull_request", head)
        for rows in ([failed, passed, pr], [passed, pr, failed]):
            with self.subTest(rows=rows):
                result = studio_chain.exact_ci(rows, head, 50)
                self.assertTrue(result["both_passed"])
                self.assertEqual(result["events"]["push"]["attempt"], 2)
        result = studio_chain.exact_ci([running, passed, pr], head, 50)
        self.assertFalse(result["both_passed"])
        self.assertEqual(result["events"]["push"]["status"], "in_progress")
        self.assertEqual(result["events"]["push"]["attempt"], 3)

    def test_conflicting_snapshots_of_one_attempt_cannot_attest(self):
        head = "a" * 40
        success = {**run(7, "push", head), "run_attempt": 2}
        cancelled = {**success, "conclusion": "cancelled"}
        pr = run(8, "pull_request", head)
        for rows in ([success, cancelled, pr], [cancelled, success, pr]):
            result = studio_chain.exact_ci(rows, head, 50)
            self.assertFalse(result["both_passed"])
            self.assertEqual(result["events"]["push"]["status"], "conflicting_snapshots")
        current = {**run(9, "push", head), "run_attempt": 1}
        self.assertTrue(studio_chain.exact_ci([success, cancelled, current, pr], head, 50)["both_passed"])
        with self.assertRaisesRegex(ValueError, "attempt"):
            studio_chain.exact_ci([{**success, "run_attempt": True}, pr], head, 50)

    def test_preserved_chain_detects_overlap_and_refuses_wrong_phase_numbers(self):
        with TemporaryDirectory() as folder:
            repo = Path(folder)

            def git(*args):
                return subprocess.run(["git", *args], cwd=repo, check=True,
                                      text=True, capture_output=True).stdout

            def commit(message):
                git("add", "-A")
                git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                    "commit", "-m", message)
                return git("rev-parse", "HEAD").strip()

            git("init", "-b", "baseline")
            (repo / "shared").write_text("base")
            base = commit("base")
            git("switch", "-c", "current")
            (repo / "shared").write_text("current")
            destination = commit("current")
            git("switch", "-c", "preserved", base)
            (repo / "shared").write_text("candidate")
            one = commit("Phase 172-R: candidate one")
            (repo / "new").write_text("independent")
            tip = commit("Phase 173-R: candidate two")
            with patch.object(studio_chain, "git", git):
                report = studio_chain.inventory(base, destination, tip, 172, 173)
                self.assertEqual(report["candidate_only_commits"], 2)
                self.assertEqual(report["phases"][0]["sha"], one)
                self.assertEqual(report["phases"][0]["paths_changed_in_destination"], ["shared"])
                self.assertEqual(report["phases"][1]["paths_changed_in_destination"], [])
                self.assertEqual(report["phases"][0]["patch_status"], "different_patch")
                with self.assertRaisesRegex(ValueError, "phase order"):
                    studio_chain.inventory(base, destination, tip, 173, 174)
                with self.assertRaisesRegex(ValueError, "preserved base"):
                    studio_chain.inventory(destination, destination, tip, 172, 173)

    def test_handoff_omits_lease_tokens_and_notes(self):
        task = {"id": "RADES-COMP-EXAMPLE", "role": "test", "title": "Internal title", "priority": 1,
                "acceptance": "Internal acceptance", "after": []}
        plan = {"objective": "Internal objective", "tasks": [task]}
        with TemporaryDirectory() as folder:
            file = Path(folder) / "state.sqlite"
            with closing(sqlite3.connect(file)) as db, db:
                db.row_factory = sqlite3.Row
                db.executescript(ledger.SCHEMA)
                ledger.init(db, plan)
                claim = ledger.claim(db, "Private hypothesis", 30, 10)
                ledger.checkpoint(db, claim["id"], claim["lease"], "Private reference", 11)
            result = studio_chain.handoff(file, plan)
            self.assertEqual(result["tasks"][0]["state"], "running")
            self.assertIsNone(result["next_task"])
            public = json.dumps(result)
            for private in (claim["lease"], "Private", "Internal"):
                self.assertNotIn(private, public)
            with self.assertRaisesRegex(ValueError, "does not belong"):
                studio_chain.handoff(file, {**plan, "objective": "other"})
