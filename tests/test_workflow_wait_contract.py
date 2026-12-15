"""SQLite reference for bounded, durable timed waits in pure workflows."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_workflow_conditions_contract as engine
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

MAX_WAIT_MS = 86_400_000
MAX_UTC_MS = 253_402_300_799_999
MAX_OPEN_RUNS = 128
WAKE_BATCH = 32

# Keep the prior reference operational. v4 adds wait records and an unleased
# step state to the same graph, queue, lease and event machinery.
SCHEMA = engine.SCHEMA.replace(
    "'queued','running','succeeded','dead_letter')),", "'queued','running','succeeded','dead_letter','cancelled')),",
    1,
).replace(
    "'waiting','ready','leased','succeeded','skipped','cancelled','dead_letter'",
    "'waiting','ready','leased','sleeping','succeeded','skipped','cancelled','dead_letter'",
    1,
) + """
CREATE TABLE timed_revision (
    workflow TEXT NOT NULL,
    publication INTEGER NOT NULL,
    specification TEXT NOT NULL,
    PRIMARY KEY(workflow,publication),
    FOREIGN KEY(workflow,publication) REFERENCES revision(workflow,number)
);
CREATE TABLE timer (
    run INTEGER NOT NULL,
    node TEXT NOT NULL,
    epoch INTEGER NOT NULL CHECK(epoch>0),
    armed_ms INTEGER NOT NULL CHECK(armed_ms>=0),
    wake_ms INTEGER NOT NULL CHECK(wake_ms>armed_ms AND wake_ms<=253402300799999),
    state TEXT NOT NULL CHECK(state IN ('pending','resumed','cancelled')),
    PRIMARY KEY(run,node),
    FOREIGN KEY(run,node) REFERENCES step(run,node)
);
CREATE INDEX due_timer ON timer(wake_ms,run,node) WHERE state='pending';
ALTER TABLE event ADD COLUMN wake_ms INTEGER CHECK(wake_ms BETWEEN 0 AND 253402300799999);
CREATE TRIGGER cancel_sleepers AFTER UPDATE OF state ON run
WHEN NEW.state IN ('cancelled','dead_letter') AND OLD.state IN ('queued','running')
BEGIN
    UPDATE timer SET state='cancelled' WHERE run=NEW.id AND state='pending';
    UPDATE step SET state='cancelled' WHERE run=NEW.id AND state='sleeping';
