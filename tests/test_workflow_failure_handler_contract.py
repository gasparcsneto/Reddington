"""SQLite model for one bounded, sanitized automatic failure handler per source run."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

MAX_RESERVATIONS = 128
MAX_ATTEMPTS = 3
LEASE_MS = 5_000
TTL_MS = 86_400_000
SWEEP_LIMIT = 32
TERMINAL_CODES = {"invalid_output", "expression_missing", "expression_type", "expression_range",
                  "expression_budget", "payload_too_large", "transient", "lease_attempt_limit"}
SCHEMA = """
CREATE TABLE publication(
    workflow TEXT NOT NULL, revision INTEGER NOT NULL,
    eligible INTEGER NOT NULL CHECK(eligible IN (0,1)), PRIMARY KEY(workflow,revision)
);
CREATE TABLE binding(
    source TEXT NOT NULL, source_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL, target TEXT NOT NULL, target_revision INTEGER NOT NULL,
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)), PRIMARY KEY(source,source_revision),
    CHECK(source<>target),
    FOREIGN KEY(source,source_revision) REFERENCES publication(workflow,revision),
    FOREIGN KEY(target,target_revision) REFERENCES publication(workflow,revision)
);
CREATE TABLE run(
    id INTEGER PRIMARY KEY, workflow TEXT NOT NULL, revision INTEGER NOT NULL,
    input TEXT NOT NULL, origin TEXT NOT NULL, source_run INTEGER UNIQUE REFERENCES run(id),
    state TEXT NOT NULL DEFAULT 'queued', worker TEXT, lease_until INTEGER,
    epoch INTEGER NOT NULL DEFAULT 0, attempts INTEGER NOT NULL DEFAULT 0, failure TEXT,
    CHECK((origin='handler')=(source_run IS NOT NULL)),
    CHECK((state='running')=(worker IS NOT NULL AND lease_until IS NOT NULL)),
    FOREIGN KEY(workflow,revision) REFERENCES publication(workflow,revision)
);
CREATE TABLE delivery(
    source_run INTEGER PRIMARY KEY REFERENCES run(id), generation INTEGER NOT NULL,
    target TEXT NOT NULL, target_revision INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('armed','pending','admitted','released','disarmed','expired')),
    due_ms INTEGER, expires_ms INTEGER, deferrals INTEGER NOT NULL DEFAULT 0,
    event TEXT, handler INTEGER UNIQUE REFERENCES run(id),
    CHECK((state='admitted')=(handler IS NOT NULL)),
    FOREIGN KEY(target,target_revision) REFERENCES publication(workflow,revision)
);
CREATE INDEX pending_delivery ON delivery(due_ms,source_run) WHERE state='pending';
CREATE TABLE audit(sequence INTEGER PRIMARY KEY, source INTEGER NOT NULL REFERENCES run(id),
                   action TEXT NOT NULL, at_ms INTEGER NOT NULL, handler INTEGER REFERENCES run(id));
