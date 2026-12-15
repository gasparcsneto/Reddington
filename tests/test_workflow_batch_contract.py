"""SQLite contract model for bounded batches inside a pure workflow step."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_wait_contract as timed
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

MAX_BATCH_SIZE = 64
MAX_ITEMS = 256
SCHEMA = joins.SCHEMA + """
CREATE TABLE batch_revision (
    workflow TEXT NOT NULL,
    number INTEGER NOT NULL,
    document TEXT NOT NULL,
    PRIMARY KEY(workflow,number),
    FOREIGN KEY(workflow,number) REFERENCES revision(workflow,number)
);
CREATE TABLE batch_progress (
    run INTEGER NOT NULL,
    node TEXT NOT NULL,
    total INTEGER NOT NULL CHECK(total BETWEEN 0 AND 256),
    cursor INTEGER NOT NULL CHECK(cursor BETWEEN 0 AND total),
    state TEXT NOT NULL CHECK(state IN ('working','succeeded','cancelled','dead_letter')),
    CHECK(state<>'succeeded' OR cursor=total),
    PRIMARY KEY(run,node),
    FOREIGN KEY(run,node) REFERENCES step(run,node)
);
CREATE TABLE batch_slice (
    run INTEGER NOT NULL,
    node TEXT NOT NULL,
    first INTEGER NOT NULL,
    next INTEGER NOT NULL CHECK(next>first AND next-first<=64),
    items TEXT NOT NULL,
    PRIMARY KEY(run,node,first),
    FOREIGN KEY(run,node) REFERENCES batch_progress(run,node)
);
ALTER TABLE event ADD COLUMN batch_first INTEGER;
ALTER TABLE event ADD COLUMN batch_next INTEGER;
CREATE TRIGGER close_batches AFTER UPDATE OF state ON run
WHEN NEW.state IN ('cancelled','dead_letter') AND OLD.state IN ('queued','running')
BEGIN
    UPDATE batch_progress SET state=NEW.state WHERE run=NEW.id AND state='working';