END;
"""


def utc(now):
    if type(now) is not int or not 0 <= now <= MAX_UTC_MS:
        raise ValueError("invalid UTC clock")
    return now


def publish(db, specification):
    if not isinstance(specification, dict) or type(specification.get("schema_version")) is not int or specification["schema_version"] != 4 or not isinstance(specification.get("nodes"), list):
        raise ValueError("invalid timed workflow version")
    projected = []
    for node in specification["nodes"]:
        if not isinstance(node, dict):
            raise ValueError("invalid node")
        if node.get("kind") != "wait":
            projected.append(node)
            continue
        if set(node) - {"position"} != {"id", "kind", "wait_ms"}:
            raise ValueError("invalid wait fields")
        duration = node["wait_ms"]
        if type(duration) is not int or not 1 <= duration <= MAX_WAIT_MS:
            raise ValueError("invalid wait duration")
        projected.append({key: value for key, value in node.items() if key != "wait_ms"} | {"kind": "set", "fields": {}})
    # The graph projection is private to the model. It reuses column and edge
    # validation while the pinned v4 specification retains each actual node kind.
    projection = specification | {"schema_version": 3, "nodes": projected}
    engine.graph(projection)
    key = projection["id"]
    with writer(db):
        publication = db.execute("SELECT COALESCE(MAX(number),0)+1 FROM revision WHERE workflow=?", (key,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (key, publication, engine.encoded(projection)))
        db.execute("INSERT INTO timed_revision VALUES(?,?,?)", (key, publication, engine.encoded(specification)))
        return publication


def queue(db, workflow, publication, data, now, *, replay_of=None):
    count = db.execute("SELECT COUNT(*) FROM run WHERE state IN ('queued','running')").fetchone()[0]
    if count >= MAX_OPEN_RUNS:
        raise ValueError("queue capacity")
    return engine.queue(db, workflow, publication, data, utc(now), replay_of=replay_of)


def admit(db, workflow, publication, data, now):
    with writer(db):
        return queue(db, workflow, publication, data, now)


def wait_event(db, run, node, name, now, wake):
    db.execute("INSERT INTO event(run,node,kind,time_ms,wake_ms) VALUES(?,?,?,?,?)", (run, node, name, now, wake))


def complete_claim(db, ticket, now):
    # The publication is immutable. Reading it only identifies the operation.
    specification = db.execute("""
        SELECT t.specification FROM run r JOIN timed_revision t
          ON t.workflow=r.workflow AND t.publication=r.publication WHERE r.id=?
    """, (ticket.run,)).fetchone()
    if specification is not None:
        node = next(node for node in json.loads(specification[0])["nodes"] if node["id"] == ticket.node)
        if node["kind"] == "wait":
            arm(db, ticket, node["wait_ms"], now)
            return
    engine.finish(db, ticket, now)


def arm(db, ticket, duration, now):
    with writer(db):
        engine.live(db, ticket, utc(now))
        wake = utc(now + duration)
        db.execute("INSERT INTO timer VALUES(?,?,?,?,?,'pending')", (ticket.run, ticket.node, ticket.epoch, now, wake))
        db.execute("UPDATE step SET state='sleeping',worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
                   (ticket.run, ticket.node))
        wait_event(db, ticket.run, ticket.node, "step.wait_armed", now, wake)


def wake_due(db, now, limit=WAKE_BATCH):
    utc(now)
    if type(limit) is not int or not 1 <= limit <= WAKE_BATCH:
        raise ValueError("invalid wake limit")
    with writer(db):
        due = db.execute("""
            SELECT t.run,t.node,t.epoch,t.wake_ms,parent.output FROM timer t
            JOIN run r ON r.id=t.run
            JOIN step s ON s.run=t.run AND s.node=t.node AND s.epoch=t.epoch
            JOIN step parent ON parent.run=s.run AND parent.node=s.parent AND parent.state='succeeded'
            WHERE t.state='pending' AND t.wake_ms<=? AND r.state='running' AND s.state='sleeping'
            ORDER BY t.wake_ms,t.run,t.node LIMIT ?
        """, (now, limit)).fetchall()
        for run, node, epoch, wake, output in due:
            updated = db.execute("""
                UPDATE timer SET state='resumed'
                WHERE run=? AND node=? AND state='pending' AND epoch=? AND wake_ms=?
            """, (run, node, epoch, wake)).rowcount
            finished = db.execute("UPDATE step SET state='succeeded',output=? WHERE run=? AND node=? AND state='sleeping' AND epoch=?",
                                  (output, run, node, epoch)).rowcount
            if (updated, finished) != (1, 1):
                raise RuntimeError("stale timer")
            wait_event(db, run, node, "step.wait_elapsed", now, wake)
            engine.event(db, run, "step.succeeded", now, node)
            db.execute("UPDATE step SET state='ready',ready_ms=? WHERE run=? AND parent=? AND state='waiting'",
                       (now, run, node))
            complete = db.execute("""
                UPDATE run SET state='succeeded' WHERE id=? AND NOT EXISTS(
                    SELECT 1 FROM step WHERE run=run.id AND state NOT IN ('succeeded','skipped')
                )
            """, (run,)).rowcount
            if complete:
                engine.event(db, run, "run.succeeded", now)
        return [(row["run"], row["node"]) for row in due]


def cancel(db, run, now):
    with writer(db):
        state = db.execute("SELECT state FROM run WHERE id=?", (run,)).fetchone()[0]
        if state == "cancelled":
            return
        if state not in ("queued", "running"):
            raise ValueError("run already terminal")
        db.execute("UPDATE run SET state='cancelled' WHERE id=?", (run,))
        db.execute("UPDATE step SET state='cancelled',worker=NULL,deadline_ms=NULL WHERE run=? AND state IN ('waiting','ready','leased')",
                   (run,))
        engine.event(db, run, "run.cancelled", now)


def replay(db, run, now):
    with writer(db):
        source = db.execute("SELECT * FROM run WHERE id=?", (run,)).fetchone()
        if source["state"] in ("queued", "running"):
            raise ValueError("source still open")
        return queue(db, source["workflow"], source["publication"], json.loads(source["input"]), now, replay_of=run)


def fixture(delay=1_000, *, leaf=False):
    nodes = [{"id": "start", "kind": "manual"}, {"id": "wait", "kind": "wait", "wait_ms": delay}]
    edges = [{"from": "start", "from_port": "main", "to": "wait"}]
    if not leaf:
        nodes.append({"id": "done", "kind": "set", "fields": {"completed": True}})
        edges.append({"from": "wait", "from_port": "main", "to": "done"})
    return {"id": "timed", "name": "Timed wait", "schema_version": 4, "nodes": nodes, "edges": edges}


def conditional_fixture():
    graph = engine.fixture()
    graph["schema_version"] = 4
    graph["nodes"] = [
        {"id": node["id"], "kind": "wait", "wait_ms": 500} if node["id"] in ("yes", "fallback") else node
        for node in graph["nodes"]
    ]
    return graph


class WorkflowWaitContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "waits.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def start(self, specification=None, *, data=None, now=0):
        specification = fixture() if specification is None else specification
        revision = publish(self.db, specification)
        return admit(self.db, specification["id"], revision, {"sample": 17} if data is None else data, now)

    def finish_one(self, now, worker="fixture", db=None):
        db = db or self.db
        ticket = engine.claim(db, worker, now)
        self.assertIsNotNone(ticket)
        complete_claim(db, ticket, now)
        return ticket

    def timer(self, run, node="wait"):
        return self.db.execute("SELECT * FROM timer WHERE run=? AND node=?", (run, node)).fetchone()

    def step(self, run, node="wait"):
        return self.db.execute("SELECT * FROM step WHERE run=? AND node=?", (run, node)).fetchone()

    def events(self, run):
        return [tuple(row) for row in self.db.execute("SELECT kind,node,time_ms,wake_ms FROM event WHERE run=? ORDER BY seq", (run,))]

    def test_version_ports_and_duration_bounds(self):
        for invalid in (0, -1, True, 1.0, "1000", MAX_WAIT_MS + 1):
            with self.subTest(duration=invalid), self.assertRaisesRegex(ValueError, "duration"):
                publish(self.db, fixture(invalid))
        for specification in (fixture() | {"schema_version": 3}, fixture() | {"schema_version": 4.0}):
            with self.assertRaisesRegex(ValueError, "version"):
                publish(self.db, specification)
        for duration in (1, MAX_WAIT_MS):
            self.assertGreater(publish(self.db, fixture(duration)), 0)
        malformed = fixture()
        malformed["nodes"][1]["until"] = 30
        with self.assertRaisesRegex(ValueError, "fields"):
            publish(self.db, malformed)
        wrong_port = fixture()
        wrong_port["edges"][1]["from_port"] = "true"
        with self.assertRaisesRegex(ValueError, "port"):
            publish(self.db, wrong_port)

    def test_arming_releases_lease_until_exact_utc_deadline_and_retains_input(self):
        run = self.start(now=10)
        self.finish_one(10)
        ticket = self.finish_one(20)
        timer = self.timer(run)
        self.assertEqual((timer["armed_ms"], timer["wake_ms"], timer["state"]), (20, 1020, "pending"))
        step = self.step(run)
        self.assertEqual((step["state"], step["worker"], step["deadline_ms"], step["attempt"]), ("sleeping", None, None, 1))
        self.assertEqual(wake_due(self.db, 1019), [])
        self.assertEqual(wake_due(self.db, 1), [])
        self.assertIsNone(engine.claim(self.db, "other", 1019))
        with self.assertRaisesRegex(ValueError, "stale lease"):
            complete_claim(self.db, ticket, 21)
        self.assertEqual(wake_due(self.db, 1020), [(run, "wait")])
        self.assertEqual(self.step(run)["attempt"], 1)
        self.assertEqual(wake_due(self.db, 1020), [])
        self.assertEqual(self.finish_one(1020).node, "done")
        self.assertEqual(engine.result(self.db, run), {"done": {"sample": 17, "completed": True}})
        choices = [(kind, time, wake) for kind, _, time, wake in self.events(run) if kind.startswith("step.wait_")]
        self.assertEqual(choices, [("step.wait_armed", 20, 1020), ("step.wait_elapsed", 1020, 1020)])

    def test_bound_on_absolute_deadline_preserves_lease_on_failed_arm(self):
        run = self.start(now=MAX_UTC_MS - 2)
        self.finish_one(MAX_UTC_MS - 2)
        ticket = engine.claim(self.db, "worker", MAX_UTC_MS - 1)
        with self.assertRaisesRegex(ValueError, "UTC"):
            complete_claim(self.db, ticket, MAX_UTC_MS - 1)
        self.assertIsNone(self.timer(run))
        self.assertEqual(self.step(run)["state"], "leased")

    def test_lease_expiry_before_arm_does_not_create_or_extend_timer(self):
        run = self.start()
        self.finish_one(0)
        stale = engine.claim(self.db, "same-worker", 1)
        with closing(connect(self.path)) as restarted:
            live = engine.claim(restarted, "same-worker", 1 + engine.LEASE_MS)
            self.assertGreater(live.epoch, stale.epoch)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                complete_claim(self.db, stale, 1 + engine.LEASE_MS)
            self.assertIsNone(self.timer(run))
            complete_claim(restarted, live, 1 + engine.LEASE_MS)
        self.assertEqual(self.timer(run)["wake_ms"], 1001 + engine.LEASE_MS)
        self.assertEqual(self.step(run)["attempt"], 2)

    def test_wake_contenders_after_reopen_commit_once(self):
        run = self.start(fixture(3, leaf=True))
        self.finish_one(1)
        self.finish_one(2)
        ready = Barrier(2, timeout=5)

        def resume():
            with closing(connect(self.path)) as reopened:
                ready.wait()
                return wake_due(reopened, 9_000)

        with ThreadPoolExecutor(2) as pool:
            calls = [pool.submit(resume), pool.submit(resume)]
            results = [future.result(timeout=8) for future in calls]
        self.assertEqual(sorted(results), [[], [(run, "wait")]])
        self.assertEqual(engine.result(self.db, run), {"wait": {"sample": 17}})
        self.assertEqual([kind for kind, *_ in self.events(run)].count("step.wait_elapsed"), 1)
        self.assertEqual(self.events(run)[-1][0], "run.succeeded")

    def test_atomic_arming_and_wake_event_failures_can_be_retried(self):
        run = self.start(fixture(1))
        self.finish_one(1)
        ticket = engine.claim(self.db, "worker", 2)
        self.db.executescript("""
            CREATE TRIGGER fail_arm BEFORE INSERT ON event WHEN NEW.kind='step.wait_armed'
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaises(sqlite3.IntegrityError):
            complete_claim(self.db, ticket, 2)
        self.assertEqual(self.step(run)["state"], "leased")
        self.assertIsNone(self.timer(run))
        self.db.execute("DROP TRIGGER fail_arm")
        complete_claim(self.db, ticket, 2)
        self.db.executescript("""
            CREATE TRIGGER fail_wake BEFORE INSERT ON event WHEN NEW.kind='step.wait_elapsed'
            BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaises(sqlite3.IntegrityError):
            wake_due(self.db, 3)
        self.assertEqual(self.step(run)["state"], "sleeping")
        self.assertEqual(self.timer(run)["state"], "pending")
        self.assertEqual(self.step(run, "done")["state"], "waiting")
        self.db.execute("DROP TRIGGER fail_wake")
        self.assertEqual(wake_due(self.db, 3), [(run, "wait")])
        self.assertEqual(self.step(run, "done")["state"], "ready")

    def test_cancel_before_or_after_due_commit_and_cancel_is_idempotent(self):
        first = self.start(fixture(1))
        self.finish_one(1)
        self.finish_one(2)
        with closing(connect(self.path)) as operator:
            cancel(operator, first, 3)
            cancel(operator, first, 4)
        self.assertEqual(wake_due(self.db, 4), [])
        self.assertEqual(self.timer(first)["state"], "cancelled")
        self.assertEqual(self.step(first, "done")["state"], "cancelled")
        self.assertEqual([event[0] for event in self.events(first)].count("run.cancelled"), 1)
        second = self.start(fixture(1), now=5)
        self.finish_one(5)
        self.finish_one(6)
        self.assertEqual(wake_due(self.db, 7), [(second, "wait")])
        cancel(self.db, second, 7)
        self.assertEqual(self.timer(second)["state"], "resumed")
        self.assertEqual(self.step(second)["state"], "succeeded")
        self.assertEqual(self.step(second, "done")["state"], "cancelled")
        self.assertIsNone(engine.claim(self.db, "another", 7))

    def test_failure_in_parallel_branch_cancels_pending_wait(self):
        run = self.start(conditional_fixture(), data={"value": 8})
        self.finish_one(0)
        self.finish_one(1)
        parallel = engine.claim(self.db, "first", 2)
        self.assertEqual(parallel.node, "keep")
        self.assertEqual(self.finish_one(3, "second").node, "yes")
        engine.fail(self.db, parallel, 4, transient=False)
        self.assertEqual(self.timer(run, "yes")["state"], "cancelled")
        self.assertEqual(self.step(run, "yes")["state"], "cancelled")
        self.assertEqual(self.step(run, "fallback")["state"], "skipped")
        self.assertIsNone(self.timer(run, "fallback"))
        self.assertEqual(wake_due(self.db, 5000), [])

    def test_simultaneous_cancel_and_wake_have_one_terminal_outcome(self):
        run = self.start(fixture(1, leaf=True))
        self.finish_one(1)
        self.finish_one(2)
        ready = Barrier(2, timeout=5)

        def resume():
            with closing(connect(self.path)) as db:
                ready.wait()
                return wake_due(db, 3)

        def stop():
            with closing(connect(self.path)) as db:
                ready.wait()
                try:
                    cancel(db, run, 3)
                except ValueError as error:
                    self.assertEqual(str(error), "run already terminal")
                    return "conflict"
                return "cancelled"

        with ThreadPoolExecutor(2) as pool:
            wake, cancellation = pool.submit(resume), pool.submit(stop)
            result = wake.result(timeout=8), cancellation.result(timeout=8)
        state = self.db.execute("SELECT state FROM run WHERE id=?", (run,)).fetchone()[0]
        if result[1] == "cancelled":
            self.assertEqual((result[0], state, self.timer(run)["state"]), ([], "cancelled", "cancelled"))
        else:
            self.assertEqual((result[0], state, self.timer(run)["state"]), ([(run, "wait")], "succeeded", "resumed"))
        self.assertIn(self.events(run)[-1][0], ("run.cancelled", "run.succeeded"))

    def test_branch_choice_survives_wait_and_original_revision_is_replayed(self):
        original = self.start(conditional_fixture(), data={"value": 8})
        for now in range(4):
            self.finish_one(now)
        wait = self.timer(original, "yes")
        self.assertEqual(wait["wake_ms"], 503)
        before = [item for item in self.events(original) if item[0] in ("step.branch_selected", "step.skipped")]
        self.assertEqual([event[1] for event in before], ["test", "fallback", "no"])
        self.assertIsNone(self.timer(original, "fallback"))
        self.assertEqual(wake_due(self.db, 503), [(original, "yes")])
        edited = conditional_fixture()
        next(node for node in edited["nodes"] if node["id"] == "yes")["wait_ms"] = 900
        self.assertEqual(publish(self.db, edited), 2)
        repeated = replay(self.db, original, 1_000)
        for now in range(1_000, 1_004):
            self.finish_one(now)
        self.assertEqual(self.timer(repeated, "yes")["wake_ms"], 1_503)
        self.assertEqual(wake_due(self.db, 1_503), [(repeated, "yes")])
        self.assertEqual(engine.result(self.db, repeated), engine.result(self.db, original))
        self.assertEqual([item for item in self.events(original) if item[0] in ("step.branch_selected", "step.skipped")], before)
        self.assertEqual(tuple(self.db.execute("SELECT publication,replay_of FROM run WHERE id=?", (repeated,)).fetchone()), (1, original))

    def test_bounded_wake_batches_are_ordered_by_deadline_then_run(self):
        later = self.start(fixture(2, leaf=True))
        publication = publish(self.db, fixture(1, leaf=True))
        runs = [admit(self.db, "timed", publication, {}, 0) for _ in range(WAKE_BATCH)]
        for _ in range(2 * (len(runs) + 1)):
            self.finish_one(1)
        self.assertEqual(wake_due(self.db, 3), [(run, "wait") for run in runs])
        self.assertEqual(wake_due(self.db, 3), [(later, "wait")])
        self.assertEqual(wake_due(self.db, 3), [])
        with self.assertRaisesRegex(ValueError, "limit"):
            wake_due(self.db, 2, WAKE_BATCH + 1)

    def test_sleepers_use_queue_capacity_but_do_not_prevent_ordinary_claims(self):
        sleeper = self.start(fixture(MAX_WAIT_MS, leaf=True))
        self.finish_one(1)
        self.finish_one(2)
        source = engine.legacy()
        revision = engine.publish(self.db, source)
        other_runs = [admit(self.db, source["id"], revision, {}, 3) for _ in range(MAX_OPEN_RUNS - 1)]
        with self.assertRaisesRegex(ValueError, "capacity"):
            admit(self.db, source["id"], revision, {}, 3)
        self.assertEqual(self.finish_one(4).run, other_runs[0])
        self.assertEqual(self.step(sleeper)["state"], "sleeping")
        cancel(self.db, sleeper, 5)
        self.assertGreater(admit(self.db, source["id"], revision, {}, 5), other_runs[-1])

    def test_legacy_and_conditional_checkpoints_share_store_with_a_pending_wait(self):
        old = engine.legacy()
        revision = engine.publish(self.db, old)
        legacy = admit(self.db, old["id"], revision, {"kept": True}, 1)
        conditional = engine.fixture()
        revision = engine.publish(self.db, conditional)
        routed = admit(self.db, conditional["id"], revision, {"value": 8}, 1)
        sleeper = self.start(fixture(5, leaf=True), now=1)
        while ticket := engine.claim(self.db, "legacy-and-wait", 1):
            complete_claim(self.db, ticket, 1)
        before = self.events(routed)
        with closing(connect(self.path)) as db:
            self.assertEqual(wake_due(db, 6), [(sleeper, "wait")])
            self.assertEqual(engine.result(db, legacy), {"a": {"kept": True, "copy": 1}, "b": {"kept": True, "copy": 2}})
            self.assertEqual(set(engine.result(db, routed)), {"yes", "keep"})
        self.assertEqual(self.events(routed), before)
        self.assertFalse(any(kind.startswith("step.wait_") for kind, *_ in self.events(legacy)))
