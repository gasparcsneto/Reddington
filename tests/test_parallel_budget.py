from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from rades import parallel


def quantity(tokens, model_calls):
    return {"tokens": tokens, "model_calls": model_calls}


def task(name, *, budget=None):
    row = {
        "id": name, "title": name, "acceptance": "Verify the fixture",
        "role": "implementer", "priority": 1, "after": [], "components": [name.lower()],
    }
    if budget is not None:
        row["budget"] = budget
    return row


def plan(*tasks, budget=None, workers=3):
    value = {"objective": "Synthetic dispatch fixtures", "mode": "parallel", "workers": workers, "tasks": list(tasks)}
    if budget is not None:
        value["budget"] = budget
    return value


def observed(receipt, tokens, calls):
    # Synthetic provider-shaped records exercise accounting without making a call.
    return {"source": "provider_reported", "receipt": f"synthetic/{receipt}", **quantity(tokens, calls)}


class ParallelBudgetTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.db = Path(directory.name) / "ledger.sqlite"

    def receipt(self, worker):
        return self.db.parent / f"{worker}.json"

    def format(self):
        with closing(sqlite3.connect(self.db)) as db:
            return db.execute("SELECT format FROM parallel_ledger WHERE id=1").fetchone()[0]

    def claim(self, worker, now=100, seconds=20, hypothesis="Synthetic initial effort"):
        return parallel.claim(self.db, worker, hypothesis, seconds, self.receipt(worker), now=now)

    def settle(self, worker, action="done", now=101, **kwargs):
        return parallel.settle(self.db, self.receipt(worker), action, "fixture evidence", now=now, **kwargs)

    def reconcile(self, worker, usage, now=102):
        return parallel.reconcile(self.db, self.receipt(worker), usage, now=now)

    def test_three_connections_contend_for_the_last_balance(self):
        allowance = quantity(25, 1)
        parallel.initialize(self.db, plan(
            *(task(name, budget=allowance) for name in ("A", "B", "C")), budget=allowance,
        ))
        self.assertEqual(self.format(), parallel.BUDGET_FORMAT)
        self.assertEqual(parallel.status(self.db, now=100)["next"], ["A"])
        barrier = Barrier(3)

        def contender(index):
            barrier.wait(timeout=5)
            return self.claim(f"worker-{index}")

        with ThreadPoolExecutor(max_workers=3) as pool:
            winners = [result for result in pool.map(contender, range(3)) if result]
        self.assertEqual([winner["id"] for winner in winners], ["A"])
        self.assertEqual(winners[0]["budget"], allowance)
        report = parallel.status(self.db, now=100)
        self.assertEqual(report["budget"]["remaining"], quantity(0, 0))
        self.assertEqual(report["budget"]["reserved"], allowance)
        self.assertEqual(len(report["assignments"]), 1)
        self.assertEqual(report["next"], [])

    def test_missing_observation_pauses_until_reconciliation_and_resume(self):
        allowance = quantity(30, 3)
        parallel.initialize(self.db, plan(
            task("A", budget=allowance), task("B", budget=allowance), budget=quantity(80, 8),
        ))
        original = self.claim("author")
        usage = observed("first", 18, 2)
        with self.assertRaisesRegex(ValueError, "Finish or defer"):
            self.reconcile("author", usage, now=101)
        self.settle("author", "checkpoint", now=101, defer_seconds=5)
        waiting = parallel.status(self.db, now=102)
        self.assertEqual(waiting["budget"]["pending_observation_fences"], [original["fence"]])
        self.assertEqual(waiting["budget"]["reserved"], allowance)
        self.assertEqual(waiting["budget"]["pause_reasons"], ["observations_required"])
        self.assertIsNone(self.claim("blocked", now=102))
        with self.assertRaisesRegex(ValueError, "estimates"):
            self.reconcile("author", {**usage, "source": "estimated"}, now=102)
        self.assertTrue(self.reconcile("author", usage)["recorded"])
        self.assertFalse(self.reconcile("author", usage, now=103)["recorded"])
        self.assertEqual(self.claim("other", now=103)["id"], "B")
        resumed = self.claim("resume", now=106)
        self.assertEqual(resumed["id"], "A")
        self.assertEqual(resumed["attempt"], original["attempt"])
        self.assertGreater(resumed["fence"], original["fence"])
        self.assertEqual(parallel.status(self.db, now=106)["budget"]["remaining"], quantity(2, 0))

    def test_expired_lease_only_authenticates_usage_after_recovery(self):
        allowance = quantity(12, 2)
        parallel.initialize(self.db, plan(task("A", budget=allowance), budget=quantity(50, 8)))
        expired = self.claim("old", seconds=5)
        self.assertEqual(parallel.status(self.db, now=105)["budget"]["pause_reasons"], ["observations_required"])
        parallel.recover(self.db, "A", "Stopped the interrupted worktree", now=105)
        self.assertIsNone(self.claim("blocked", now=105))
        proof = parallel.read_lease(self.receipt("old"))
        parallel.store_lease(self.receipt("wrong"), {**proof, "lease": "invalid"})
        with self.assertRaisesRegex(ValueError, "original budget reservation receipt"):
            self.reconcile("wrong", observed("recovered", 6, 1), now=106)
        reconciled = self.reconcile("old", observed("recovered", 6, 1), now=106)
        self.assertTrue(reconciled["recorded"])
        self.assertEqual(reconciled["budget"]["remaining"], quantity(44, 7))
        replacement = self.claim("new", now=107, hypothesis="Resume from the checked worktree")
        self.assertGreater(replacement["fence"], expired["fence"])
        with self.assertRaisesRegex(ValueError, "fence"):
            self.settle("old", now=108)
        self.assertEqual(parallel.status(self.db, now=108)["tasks"][0]["state"], "running")
        self.assertNotIn(proof["lease"], json.dumps(reconciled))

    def test_receipts_are_idempotent_and_scoped_to_one_fence(self):
        allowance = quantity(20, 2)
        parallel.initialize(self.db, plan(
            task("A", budget=allowance), task("B", budget=allowance), budget=quantity(80, 8),
        ))
        self.claim("first")
        self.claim("second")
        self.settle("first")
        self.settle("second")
        usage = observed("unique", 9, 1)
        self.assertTrue(self.reconcile("first", usage)["recorded"])
        self.assertFalse(self.reconcile("first", usage)["recorded"])
        with self.assertRaisesRegex(ValueError, "different observation"):
            self.reconcile("first", {**usage, "tokens": 10})
        with self.assertRaisesRegex(ValueError, "different fence"):
            self.reconcile("second", usage)
        self.assertEqual(parallel.status(self.db, now=102)["budget"]["confirmed"], quantity(9, 1))
        self.reconcile("second", observed("distinct", 4, 1))
        self.assertEqual(parallel.status(self.db, now=102)["budget"]["confirmed"], quantity(13, 2))

    def test_confirmed_excess_is_recorded_and_pauses_dispatch(self):
        allowance = quantity(10, 1)
        parallel.initialize(self.db, plan(
            task("A", budget=allowance), task("B", budget=allowance), budget=allowance,
        ))
        holder = self.claim("first")
        self.settle("first")
        final = self.reconcile("first", observed("overrun", 15, 2))["budget"]
        self.assertEqual(final["confirmed"], quantity(15, 2))
        self.assertEqual(final["remaining"], quantity(-5, -1))
        self.assertEqual(final["exceeded_reservation_fences"], [holder["fence"]])
        self.assertEqual(final["pause_reasons"], ["reservation_exceeded", "batch_budget_exceeded"])
        self.assertIsNone(self.claim("blocked", now=103))
        self.assertEqual(parallel.status(self.db, now=103)["next"], [])

    def test_reducing_workers_preserves_current_assignments(self):
        parallel.initialize(self.db, plan(*(task(name) for name in "ABCD")))
        self.assertEqual(self.format(), parallel.FORMAT)
        for worker in ("one", "two", "three"):
            self.claim(worker)
        self.assertEqual(parallel.limit_workers(self.db, 1), {"workers": 3, "effective_workers": 1})
        self.assertEqual(self.format(), parallel.CAPACITY_FORMAT)
        with self.assertRaisesRegex(ValueError, "only be reduced"):
            parallel.limit_workers(self.db, 2)
        status = parallel.status(self.db, now=100)
        self.assertEqual(status["effective_workers"], 1)
        self.assertIsNone(status["budget"])
        self.assertEqual(len(status["assignments"]), 3)
        self.settle("one")
        self.settle("two")
        self.assertIsNone(self.claim("four", now=101))
        self.settle("three")
        self.assertEqual(self.claim("four", now=101)["id"], "D")

    def test_invalid_plans_fail_closed_and_lease_collision_rolls_back_budget(self):
        cap = quantity(10, 1)
        examples = (
            plan(task("A", budget=cap)),
            plan(task("A"), budget=cap),
            plan(task("A", budget=quantity(11, 1)), budget=cap),
            plan(task("A", budget=quantity(True, 1)), budget=cap),
            plan(task("A", budget=quantity(5, 0)), budget=cap),
        )
        for example in examples:
            with self.subTest(example=example), self.assertRaises(ValueError):
                parallel.initialize(self.db, example)
        parallel.initialize(self.db, plan(task("A", budget=cap), budget=cap))
        self.receipt("old").write_text("existing claim file", encoding="utf-8")
        with self.assertRaises(FileExistsError):
            self.claim("old")
        self.assertEqual(parallel.status(self.db, now=100)["budget"]["remaining"], cap)
        self.assertEqual(parallel.status(self.db, now=100)["assignments"], [])
        self.assertEqual(self.claim("new")["attempt"], 1)

    def test_lost_strict_budget_configuration_fails_closed_after_reduction(self):
        for operation in ("DELETE FROM parallel_budget", "DROP TABLE parallel_budget_reservation"):
            with self.subTest(operation=operation):
                self.db = self.db.with_name(f"fresh-{operation.split()[0]}.sqlite")
                allowance = quantity(10, 1)
                parallel.initialize(self.db, plan(task("A", budget=allowance), budget=allowance))
                parallel.limit_workers(self.db, 1)
                self.assertEqual(self.format(), parallel.BUDGET_FORMAT)
                with closing(sqlite3.connect(self.db)) as db, db:
                    db.execute(operation)
                with self.assertRaisesRegex(ValueError, "Missing strict budget"):
                    self.claim("rejected")
                self.assertFalse(self.receipt("rejected").exists())

    def test_cli_accepts_explicit_zero_call_observation(self):
        allowance = quantity(5, 2)
        parallel.initialize(self.db, plan(task("A", budget=allowance), budget=allowance))
        claim = parallel.claim(self.db, "worker", "Synthetic efforts", 600, self.receipt("worker"))
        parallel.settle(self.db, self.receipt("worker"), "done", "verified fixture")
        observation = self.db.parent / "observation.json"
        command = [
            sys.executable, "-B", "-m", "rades.parallel", "--db", str(self.db),
            "reconcile", str(observation), "--lease-file", str(self.receipt("worker")),
        ]
        observation.write_text('{"tokens":7,"tokens":0}', encoding="utf-8")
        duplicate = subprocess.run(command, text=True, capture_output=True, timeout=10)
        self.assertNotEqual(duplicate.returncode, 0)
        self.assertIn("Duplicate observation field", duplicate.stderr)
        observation.write_text(json.dumps({
            "tokens": 0, "model_calls": 0, "receipt": "synthetic/no-calls", "source": "no_model_calls",
        }), encoding="utf-8")
        reply = subprocess.run(command, text=True, capture_output=True, timeout=10)
        self.assertEqual(reply.returncode, 0, reply.stderr)
        parsed = json.loads(reply.stdout)
        self.assertTrue(parsed["recorded"])
        self.assertEqual(parsed["fence"], claim["fence"])
        self.assertEqual(parsed["budget"]["remaining"], allowance)
        observation.unlink()
        os.mkfifo(observation)
        fifo = subprocess.run(command, text=True, capture_output=True, timeout=3)
        self.assertNotEqual(fifo.returncode, 0)
        self.assertIn("regular observation file", fifo.stderr)
        observation.unlink()
        observation.symlink_to(self.receipt("worker"))
        symlink = subprocess.run(command, text=True, capture_output=True, timeout=3)
        self.assertNotEqual(symlink.returncode, 0)
        self.assertNotIn(parallel.read_lease(self.receipt("worker"))["lease"], symlink.stderr)


if __name__ == "__main__":
    unittest.main()