"""


def event(db, source, action, now, handler=None):
    db.execute("INSERT INTO audit(source,action,at_ms,handler) VALUES(?,?,?,?)", (source, action, now, handler))


def eligible(db, workflow, revision):
    decision = db.execute("SELECT eligible FROM publication WHERE workflow=? AND revision=?",
                          (workflow, revision)).fetchone()
    return decision is not None and bool(decision[0])


def configure(db, source, revision, expected, target, target_revision, *, now, role="operator", enabled=True):
    if role != "operator":
        raise PermissionError("configuration requires operator")
    with writer(db):
        if source == target or not eligible(db, source, revision) or not eligible(db, target, target_revision):
            raise ValueError("two distinct eligible publications required")
        old = db.execute("SELECT generation FROM binding WHERE source=? AND source_revision=?",
                         (source, revision)).fetchone()
        generation = 0 if old is None else old[0]
        if generation != expected:
            raise ValueError("binding generation changed")
        db.execute("""
            INSERT INTO binding VALUES(?,?,?,?,?,?)
            ON CONFLICT(source,source_revision) DO UPDATE SET
                generation=excluded.generation,target=excluded.target,target_revision=excluded.target_revision,
                enabled=excluded.enabled
        """, (source, revision, generation+1, target, target_revision, enabled))
        invalidated = db.execute("""
            UPDATE delivery SET state='disarmed' WHERE state IN ('armed','pending') AND generation=?
              AND source_run IN (SELECT id FROM run WHERE workflow=? AND revision=?)
            RETURNING source_run
        """, (generation, source, revision)).fetchall()
        for row in sorted(invalidated, key=lambda row: row[0]):
            event(db, row[0], "handler.disarmed", now)
        return generation + 1


def open_count(db):
    return db.execute("SELECT count(*) FROM run WHERE state IN ('queued','running')").fetchone()[0]


def admit(db, source, revision, value=None, mode="manual", now=0, active_limit=128, max_reservations=MAX_RESERVATIONS):
    if mode not in {"manual", "partial", "replay", "schedule", "webhook"}:
        raise ValueError("internal run origin")
    with writer(db):
        grant = None
        if mode == "manual":
            grant = db.execute("SELECT * FROM binding WHERE source=? AND source_revision=? AND enabled=1",
                               (source, revision)).fetchone()
        if open_count(db) >= active_limit:
            raise OverflowError("queue capacity")
        if grant is not None and db.execute("SELECT count(*) FROM delivery WHERE state IN ('armed','pending')").fetchone()[0] >= max_reservations:
            raise OverflowError("handler reservation capacity")
        run = db.execute("INSERT INTO run(workflow,revision,input,origin) VALUES(?,?,?,?)",
                         (source, revision, json.dumps(value), mode)).lastrowid
        if grant is not None:
            db.execute("INSERT INTO delivery(source_run,generation,target,target_revision,state) VALUES(?,?,?,?,'armed')",
                       (run, grant["generation"], grant["target"], grant["target_revision"]))
            event(db, run, "handler.armed", now)
        return run


def settle(db, run, outcome, now, *, node=None, code=None):
    db.execute("UPDATE run SET state=?,worker=NULL,lease_until=NULL,failure=? WHERE id=?", (outcome, code, run["id"]))
    job = db.execute("SELECT * FROM delivery WHERE source_run=? AND state='armed'", (run["id"],)).fetchone()
    if job is None:
        return
    if outcome != "dead_letter":
        db.execute("UPDATE delivery SET state='released' WHERE source_run=?", (run["id"],))
        event(db, run["id"], "handler.released", now)
        return
    payload = {"version": 1, "source_run": run["id"], "workflow": run["workflow"], "revision": run["revision"],
               "node": node, "reason": code, "failed_ms": now}
    db.execute("UPDATE delivery SET state='pending',due_ms=?,expires_ms=?,event=? WHERE source_run=?",
               (now, now+TTL_MS, json.dumps(payload, sort_keys=True), run["id"]))
    event(db, run["id"], "handler.pending", now)


def claim(db, run_id, worker, now):
    with writer(db):
        run = db.execute("SELECT * FROM run WHERE id=?", (run_id,)).fetchone()
        if (run is None or run["state"] not in {"queued", "running"} or
                (run["lease_until"] is not None and run["lease_until"] > now)):
            return None
        if run["attempts"] >= MAX_ATTEMPTS:
            settle(db, run, "dead_letter", now, node="step", code="lease_attempt_limit")
            return None
        epoch = run["epoch"] + 1
        db.execute("UPDATE run SET state='running',worker=?,lease_until=?,epoch=?,attempts=attempts+1 WHERE id=?",
                   (worker, now+LEASE_MS, epoch, run_id))
        return epoch


def report(db, run_id, worker, epoch, now, *, code=None):
    if code is not None and code not in TERMINAL_CODES:
        raise ValueError("failure reason requires a stable code")
    with writer(db):
        run = db.execute("""
            SELECT * FROM run WHERE id=? AND state='running' AND worker=? AND epoch=? AND lease_until>?
        """, (run_id, worker, epoch, now)).fetchone()
        if run is None:
            raise ValueError("stale lease")
        if code == "transient" and run["attempts"] < MAX_ATTEMPTS:
            db.execute("UPDATE run SET state='queued',worker=NULL,lease_until=NULL WHERE id=?", (run_id,))
        else:
            settle(db, run, "dead_letter" if code else "succeeded", now, node="step", code=code)


def cancel(db, run_id, now):
    with writer(db):
        run = db.execute("SELECT * FROM run WHERE id=? AND state IN ('queued','running')", (run_id,)).fetchone()
        if run is None:
            raise ValueError("run is not open")
        settle(db, run, "cancelled", now)


def replay(db, run_id, now):
    source = db.execute("SELECT * FROM run WHERE id=?", (run_id,)).fetchone()
    if source is None or source["state"] in ("queued", "running"):
        raise ValueError("source is missing or open")
    if source["origin"] == "handler":
        raise PermissionError("automatic handler runs cannot be replayed")
    return admit(db, source["workflow"], source["revision"], json.loads(source["input"]), "replay", now)


def dispatch(db, now, active_limit=128):
    admitted = []
    with writer(db):
        jobs = db.execute("""
            SELECT d.*,r.workflow,r.revision FROM delivery d JOIN run r ON r.id=d.source_run
            WHERE d.state='pending' AND d.due_ms<=? ORDER BY d.due_ms,d.source_run LIMIT ?
        """, (now, SWEEP_LIMIT)).fetchall()
        for job in jobs:
            source = job["source_run"]
            current = db.execute("""
                SELECT 1 FROM binding WHERE source=? AND source_revision=? AND generation=?
                AND target=? AND target_revision=? AND enabled=1
            """, (job["workflow"], job["revision"], job["generation"], job["target"], job["target_revision"])).fetchone()
            if current is None or now >= job["expires_ms"]:
                state = "disarmed" if current is None else "expired"
                db.execute("UPDATE delivery SET state=? WHERE source_run=?", (state, source))
                event(db, source, f"handler.{state}", now)
                continue
            if open_count(db) >= active_limit:
                delay = min(60_000, 1000 * (2 ** min(job["deferrals"], 6)))
                db.execute("UPDATE delivery SET due_ms=?,deferrals=deferrals+1 WHERE source_run=?",
                           (min(now+delay, job["expires_ms"]), source))
                continue
            handler = db.execute("""
                INSERT INTO run(workflow,revision,input,origin,source_run) VALUES(?,?,?,'handler',?)
            """, (job["target"], job["target_revision"], job["event"], source)).lastrowid
            db.execute("UPDATE delivery SET state='admitted',handler=? WHERE source_run=?", (handler, source))
            event(db, source, "handler.admitted", now, handler)
            admitted.append(handler)
    return admitted

class FailureHandlerContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "handlers.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        with writer(self.db):
            self.db.executemany("INSERT INTO publication VALUES(?,?,?)", [
                ("source", 1, 1), ("source", 2, 1), ("handler", 1, 1), ("handler", 2, 1),
                ("free", 1, 1), ("protected", 1, 0),
            ])
        self.configure()

    def configure(self, *, expected=0, revision=1, enabled=True, now=0):
        return configure(self.db, "source", 1, expected, "handler", revision, enabled=enabled, now=now)

    def produce(self, now=0, *, mode="manual", version=1):
        source = admit(self.db, "source", version, {"private": "redaction fixture"}, mode, now)
        epoch = claim(self.db, source, "worker", now)
        report(self.db, source, "worker", epoch, now+1, code="invalid_output")
        return source

    def delivery(self, source):
        return self.db.execute("SELECT * FROM delivery WHERE source_run=?", (source,)).fetchone()

    def result(self, run):
        return self.db.execute("SELECT * FROM run WHERE id=?", (run,)).fetchone()

    def test_only_operator_can_pin_distinct_pure_publications_and_revision(self):
        with self.assertRaises(PermissionError):
            configure(self.db, "source", 1, 1, "handler", 2, now=0, role="profile")
        for target, revision in (("source", 2), ("handler", 3), ("protected", 1)):
            with self.subTest(target=target, revision=revision):
                with self.assertRaisesRegex(ValueError, "eligible publications"):
                    configure(self.db, "source", 1, 1, target, revision, now=0)
        with self.assertRaisesRegex(ValueError, "generation"):
            self.configure(expected=0, revision=2)
        source = self.produce(version=2)
        self.assertIsNone(self.delivery(source))
        self.assertEqual(dispatch(self.db, 1), [])

    def test_transient_attempts_then_one_terminal_delivery_with_stable_input(self):
        source = admit(self.db, "source", 1, {"credentials": "not for handler"})
        for instant in range(3):
            epoch = claim(self.db, source, "worker", instant*10)
            report(self.db, source, "worker", epoch, instant*10+1, code="transient")
            if instant < 2:
                self.assertEqual(self.delivery(source)["state"], "armed")
                self.assertEqual(dispatch(self.db, instant*10+2), [])
        self.assertEqual(self.result(source)["state"], "dead_letter")
        self.assertEqual(self.delivery(source)["state"], "pending")
        handler, = dispatch(self.db, 22)
        record = self.result(handler)
        self.assertEqual((record["workflow"], record["revision"], record["source_run"]), ("handler", 1, source))
        fields = json.loads(record["input"])
        self.assertEqual(fields, {"version":1, "source_run":source, "workflow":"source", "revision":1,
                                  "node":"step", "reason":"transient", "failed_ms":21})
        self.assertEqual(dispatch(self.db, 25), [])
        self.assertEqual(self.delivery(source)["handler"], handler)

    def test_capacity_does_not_silently_admit_bound_sources_without_a_reservation(self):
        first = admit(self.db, "source", 1, max_reservations=1)
        with self.assertRaisesRegex(OverflowError, "reservation"):
            admit(self.db, "source", 1, max_reservations=1)
        free = admit(self.db, "free", 1, max_reservations=1)
        self.assertEqual(free, first+1)
        cancelled_epoch = claim(self.db, first, "worker", 0)
        cancel(self.db, first, 1)
        self.assertEqual(self.delivery(first)["state"], "released")
        with self.assertRaisesRegex(ValueError, "stale lease"):
            report(self.db, first, "worker", cancelled_epoch, 2, code="invalid_output")
        after = admit(self.db, "source", 1, max_reservations=1, now=2)
        epoch = claim(self.db, after, "worker", 2)
        report(self.db, after, "worker", epoch, 3)
        self.assertEqual(self.delivery(after)["state"], "released")
        self.assertEqual(dispatch(self.db, 4), [])

    def test_queue_backpressure_is_persistent_and_expires_without_a_handler(self):
        holder = admit(self.db, "free", 1)
        source = self.produce()
        self.assertEqual(dispatch(self.db, 2, active_limit=1), [])
        self.assertEqual((self.delivery(source)["due_ms"], self.delivery(source)["deferrals"]), (1002, 1))
        with closing(connect(self.path)) as restarted:
            self.assertEqual(dispatch(restarted, 1001, active_limit=1), [])
            self.assertEqual(dispatch(restarted, 1002, active_limit=1), [])
            self.assertEqual((self.delivery(source)["due_ms"], self.delivery(source)["deferrals"]), (3002, 2))
            self.assertEqual(dispatch(restarted, TTL_MS+1, active_limit=1), [])
        cancel(self.db, holder, TTL_MS+2)
        self.assertEqual(self.delivery(source)["state"], "expired")
        self.assertEqual(dispatch(self.db, TTL_MS+3), [])

    def test_revocation_disarms_armed_and_pending_generations_without_changing_a_receipt(self):
        waiting = admit(self.db, "source", 1)
        pending = self.produce()
        first = self.produce()
        dispatched = dispatch(self.db, 2, active_limit=2)
        self.assertEqual(len(dispatched), 1)
        allocated = self.delivery(pending)["handler"]
        self.assertEqual(dispatched, [allocated])
        self.configure(expected=1, enabled=False, now=3)
        self.assertEqual(self.delivery(waiting)["state"], "disarmed")
        self.assertEqual(self.delivery(first)["state"], "disarmed")
        self.assertEqual(self.delivery(pending)["handler"], allocated)
        self.configure(expected=2, revision=2, now=4)
        current = self.produce(now=5)
        latest, = dispatch(self.db, 6)
        self.assertEqual(self.result(latest)["revision"], 2)
        self.assertEqual(self.delivery(current)["generation"], 3)
        self.assertEqual(self.result(allocated)["revision"], 1)

    def test_dispatch_pass_is_bounded_and_preserves_order_across_lots(self):
        sources = [self.produce() for _ in range(SWEEP_LIMIT + 3)]
        first_pass = dispatch(self.db, 2)
        self.assertEqual([self.result(handler)["source_run"] for handler in first_pass], sources[:SWEEP_LIMIT])
        second_pass = dispatch(self.db, 2)
        self.assertEqual([self.result(handler)["source_run"] for handler in second_pass], sources[SWEEP_LIMIT:])

    def test_revocation_and_dispatch_follow_commit_order(self):
        source = self.produce()
        barrier = Barrier(2)

        def revoke():
            with closing(connect(self.path)) as db:
                barrier.wait()
                return configure(db, "source", 1, 1, "handler", 1, now=2, enabled=False)

        def deliver():
            with closing(connect(self.path)) as db:
                barrier.wait()
                return dispatch(db, 2)

        with ThreadPoolExecutor(max_workers=2) as pool:
            revision = pool.submit(revoke)
            admitted = pool.submit(deliver).result()
            self.assertEqual(revision.result(), 2)
        job = self.delivery(source)
        if admitted:
            self.assertEqual((job["state"], admitted), ("admitted", [job["handler"]]))
        else:
            self.assertEqual((job["state"], job["handler"]), ("disarmed", None))
        self.assertEqual(dispatch(self.db, 3), [])

    def test_two_executors_and_lost_acknowledgement_keep_one_handler(self):
        source = self.produce()
        barrier = Barrier(2)

        def deliver():
            with closing(connect(self.path)) as db:
                barrier.wait()
                return dispatch(db, 2)

        with ThreadPoolExecutor(max_workers=2) as pool:
            first = pool.submit(deliver)
            second = pool.submit(deliver)
            admitted = first.result() + second.result()
        self.assertEqual(admitted, [self.delivery(source)["handler"]])
        with closing(connect(self.path)) as restarted:
            self.assertEqual(dispatch(restarted, 3), [])
        self.assertEqual(self.db.execute("SELECT count(*) FROM run WHERE source_run=?", (source,)).fetchone()[0], 1)
        self.assertEqual(self.db.execute("SELECT count(*) FROM audit WHERE source=? AND action='handler.admitted'",
                                         (source,)).fetchone()[0], 1)

    def test_rejected_writes_roll_back_source_transition_and_handler_admission(self):
        source = admit(self.db, "source", 1)
        epoch = claim(self.db, source, "worker", 0)
        self.db.executescript("""
            CREATE TRIGGER fail_pending BEFORE INSERT ON audit WHEN NEW.action='handler.pending'
            BEGIN SELECT raise(ABORT,'controlled failure'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "controlled failure"):
            report(self.db, source, "worker", epoch, 1, code="invalid_output")
        self.assertEqual((self.result(source)["state"], self.delivery(source)["state"]), ("running", "armed"))
        self.db.execute("DROP TRIGGER fail_pending")
        report(self.db, source, "worker", epoch, 1, code="invalid_output")
        self.db.executescript("""
            CREATE TRIGGER fail_dispatch BEFORE INSERT ON audit WHEN NEW.action='handler.admitted'
            BEGIN SELECT raise(ABORT,'controlled failure'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "controlled failure"):
            dispatch(self.db, 2)
        self.assertEqual(self.result(source)["state"], "dead_letter")
        self.assertEqual(self.delivery(source)["state"], "pending")
        self.assertIsNone(self.db.execute("SELECT id FROM run WHERE source_run=?", (source,)).fetchone())
        self.db.execute("DROP TRIGGER fail_dispatch")
        self.assertEqual(len(dispatch(self.db, 3)), 1)

    def test_expired_executor_cannot_arm_duplicate_delivery_during_recovery(self):
        source = admit(self.db, "source", 1)
        epoch = claim(self.db, source, "old", 0)
        with closing(connect(self.path)) as restarted:
            self.assertEqual(claim(restarted, source, "next", LEASE_MS), epoch+1)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                report(self.db, source, "old", epoch, LEASE_MS, code="invalid_output")
            self.assertEqual(claim(restarted, source, "last", 2*LEASE_MS), epoch+2)
            self.assertIsNone(claim(restarted, source, "overflow", 3*LEASE_MS))
            self.assertEqual(len(dispatch(restarted, 3*LEASE_MS)), 1)
        self.assertEqual(json.loads(self.delivery(source)["event"])["reason"], "lease_attempt_limit")

    def test_excluded_origins_and_failed_handler_never_cascade(self):
        configure(self.db, "handler", 1, 0, "source", 1, now=0)
        for mode in ("partial", "replay", "schedule", "webhook"):
            with self.subTest(mode=mode):
                source = self.produce(mode=mode)
                self.assertIsNone(self.delivery(source))
        with self.assertRaisesRegex(ValueError, "internal run origin"):
            admit(self.db, "source", 1, mode="handler")
        source = self.produce()
        job, = dispatch(self.db, 2)
        token = claim(self.db, job, "handler-worker", 2)
        report(self.db, job, "handler-worker", token, 3, code="expression_type")
        self.assertEqual(self.result(job)["state"], "dead_letter")
        self.assertIsNone(self.delivery(job))
        self.assertEqual(self.delivery(source)["handler"], job)
        with self.assertRaisesRegex(PermissionError, "cannot be replayed"):
            replay(self.db, job, 3)
        repeated = replay(self.db, source, 3)
        token = claim(self.db, repeated, "worker", 3)
        report(self.db, repeated, "worker", token, 4, code="invalid_output")
        self.assertIsNone(self.delivery(repeated))
        self.assertEqual(dispatch(self.db, 3), [])
