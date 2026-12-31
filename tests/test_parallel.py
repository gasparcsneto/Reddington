from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from rades import ledger, parallel

ROOT = Path(__file__).resolve().parents[1]


def task(key, priority, *, paths=(), components=(), after=()):
    return {
        "id": key, "title": f"Task {key}", "priority": priority,
        "role": "implementer", "acceptance": "Run the task checks",
        "paths": list(paths), "components": list(components), "after": list(after),
    }


def plan(*tasks, workers=3):
    return {"objective": "Parallel Studio pilot", "mode": "parallel", "workers": workers, "tasks": list(tasks)}


class ParallelLedgerTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.db = self.root / "parallel.sqlite"

    def lease(self, worker):
        return self.root / f"{worker}.json"

    def claim(self, worker, now=100, name=None, hypothesis="First effort", seconds=15):
        return parallel.claim(self.db, worker, hypothesis, seconds, self.lease(name or worker), now=now)

    def test_concurrent_reservations_allow_three_disjoint_tasks(self):
        parallel.initialize(self.db, plan(
            task("A", 0, paths=["src/agents"], components=["runtime"]),
            task("B", 1, paths=["src/agents/tools.rs"]),
            task("C", 2, paths=["src/files.rs"], components=["runtime"]),
            task("D", 3, paths=["src/agents_test.rs"]),
            task("E", 4, paths=["web/editor.js"]),
            task("F", 5, paths=["docs/agents.md"]),
            task("G", 0, paths=["src/workflow.rs"], after=["A"]),
        ))
        self.assertEqual(parallel.status(self.db, now=100)["next"], ["A", "D", "E"])
        begin = Barrier(5)

        def contend(number):
            begin.wait(timeout=5)
            return self.claim(f"worker-{number}")

        with ThreadPoolExecutor(max_workers=5) as pool:
            accepted = sorted(
                (item for item in pool.map(contend, range(5)) if item),
                key=lambda item: item["fence"],
            )
        self.assertEqual([item["id"] for item in accepted], ["A", "D", "E"])
        self.assertEqual(accepted[0]["paths"], ["src/agents"])
        self.assertEqual(accepted[0]["components"], ["runtime"])
        self.assertEqual(len({item["worker"] for item in accepted}), 3)
        self.assertEqual(len({item["fence"] for item in accepted}), 3)
        self.assertEqual(parallel.status(self.db, now=100)["next"], [])
        owner = accepted[0]["worker"]
        with self.assertRaisesRegex(ValueError, "already holds"):
            self.claim(owner, name="replacement")
        receipt = self.lease(owner)
        self.assertEqual(receipt.stat().st_mode & 0o777, 0o600)
        self.assertNotIn("lease", accepted[0])
        self.assertNotIn(parallel.read_lease(receipt)["lease"], json.dumps(parallel.status(self.db, now=100)))
        parallel.settle(self.db, receipt, "done", "verified artifact", now=101)
        self.assertEqual(parallel.status(self.db, now=101)["next"], ["G"])
        self.assertEqual(self.claim("new", now=101)["id"], "G")

    def test_expired_holder_requires_recovery_and_old_fence_cannot_settle(self):
        parallel.initialize(self.db, plan(
            task("A", 0, paths=["src/core"]),
            task("B", 1, paths=["src/core/run.rs"]),
        ))
        held = self.claim("a", seconds=5)
        renewed = parallel.settle(
            self.db, self.lease("a"), "checkpoint", "candidate SHA", renew_seconds=8, now=102,
        )
        self.assertEqual(renewed["lease_until"], 110)
        self.assertEqual(renewed["fence"], held["fence"])
        with self.assertRaisesRegex(ValueError, "expired"):
            parallel.recover(self.db, "A", "checkpoint reviewed", now=109)
        self.assertTrue(parallel.status(self.db, now=110)["assignments"][0]["expired"])
        self.assertIsNone(self.claim("b", now=110))
        with self.assertRaisesRegex(ValueError, "unexpired"):
            parallel.settle(self.db, self.lease("a"), "done", "late result", now=110)
        parallel.recover(self.db, "A", "reconciled interrupted worktree", now=110)
        replacement = self.claim("b", now=111, hypothesis="Resume the reconciled branch")
        self.assertEqual(replacement["id"], "A")
        self.assertEqual(replacement["resume_from"], "reconciled interrupted worktree")
        self.assertGreater(replacement["fence"], held["fence"])
        with self.assertRaisesRegex(ValueError, "fence"):
            parallel.settle(self.db, self.lease("a"), "done", "stale receipt", now=112)
        current = parallel.read_lease(self.lease("b"))
        parallel.store_lease(self.lease("b-wrong"), {**current, "fence": current["fence"] + 1})
        with self.assertRaisesRegex(ValueError, "fence"):
            parallel.settle(self.db, self.lease("b-wrong"), "done", "wrong fence", now=112)
        parallel.settle(self.db, self.lease("b"), "done", "new verified result", now=112)
        self.assertEqual(self.claim("c", now=112)["id"], "B")

    def test_defer_releases_slot_and_resumes_same_attempt(self):
        parallel.initialize(self.db, plan(
            task("A", 0, paths=["src/workflow"]),
            task("B", 1, paths=["src/workflow/run.rs"]),
            workers=1,
        ))
        started = self.claim("a")
        wait = parallel.settle(
            self.db, self.lease("a"), "checkpoint", "pending CI on head", defer_seconds=5, now=101,
        )
        self.assertEqual(wait["resume_after"], 106)
        self.assertEqual(self.claim("b", now=102)["id"], "B")
        parallel.settle(self.db, self.lease("b"), "done", "b exact CI", now=103)
        self.assertIsNone(self.claim("c", now=105))
        resumed = self.claim("c", now=106)
        self.assertEqual(resumed["id"], "A")
        self.assertEqual(resumed["attempt"], started["attempt"])
        self.assertGreater(resumed["fence"], started["fence"])
        self.assertEqual(resumed["resume_from"], "pending CI on head")

    def test_retry_limit_and_distinct_hypotheses_are_shared(self):
        parallel.initialize(self.db, plan(task("A", 0, components=["runtime"])))
        for index in range(ledger.MAX_ATTEMPTS):
            file = f"receipt-{index}"
            hypothesis = f"Repair hypothesis {index}"
            claimed = self.claim("a", now=100 + index, name=file, hypothesis=hypothesis)
            self.assertEqual(claimed["attempt"], index + 1)
            parallel.settle(
                self.db, self.lease(file), "fail", "build error tracked",
                failure="code", now=100 + index,
            )
            if index < ledger.MAX_ATTEMPTS - 1:
                with self.assertRaisesRegex(ValueError, "different corrective hypothesis"):
                    self.claim("a", now=100 + index, name="same", hypothesis=hypothesis)
        self.assertIsNone(self.claim("b"))
        self.assertEqual(parallel.status(self.db, now=100)["tasks"][0]["state"], "blocked")

    def test_collision_of_private_lease_file_rolls_back_reservation(self):
        parallel.initialize(self.db, plan(task("A", 0, components=["runtime"])))
        self.lease("a").write_text("keep me")
        with self.assertRaises(FileExistsError):
            self.claim("a")
        self.assertEqual(self.lease("a").read_text(), "keep me")
        self.assertEqual(parallel.status(self.db, now=100)["assignments"], [])
        self.assertEqual(self.claim("b")["attempt"], 1)

    def test_initialize_neither_converts_original_nor_accepts_unsafe_resources(self):
        valid = plan(task("A", 0, paths=["src/runtime"]))
        self.db.touch(mode=0o600)
        with closing(sqlite3.connect(self.db)) as db, db:
            db.row_factory = sqlite3.Row
            db.executescript(ledger.SCHEMA)
            ledger.init(db, valid)
        with self.assertRaisesRegex(ValueError, "separate parallel"):
            parallel.initialize(self.db, valid)
        with closing(sqlite3.connect(self.db)) as db, db:
            db.row_factory = sqlite3.Row
            self.assertEqual(ledger.claim(db, "ordinary ledger", 10, 100)["id"], "A")
            self.assertEqual(
                db.execute("SELECT name FROM sqlite_schema WHERE name='one_running_task'").fetchone()[0],
                "one_running_task",
            )
        for bad in ("../runtime", "/src/runtime", "web//panel", "src/./runtime", "src\\runtime", ".git/config"):
            with self.subTest(bad=bad), self.assertRaisesRegex(ValueError, "Invalid path"):
                parallel.initialize(self.root / "invalid.sqlite", plan(task("A", 0, paths=[bad])))
        with self.assertRaisesRegex(ValueError, "worker count"):
            parallel.initialize(self.root / "invalid.sqlite", plan(task("A", 0, paths=["src"]), workers=4))

    def test_serial_cli_cannot_alter_parallel_schema(self):
        candidate = plan(task("A", 0, components=["runtime"]))
        parallel.initialize(self.db, candidate)
        parallel.initialize(self.db, candidate)
        with self.assertRaisesRegex(ValueError, "Plan differs"):
            parallel.initialize(self.db, {**candidate, "workers": 2})
        manifest = self.root / "plan.json"
        manifest.write_text(json.dumps(candidate))
        for action in (("init", manifest), ("start", "Attempt to use the old CLI")):
            reply = subprocess.run(
                [sys.executable, "-B", "-m", "rades.ledger", "--db", str(self.db), *map(str, action)],
                cwd=ROOT, text=True, capture_output=True, timeout=10,
            )
            self.assertNotEqual(reply.returncode, 0)
            self.assertIn("Use rades.parallel", reply.stderr)
        self.assertEqual(self.claim("a")["id"], "A")

    def test_parallel_cli_does_not_print_private_lease(self):
        manifest = self.root / "parallel.json"
        manifest.write_text(json.dumps(plan(task("A", 0, components=["runtime"]))))

        def command(*args):
            reply = subprocess.run(
                [sys.executable, "-B", "-m", "rades.parallel", "--db", str(self.db), *map(str, args)],
                cwd=ROOT, text=True, capture_output=True, timeout=10,
            )
            self.assertEqual(reply.returncode, 0, reply.stderr)
            return json.loads(reply.stdout)

        self.assertEqual(command("init", manifest)["next"], ["A"])
        receipt = self.lease("worker")
        result = command("claim", "worker", "local pilot", "--lease-file", receipt)
        self.assertEqual(result["id"], "A")
        self.assertNotIn(parallel.read_lease(receipt)["lease"], json.dumps(result))
        self.assertEqual(command("done", "verified candidate", "--lease-file", receipt)["state"], "done")


if __name__ == "__main__":
    unittest.main()
