"""Deterministic coverage of exact-head RADES polling and exclusive dispatch."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from threading import Barrier, Lock
import unittest
from unittest.mock import Mock, patch

from rades import ci_wait, handoff, ledger


HEAD = "a" * 40
OTHER = "b" * 40
RUN = 20
PR = 11
BRANCH = "feat/test-rades"
DRAFT = {"state": "open", "draft": True, "head": {"sha": HEAD, "ref": BRANCH}}


def run(status, conclusion=None, head=HEAD):
    return {"head_sha": head, "id": RUN, "status": status, "conclusion": conclusion}


class Clock:
    def __init__(self):
        self.now = 100

    def __call__(self):
        return self.now

    def advance(self, seconds):
        self.now += seconds


class WaitTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "wait.sqlite"
        self.clock = Clock()

    def connect(self):
        db = sqlite3.connect(self.path)
        db.row_factory = sqlite3.Row
        db.executescript(ci_wait.SCHEMA)
        return db

    def tick(self, db, probe):
        return ci_wait.tick(db, PR, HEAD, probe, self.clock)

    def test_queued_then_in_progress_then_success_uses_backoff(self):
        probe = Mock(side_effect=[
            ci_wait.classify([run("queued")], HEAD),
            ci_wait.classify([run("in_progress")], HEAD),
            ci_wait.classify([run("completed", "success")], HEAD),
        ])
        with closing(self.connect()) as db:
            first = self.tick(db, probe)
            self.assertEqual((first["status"], first["next_poll"]), ("queued", 115))
            self.clock.advance(14)
            self.assertEqual(self.tick(db, probe), first)
            self.assertEqual(probe.call_count, 1)
            self.clock.advance(1)
            second = self.tick(db, probe)
            self.assertEqual((second["status"], second["next_poll"]), ("in_progress", 145))
            self.clock.advance(30)
            self.assertEqual(self.tick(db, probe)["status"], "success")
            self.assertEqual(probe.call_count, 3)

    def test_ci_approved_after_session_exits(self):
        with closing(self.connect()) as first:
            row = ci_wait.wait(first, PR, HEAD, lambda: ci_wait.Observation("queued", RUN), 10,
                               clock=self.clock, monotonic=self.clock, sleep=self.clock.advance)
            self.assertEqual((row["status"], row["polls"]), ("queued", 1))
        self.clock.advance(60)
        with closing(self.connect()) as resumed:
            row = self.tick(resumed, lambda: ci_wait.Observation("success", RUN, "success"))
            self.assertEqual((row["status"], row["run"], row["polls"]), ("success", RUN, 2))

    def test_failed_and_cancelled_are_distinct_terminal_outcomes(self):
        for conclusion, status in (("failure", "failed"), ("cancelled", "cancelled")):
            with self.subTest(conclusion=conclusion), closing(sqlite3.connect(":memory:")) as db:
                db.row_factory = sqlite3.Row
                db.executescript(ci_wait.SCHEMA)
                probe = Mock(return_value=ci_wait.classify([run("completed", conclusion)], HEAD))
                self.assertEqual(self.tick(db, probe)["status"], status)
                self.clock.advance(900)
                self.assertEqual(self.tick(db, probe)["conclusion"], conclusion)
                probe.assert_called_once()

    def test_api_outage_preserves_wait_and_never_spends_implementation_attempt(self):
        failure = subprocess.CalledProcessError(1, ["gh", "api"], stderr="gh: HTTP 503")
        pending = lambda: handoff.probe_ci(PR, HEAD, BRANCH)
        with closing(self.connect()) as db, patch.object(handoff, "read_pr", return_value=DRAFT):
            with patch.object(handoff, "checked_run", side_effect=failure):
                self.assertEqual(self.tick(db, pending)["status"], "api_unavailable")
            self.clock.advance(15)
            with patch.object(handoff, "checked_run", return_value=ci_wait.Observation("success", RUN)):
                self.assertEqual(self.tick(db, pending)["polls"], 2)
            self.assertEqual([row[0] for row in db.execute("SELECT name FROM sqlite_master")],
                             ["ci_wait", "sqlite_autoindex_ci_wait_1"])

    def test_changed_pr_head_prevents_using_approval_of_the_old_sha(self):
        with closing(self.connect()) as db:
            self.tick(db, lambda: ci_wait.Observation("queued"))
            self.clock.advance(15)
            new_head = {**DRAFT, "head": {"sha": OTHER, "ref": BRANCH}}
            with patch.object(handoff, "read_pr", return_value=new_head), patch.object(handoff, "checked_run") as check:
                row = self.tick(db, lambda: handoff.probe_ci(PR, HEAD, BRANCH))
                self.assertEqual(row["status"], "head_changed")
                check.assert_not_called()
            self.assertEqual(ci_wait.classify([run("completed", "success", OTHER)], HEAD).status, "head_changed")

    def test_restart_during_poll_reuses_the_persisted_backoff_and_budget(self):
        with closing(self.connect()) as db, self.assertRaises(KeyboardInterrupt):
            self.tick(db, Mock(side_effect=KeyboardInterrupt))
        with closing(self.connect()) as reopened:
            probe = Mock(return_value=ci_wait.Observation("success", RUN))
            self.assertEqual(self.tick(reopened, probe)["polls"], 1)
            probe.assert_not_called()
            self.clock.advance(ci_wait.PROBE_LEASE)
            self.assertEqual(self.tick(reopened, probe)["status"], "success")
            probe.assert_called_once()

    def test_wait_age_and_poll_budget_are_bounded_across_processes(self):
        for multiplier in ("age", "polls"):
            with self.subTest(multiplier=multiplier), closing(sqlite3.connect(":memory:")) as db:
                db.row_factory = sqlite3.Row
                db.executescript(ci_wait.SCHEMA)
                self.tick(db, lambda: ci_wait.Observation("queued"))
                if multiplier == "age":
                    self.clock.advance(ci_wait.MAX_AGE)
                else:
                    db.execute("UPDATE ci_wait SET polls=?", (ci_wait.MAX_POLLS,))
                    db.commit()
                    self.clock.advance(15)
                probe = Mock()
                self.assertEqual(self.tick(db, probe)["status"], "wait_limit")
                probe.assert_not_called()


class DispatchTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.plan = json.loads(Path("docs/rades/continuity-006-plan.json").read_text())
        self.state = json.loads(Path("docs/rades/continuity-006-state.json").read_text())
        self.state["branch"] = BRANCH

    def connection(self, name):
        db = handoff.connect(self.root / f"{name}.sqlite")
        db.executescript(ledger.SCHEMA + handoff.CLAIM_SCHEMA)
        return db

    def claim(self, db):
        return handoff.durable_claim(db, self.plan, self.state, PR, HEAD, RUN, clock=lambda: 100)

    def test_marker_uses_a_fixed_technical_identity(self):
        marker = "c" * 40
        tree = "d" * 40
        identity = {"name": "Reddington RADES", "email": "rades@reddington.invalid"}
        response = {"sha": marker, "tree": {"sha": tree}, "parents": [{"sha": HEAD}],
                    "author": identity, "committer": identity}
        with patch.object(handoff, "query", side_effect=[{"tree": {"sha": tree}}, response]) as api:
            self.assertEqual(handoff.marker_commit(HEAD, PR, RUN, "F1-IDENTITY", "fixture"), marker)
            payload = api.call_args.kwargs["payload"]
            self.assertEqual(payload["author"], identity)
            self.assertEqual(payload["committer"], identity)
        with patch.object(handoff, "query", side_effect=[
            {"tree": {"sha": tree}}, {**response, "author": {"name": "unexpected"}}
        ]):
            with self.assertRaisesRegex(ValueError, "reservation marker"):
                handoff.marker_commit(HEAD, PR, RUN, "F1-IDENTITY", "fixture")

    def test_two_runners_compete_for_one_github_ref(self):
        server = {}
        start = Barrier(2, timeout=5)
        lock = Lock()

        def marker(head, pr, run_id, task, nonce):
            return ledger.digest(nonce)[:40]

        def read(task):
            with lock:
                return server.get(task)

        def reserve(task, commit):
            start.wait()
            with lock:
                if task in server:
                    raise subprocess.CalledProcessError(1, ["gh"], stderr="HTTP 422")
                server[task] = commit

        def attempt(name):
            with closing(self.connection(name)) as db:
                try:
                    outcome = self.claim(db)
                    return outcome["id"]
                except ValueError as error:
                    self.assertIn("different executor", str(error))
                    self.assertEqual(db.execute("SELECT sum(attempts) FROM task").fetchone()[0], 0)
                    return None

        with (patch.object(handoff, "marker_commit", side_effect=marker),
              patch.object(handoff, "remote_receipt", side_effect=read),
              patch.object(handoff, "reserve_github", side_effect=reserve),
              patch.object(handoff, "read_pr", return_value=DRAFT),
              patch.object(handoff, "checked_run", return_value=ci_wait.Observation("success", RUN)),
              ThreadPoolExecutor(max_workers=2) as pool):
            winners = list(pool.map(attempt, ("first", "second")))
        self.assertEqual(winners.count("F1-IDENTITY"), 1)
        self.assertEqual(winners.count(None), 1)
        self.assertEqual(len(server), 1)

    def test_restart_after_ref_creation_recovers_the_same_receipt(self):
        marker = "c" * 40
        with (closing(self.connection("runner")) as db,
              patch.object(handoff, "marker_commit", return_value=marker),
              patch.object(handoff, "remote_receipt", return_value=None),
              patch.object(handoff, "reserve_github", side_effect=KeyboardInterrupt)):
            with self.assertRaises(KeyboardInterrupt):
                self.claim(db)
            self.assertEqual(db.execute("SELECT sum(attempts) FROM task").fetchone()[0], 0)
        with (closing(self.connection("runner")) as reopened,
              patch.object(handoff, "marker_commit") as prepare,
              patch.object(handoff, "remote_receipt", return_value=marker),
              patch.object(handoff, "reserve_github") as reserve,
              patch.object(handoff, "read_pr", return_value=DRAFT),
              patch.object(handoff, "checked_run", return_value=ci_wait.Observation("success", RUN))):
            self.assertEqual(self.claim(reopened)["id"], "F1-IDENTITY")
            self.assertIsNone(self.claim(reopened))
            prepare.assert_not_called()
            reserve.assert_not_called()

    def test_pr_moves_after_receipt_and_no_lease_is_granted(self):
        moved = {**DRAFT, "head": {"sha": OTHER, "ref": BRANCH}}
        with (closing(self.connection("runner")) as db,
              patch.object(handoff, "marker_commit", return_value="c" * 40),
              patch.object(handoff, "confirm_receipt"),
              patch.object(handoff, "read_pr", return_value=moved)):
            with self.assertRaisesRegex(ValueError, "changed"):
                self.claim(db)
            self.assertEqual(db.execute("SELECT sum(attempts) FROM task").fetchone()[0], 0)