END;
"""


def projection(document):
    if not isinstance(document, dict) or type(document.get("schema_version")) is not int or document["schema_version"] != 6:
        raise ValueError("expected workflow IR v6")
    if not isinstance(document.get("nodes"), list):
        raise ValueError("expected workflow nodes")
    nodes = []
    for node in document["nodes"]:
        if not isinstance(node, dict):
            raise ValueError("invalid node")
        if node.get("kind") != "batch":
            nodes.append(node)
            continue
        if set(node) - {"position"} != {"id", "kind", "item_path", "batch_size"}:
            raise ValueError("invalid batch node fields")
        path, limit = node["item_path"], node["batch_size"]
        engine.predicate({"op": "exists", "path": path})
        if type(limit) is not int or not 1 <= limit <= MAX_BATCH_SIZE:
            raise ValueError("invalid batch size")
        nodes.append({key: value for key, value in node.items() if key not in {"item_path", "batch_size"}}
                     | {"kind": "set", "fields": {}})
    projected = document | {"schema_version": 5, "nodes": nodes}
    joins.graph(projected)
    return projected


def publish(db, document):
    projected = projection(document)
    workflow = document["id"]
    with writer(db):
        number = db.execute("SELECT coalesce(max(number),0)+1 FROM revision WHERE workflow=?", (workflow,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (workflow, number, engine.encoded(projected)))
        db.execute("INSERT INTO batch_revision VALUES(?,?,?)", (workflow, number, engine.encoded(document)))
    return number


def enqueue(db, number, payload, now=0):
    with writer(db):
        return joins.enqueue(db, "join-demo", number, payload, timed.utc(now))


def item_list(data, path):
    for key in path:
        if not isinstance(data, dict) or key not in data:
            return None
        data = data[key]
    return data if isinstance(data, list) and len(data) <= MAX_ITEMS else None


def finish(db, ticket, now):
    row = db.execute("""
        SELECT b.document FROM run r JOIN batch_revision b
          ON b.workflow=r.workflow AND b.number=r.publication
        WHERE r.id=?
    """, (ticket.run,)).fetchone()
    if row:
        document = json.loads(row["document"])
        node = next(node for node in document["nodes"] if node["id"] == ticket.node)
        if node["kind"] == "batch":
            advance(db, ticket, now, node)
            return
    joins.finish(db, ticket, now)


def advance(db, ticket, now, spec):
    run, node = ticket.run, ticket.node
    with writer(db):
        engine.live(db, ticket, timed.utc(now))
        checkpoint = joins.inputs(db, run, node)
        if len(checkpoint) != 1 or checkpoint[0]["state"] != "produced":
            raise ValueError("batch requires a resolved source")
        data = item_list(json.loads(checkpoint[0]["output"]), spec["item_path"])
        if data is None:
            engine.terminal(db, run, node, now)
            return
        db.execute("INSERT INTO batch_progress VALUES (?,?,?,0,'working') ON CONFLICT(run,node) DO NOTHING",
                   (run, node, len(data)))
        cursor, total = db.execute("SELECT cursor,total FROM batch_progress WHERE run=? AND node=? AND state='working'",
                                   (run, node)).fetchone()
        if total != len(data):
            raise ValueError("input checkpoint changed")
        limit = min(cursor + spec["batch_size"], total)
        if cursor < limit:
            db.execute("INSERT INTO batch_slice VALUES (?,?,?,?,?)",
                       (run, node, cursor, limit, engine.encoded(data[cursor:limit])))
            if db.execute("UPDATE batch_progress SET cursor=? WHERE run=? AND node=? AND state='working' AND cursor=?",
                          (limit, run, node, cursor)).rowcount != 1:
                raise ValueError("stale batch cursor")
            db.execute("""
                INSERT INTO event(run,node,kind,time_ms,batch_first,batch_next)
                VALUES (?,?,'step.batch_checkpoint',?,?,?)
            """, (run, node, now, cursor, limit))
        if limit != total:
            db.execute("""
                UPDATE step SET state='ready',ready_ms=?,attempt=0,worker=NULL,deadline_ms=NULL
                WHERE run=? AND node=?
            """, (now, run, node))
            return
        rows = db.execute("SELECT items FROM batch_slice WHERE run=? AND node=? ORDER BY first", (run, node))
        result = {"batches": [json.loads(item["items"]) for item in rows], "item_count": total}
        try:
            engine.payload(result)
        except ValueError:
            engine.terminal(db, run, node, now)
            return
        db.execute("UPDATE batch_progress SET state='succeeded' WHERE run=? AND node=?", (run, node))
        joins.complete(db, run, node, result, now)


def fixture(size=5, path=None):
    return {
        "schema_version": 6, "id": "join-demo", "name": "Chunk typed items",
        "nodes": [{"id": "start", "kind": "manual"},
                  {"id": "batch", "kind": "batch", "item_path": path if path is not None else ["items"], "batch_size": size},
                  {"id": "end", "kind": "set", "fields": {"done": True}}],
        "edges": [joins.edge("start", "batch"), joins.edge("batch", "end")],
    }


class WorkflowBatchContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="reddington-batch-")
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "batch.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def start(self, data, size=5, path=None):
        run = enqueue(self.db, publish(self.db, fixture(size, path)), data)
        root = engine.claim(self.db, "root", 0)
        self.assertEqual(root.node, "start")
        finish(self.db, root, 0)
        return run

    def progress(self, run):
        row = self.db.execute("SELECT cursor,total,state FROM batch_progress WHERE run=? AND node='batch'", (run,)).fetchone()
        return tuple(row) if row else None

    def receipts(self, run):
        return [tuple(row) for row in self.db.execute("""
            SELECT batch_first,batch_next FROM event WHERE run=? AND kind='step.batch_checkpoint' ORDER BY seq
        """, (run,))]

    def state(self, run):
        return self.db.execute("SELECT state FROM run WHERE id=?", (run,)).fetchone()[0]

    def claim(self, now=0, worker="batcher"):
        claim = engine.claim(self.db, worker, now)
        self.assertIsNotNone(claim)
        return claim

    def step(self, run, node):
        return tuple(self.db.execute("SELECT state,attempt,epoch FROM step WHERE run=? AND node=?", (run, node)).fetchone())

    def drain(self, now=0):
        for _ in range(MAX_ITEMS + 3):
            ticket = engine.claim(self.db, "driver", now)
            if ticket is None:
                return
            finish(self.db, ticket, now)
        self.fail("unexpected remaining work")

    def test_validate_batch_size_path_version_and_legacy_graph_rules(self):
        for size in (0, -1, 65, 1.0, True, "5"):
            with self.subTest(size=size), self.assertRaises(ValueError):
                publish(self.db, fixture(size))
        for path in ([], [1], [""] * 17, ["a" * 65], "items"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                publish(self.db, fixture(path=path))
        for version in (5, 6.0, True):
            with self.subTest(version=version), self.assertRaises(ValueError):
                publish(self.db, fixture() | {"schema_version": version})
        invalid = fixture()
        invalid["edges"][0].pop("to_port")
        with self.assertRaises(ValueError):
            publish(self.db, invalid)
        self.assertEqual(publish(self.db, fixture(MAX_BATCH_SIZE, ["outer", "items"])), 1)

    def test_eleven_items_in_batches_of_five_preserve_order_and_retry_budget(self):
        items = list(range(11))
        run = self.start({"items": items})
        for low, high in ((0, 5), (5, 10), (10, 11)):
            claim = self.claim()
            self.assertEqual(claim.node, "batch")
            finish(self.db, claim, 0)
            self.assertEqual(self.progress(run), (high, 11, "working" if high < 11 else "succeeded"))
            self.assertEqual(self.receipts(run)[-1], (low, high))
            if high < 11:
                self.assertEqual(self.step(run, "end")[0], "waiting")
                self.assertEqual(self.step(run, "batch")[1], 0)
                self.assertEqual(self.state(run), "running")
        self.drain()
        self.assertEqual(joins.output(self.db, run), {"end": {"batches": [items[:5], items[5:10], items[10:]],
                                                             "item_count": 11, "done": True}})

    def test_empty_and_heterogeneous_arrays_preserve_json_types(self):
        run = self.start({"outer": {"items": []}}, path=["outer", "items"])
        self.drain()
        self.assertEqual(self.progress(run), (0, 0, "succeeded"))
        self.assertEqual(self.receipts(run), [])
        self.assertEqual(joins.output(self.db, run)["end"]["batches"], [])
        items = [1, 1.0, False, None, "text", {"z": [1, 2]}, []]
        run = self.start({"items": items}, size=3)
        self.drain()
        result = joins.output(self.db, run)["end"]["batches"]
        self.assertEqual(result, [items[:3], items[3:6], items[6:]])
        self.assertIs(type(result[0][0]), int)
        self.assertIs(type(result[0][1]), float)

    def test_missing_or_excessive_items_fail_without_starting_a_cursor(self):
        for data in ({}, {"items": {}}, {"items": None}, {"items": list(range(MAX_ITEMS + 1))}):
            run = self.start(data)
            self.drain()
            self.assertEqual(self.state(run), "dead_letter")
            self.assertIsNone(self.progress(run))
            self.assertEqual(self.receipts(run), [])
            self.assertEqual(self.step(run, "end")[0], "cancelled")

    def test_maximum_input_count_completes_in_bounded_passes(self):
        items = list(range(MAX_ITEMS))
        run = self.start({"items": items}, size=MAX_BATCH_SIZE)
        self.drain()
        expected = [(start, start + MAX_BATCH_SIZE) for start in range(0, MAX_ITEMS, MAX_BATCH_SIZE)]
        self.assertEqual(self.receipts(run), expected)
        self.assertEqual(self.progress(run), (MAX_ITEMS, MAX_ITEMS, "succeeded"))
        self.assertEqual(joins.output(self.db, run)["end"]["batches"], [items[start:end] for start, end in expected])

    def test_reopen_recovers_expired_lease_without_repeating_committed_pass(self):
        run = self.start({"items": list(range(9))}, size=3)
        finish(self.db, self.claim(), 0)
        expired = self.claim()
        with closing(connect(self.path)) as worker:
            self.assertIsNone(engine.claim(worker, "replacement", engine.LEASE_MS - 1))
            active = engine.claim(worker, "replacement", engine.LEASE_MS)
            self.assertGreater(active.epoch, expired.epoch)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                finish(worker, expired, engine.LEASE_MS)
            finish(worker, active, engine.LEASE_MS)
        self.drain(engine.LEASE_MS)
        self.assertEqual(self.receipts(run), [(0, 3), (3, 6), (6, 9)])
        self.assertEqual(self.progress(run), (9, 9, "succeeded"))

    def test_transient_retry_budget_is_per_current_range_and_exhaustion_stops(self):
        run = self.start({"items": list(range(9))}, size=3)
        engine.fail(self.db, self.claim(), 0, transient=True)
        self.assertIsNone(self.progress(run))
        self.assertIsNone(engine.claim(self.db, "early", 99))
        finish(self.db, self.claim(100), 100)
        self.assertEqual(self.step(run, "batch")[1], 0)
        for now in (100, 200, 400):
            engine.fail(self.db, self.claim(now), now, transient=True)
        self.assertEqual(self.state(run), "dead_letter")
        self.assertEqual(self.progress(run), (3, 9, "dead_letter"))
        self.assertEqual(self.receipts(run), [(0, 3)])
        self.assertEqual(joins.output(self.db, run), {})

    def test_rollback_includes_the_cursor_slice_event_and_release(self):
        run = self.start({"items": list(range(7))}, size=5)
        finish(self.db, self.claim(), 0)
        last = self.claim()
        self.db.execute("""
            CREATE TRIGGER cut_batch BEFORE INSERT ON event WHEN NEW.kind='step.batch_checkpoint'
            BEGIN SELECT RAISE(ABORT,'batch event fault'); END
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "batch event fault"):
            finish(self.db, last, 0)
        self.assertEqual(self.progress(run), (5, 7, "working"))
        self.assertEqual(self.receipts(run), [(0, 5)])
        self.assertEqual(self.step(run, "end")[0], "waiting")
        self.assertEqual(self.db.execute("SELECT count(*) FROM batch_slice WHERE run=?", (run,)).fetchone()[0], 1)
        self.db.execute("DROP TRIGGER cut_batch")
        finish(self.db, last, 0)
        self.drain()
        self.assertEqual(self.progress(run), (7, 7, "succeeded"))
        self.assertEqual(self.receipts(run), [(0, 5), (5, 7)])

    def test_two_independent_claims_and_cancel_fence_one_cursor(self):
        run = self.start({"items": list(range(9))}, size=3)
        barrier = Barrier(2)

        def attempt(worker):
            with closing(connect(self.path)) as other:
                barrier.wait(timeout=5)
                return engine.claim(other, worker, 0)

        with ThreadPoolExecutor(max_workers=2) as workers:
            tickets = [ticket for ticket in workers.map(attempt, ("worker-a", "worker-b")) if ticket]
        self.assertEqual(len(tickets), 1)
        finish(self.db, tickets[0], 0)
        next_ticket = self.claim()
        timed.cancel(self.db, run, 1)
        with self.assertRaisesRegex(ValueError, "stale lease"):
            finish(self.db, next_ticket, 1)
        self.assertEqual(self.progress(run), (3, 9, "cancelled"))
        self.assertEqual(self.state(run), "cancelled")
        self.assertEqual(self.receipts(run), [(0, 3)])
        self.assertEqual(self.step(run, "end")[0], "cancelled")

    def test_replay_uses_the_original_revision_and_each_run_has_its_own_cursor(self):
        run = self.start({"items": list(range(7))})
        self.drain()
        self.assertEqual(publish(self.db, fixture(2)), 2)
        replayed = joins.replay(self.db, run, 1)
        self.assertIsNone(self.progress(replayed))
        self.drain(1)
        self.assertEqual(self.receipts(replayed), [(0, 5), (5, 7)])
        self.assertEqual(self.receipts(run), [(0, 5), (5, 7)])
        self.assertEqual(joins.output(self.db, replayed), joins.output(self.db, run))
        row = self.db.execute("SELECT publication,replay_of FROM run WHERE id=?", (replayed,)).fetchone()
        self.assertEqual(tuple(row), (1, run))

    def test_final_envelope_obeys_shared_payload_budget_without_partial_output(self):
        run = self.start({"items": ["x" * 65_510]}, size=1)
        self.drain()
        self.assertEqual(self.state(run), "dead_letter")
        self.assertEqual(self.progress(run), (1, 1, "dead_letter"))
        self.assertEqual(self.receipts(run), [(0, 1)])
        self.assertEqual(joins.output(self.db, run), {})
        self.assertEqual(self.step(run, "end")[0], "cancelled")

    def test_open_capacity_applies_while_a_batch_yields_and_another_worker_can_progress(self):
        run = self.start({"items": list(range(9))}, size=3)
        first = self.claim()
        finish(self.db, first, 0)
        batch = self.claim()
        for _ in range(timed.MAX_OPEN_RUNS - 1):
            enqueue(self.db, 1, {"items": []})
        with self.assertRaisesRegex(ValueError, "queue capacity"):
            enqueue(self.db, 1, {"items": []})
        other = self.claim(worker="parallel")
        self.assertNotEqual(other.run, run)
        self.assertEqual(other.node, "start")
        finish(self.db, other, 0)
        finish(self.db, batch, 0)
        self.assertEqual(self.progress(run), (6, 9, "working"))
        self.assertEqual(self.receipts(run), [(0, 3), (3, 6)])

    def test_prior_join_publications_continue_in_the_same_database(self):
        prior = joins.publish(self.db, joins.fixture())
        old = enqueue(self.db, prior, {})
        self.drain()
        snapshot = joins.output(self.db, old)
        self.assertIsNone(self.progress(old))
        current = self.start({"items": [1, 2, 3]}, size=2)
        self.drain()
        self.assertEqual(joins.output(self.db, old), snapshot)
        self.assertEqual(self.progress(current), (3, 3, "succeeded"))
