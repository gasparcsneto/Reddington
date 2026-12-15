"""SQLite reference for pure subworkflow calls pinned to immutable revisions."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_workflow_batch_contract as batches
import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_wait_contract as timed
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

MAX_DEPTH = 4
MAX_TREE_RUNS = 16
RESUME_LIMIT = 32
SCHEMA = batches.SCHEMA.replace(
    "'leased','sleeping','succeeded'", "'leased','sleeping','awaiting_child','succeeded'", 1,
) + """
CREATE TABLE subworkflow_group (
    root INTEGER PRIMARY KEY REFERENCES run(id),
    reserved INTEGER NOT NULL CHECK(reserved BETWEEN 1 AND 16)
);
CREATE TABLE subworkflow_member (
    run INTEGER PRIMARY KEY REFERENCES run(id),
    root INTEGER NOT NULL REFERENCES subworkflow_group(root),
    depth INTEGER NOT NULL CHECK(depth BETWEEN 0 AND 4)
);
CREATE INDEX subworkflow_tree ON subworkflow_member(root,run);
CREATE TABLE subworkflow_call (
    parent INTEGER NOT NULL,
    node TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    child INTEGER NOT NULL UNIQUE REFERENCES subworkflow_member(run),
    state TEXT NOT NULL CHECK(state IN ('pending','resumed','failed','cancelled')),
    PRIMARY KEY(parent,node),
    FOREIGN KEY(parent,node) REFERENCES step(run,node)
);
CREATE INDEX pending_subworkflow ON subworkflow_call(parent,node) WHERE state='pending';
ALTER TABLE event ADD COLUMN related_run INTEGER REFERENCES run(id);
CREATE TRIGGER subworkflow_root_closed AFTER UPDATE OF state ON run
WHEN NEW.state IN ('cancelled','dead_letter') AND OLD.state IN ('queued','running')
AND EXISTS(SELECT 1 FROM subworkflow_group WHERE root=NEW.id)
BEGIN
    UPDATE step SET state='cancelled',worker=NULL,deadline_ms=NULL
    WHERE run IN (SELECT m.run FROM subworkflow_member m JOIN run r ON r.id=m.run
                  WHERE m.root=NEW.id AND (r.id=NEW.id OR r.state IN ('queued','running')))
    AND state IN ('waiting','ready','leased','sleeping','awaiting_child');
    UPDATE run SET state='cancelled' WHERE id<>NEW.id AND state IN ('queued','running')
    AND id IN (SELECT run FROM subworkflow_member WHERE root=NEW.id);
    UPDATE subworkflow_call SET state='cancelled' WHERE state='pending'
    AND parent IN (SELECT run FROM subworkflow_member WHERE root=NEW.id);
END;
"""


def projection(document):
    if not isinstance(document, dict) or type(document.get("schema_version")) is not int or document["schema_version"] != 7:
        raise ValueError("expected workflow IR v7")
    if not isinstance(document.get("nodes"), list):
        raise ValueError("expected workflow nodes")
    nodes = []
    for node in document["nodes"]:
        if not isinstance(node, dict):
            raise ValueError("invalid node")
        if node.get("kind") != "call":
            nodes.append(node)
            continue
        if (set(node) - {"position"} != {"id", "kind", "workflow_id", "revision"}
                or not engine.identifier(node["workflow_id"]) or type(node["revision"]) is not int
                or not 1 <= node["revision"] <= (1 << 53) - 1):
            raise ValueError("call requires a workflow and an exact positive revision")
        nodes.append({key: value for key, value in node.items() if key not in {"workflow_id", "revision"}}
                     | {"kind": "set", "fields": {}})
    return batches.projection(document | {"schema_version": 6, "nodes": nodes})


def pinned(db, workflow, number):
    row = db.execute("""
        SELECT coalesce(b.document,v.document) FROM revision v LEFT JOIN batch_revision b
         ON b.workflow=v.workflow AND b.number=v.number
        WHERE v.workflow=? AND v.number=?
    """, (workflow, number)).fetchone()
    if row is None:
        raise ValueError("a pinned publication is required")
    document = json.loads(row[0])
    if document["schema_version"] not in (5, 6, 7):
        raise ValueError("only qualified pure IR v5–v7 targets are supported")
    return document


def reserve_tree(db, document, ancestry=()):
    workflow = document["id"]
    if workflow in ancestry:
        raise ValueError("recursive workflow dependency")
    if len(ancestry) > MAX_DEPTH:
        raise ValueError("subworkflow nesting limit")
    total = 1
    for node in document["nodes"]:
        if node["kind"] != "call":
            continue
        child = pinned(db, node["workflow_id"], node["revision"])
        total += reserve_tree(db, child, (*ancestry, workflow))
        if total > MAX_TREE_RUNS:
            raise ValueError("subworkflow reserve limit")
    return total


def publish(db, document):
    projected = projection(document)
    workflow = document["id"]
    with writer(db):
        reserve_tree(db, document)
        number = db.execute("SELECT coalesce(max(number),0)+1 FROM revision WHERE workflow=?", (workflow,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (workflow, number, engine.encoded(projected)))
        db.execute("INSERT INTO batch_revision VALUES(?,?,?)", (workflow, number, engine.encoded(document)))
    return number


def capacity_used(db):
    return db.execute("""
        SELECT coalesce((
            SELECT sum(g.reserved) FROM subworkflow_group g JOIN run r ON r.id=g.root
            WHERE r.state IN ('queued','running')
        ),0) + (
            SELECT count(*) FROM run r WHERE r.state IN ('queued','running')
            AND NOT EXISTS(SELECT 1 FROM subworkflow_member m WHERE m.run=r.id)
        )
    """).fetchone()[0]


def admit_within(db, workflow, revision, payload, now, replay_of=None):
    reserve = reserve_tree(db, pinned(db, workflow, revision))
    if capacity_used(db) + reserve > timed.MAX_OPEN_RUNS:
        raise ValueError("shared queue capacity")
    root = joins.enqueue(db, workflow, revision, payload, timed.utc(now), replay_of)
    db.execute("INSERT INTO subworkflow_group VALUES(?,?)", (root, reserve))
    db.execute("INSERT INTO subworkflow_member VALUES(?,?,0)", (root, root))
    return root


def admit(db, revision, payload, now=0):
    with writer(db):
        return admit_within(db, "parent", revision, payload, now)


def replay(db, root, now):
    with writer(db):
        row = db.execute("""
            SELECT r.workflow,r.publication,r.input,r.state FROM run r
            JOIN subworkflow_group g ON g.root=r.id WHERE r.id=?
        """, (root,)).fetchone()
        if row is None or row["state"] in ("queued", "running"):
            raise ValueError("expected a terminal root workflow")
        return admit_within(db, row["workflow"], row["publication"], json.loads(row["input"]), now, root)


def call_event(db, parent, node, child, event, now):
    db.execute("INSERT INTO event(run,node,kind,time_ms,related_run) VALUES(?,?,?,?,?)",
               (parent, node, event, now, child))


def dispatch(db, ticket, now):
    location = db.execute("SELECT workflow,publication FROM run WHERE id=?", (ticket.run,)).fetchone()
    spec = pinned(db, location["workflow"], location["publication"])
    node = next(node for node in spec["nodes"] if node["id"] == ticket.node)
    if node["kind"] != "call":
        batches.finish(db, ticket, now)
        return None
    with writer(db):
        engine.live(db, ticket, timed.utc(now))
        member = db.execute("SELECT root,depth FROM subworkflow_member WHERE run=?", (ticket.run,)).fetchone()
        root, depth = member
        if depth >= MAX_DEPTH:
            raise ValueError("subworkflow nesting limit")
        reserved, admitted = db.execute("""
            SELECT g.reserved,(SELECT count(*) FROM subworkflow_member WHERE root=g.root)
            FROM subworkflow_group g JOIN run r ON r.id=g.root AND r.state='running' WHERE g.root=?
        """, (root,)).fetchone()
        if admitted >= reserved:
            raise ValueError("subworkflow reserve exhausted")
        checkpoint = joins.inputs(db, ticket.run, ticket.node)
        if len(checkpoint) != 1 or checkpoint[0]["state"] != "produced":
            raise ValueError("call requires a confirmed predecessor")
        payload = json.loads(checkpoint[0]["output"])
        child = joins.enqueue(db, node["workflow_id"], node["revision"], payload, now)
        db.execute("INSERT INTO subworkflow_member VALUES(?,?,?)", (child, root, depth+1))
        db.execute("INSERT INTO subworkflow_call VALUES(?,?,?,?,'pending')",
                   (ticket.run, ticket.node, ticket.epoch, child))
        db.execute("UPDATE step SET state='awaiting_child',worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
                   (ticket.run, ticket.node))
        call_event(db, ticket.run, ticket.node, child, "step.child_admitted", now)
        return child


def cancel_open(db, root, now):
    active = db.execute("""
        SELECT r.id FROM run r JOIN subworkflow_member m ON m.run=r.id
        WHERE m.root=? AND r.state IN ('queued','running') ORDER BY m.depth DESC,r.id
    """, (root,)).fetchall()
    for (run,) in active:
        db.execute("UPDATE step SET state='cancelled',worker=NULL,deadline_ms=NULL WHERE run=? AND state IN ('waiting','ready','leased','sleeping','awaiting_child')",
                   (run,))
        db.execute("UPDATE run SET state='cancelled' WHERE id=?", (run,))
        engine.event(db, run, "run.cancelled", now)
    db.execute("UPDATE subworkflow_call SET state='cancelled' WHERE state='pending' AND parent IN (SELECT run FROM subworkflow_member WHERE root=?)",
               (root,))


def cancel(db, root, now):
    with writer(db):
        row = db.execute("SELECT state FROM run JOIN subworkflow_group g ON g.root=run.id WHERE run.id=?", (root,)).fetchone()
        if row is None or row["state"] not in ("queued", "running", "cancelled"):
            raise ValueError("expected an open root workflow")
        if row["state"] != "cancelled":
            cancel_open(db, root, now)


def fail_ancestors(db, parent, node, child, now):
    root = db.execute("SELECT root FROM subworkflow_member WHERE run=?", (parent,)).fetchone()[0]
    while True:
        db.execute("UPDATE subworkflow_call SET state='failed' WHERE parent=? AND node=?", (parent, node))
        call_event(db, parent, node, child, "step.child_failed", now)
        engine.terminal(db, parent, node, now)
        db.execute("UPDATE step SET state='cancelled' WHERE run=? AND state='awaiting_child'", (parent,))
        link = db.execute("SELECT parent,node,child FROM subworkflow_call WHERE child=? AND state='pending'",
                          (parent,)).fetchone()
        if link is None:
            break
        parent, node, child = link
    cancel_open(db, root, now)


def resume(db, now):
    with writer(db):
        rows = db.execute("""
            SELECT c.parent,c.node,c.child,c.epoch,r.state FROM subworkflow_call c
            JOIN run r ON r.id=c.child WHERE c.state='pending'
              AND r.state IN ('succeeded','dead_letter','cancelled')
            ORDER BY c.parent,c.node LIMIT ?
        """, (RESUME_LIMIT,)).fetchall()
        completed = 0
        for parent, node, child, epoch, child_state in rows:
            eligible = db.execute("""
                SELECT 1 FROM subworkflow_call c JOIN run r ON r.id=c.parent
                JOIN step s ON s.run=c.parent AND s.node=c.node
                WHERE c.parent=? AND c.node=? AND c.state='pending' AND c.epoch=?
                  AND r.state='running' AND s.state='awaiting_child' AND s.epoch=c.epoch
            """, (parent, node, epoch)).fetchone()
            if eligible is None:
                continue
            if child_state != "succeeded":
                fail_ancestors(db, parent, node, child, now)
                completed += 1
                continue
            output = {"outputs": joins.output(db, child)}
            try:
                engine.payload(output)
            except ValueError:
                fail_ancestors(db, parent, node, child, now)
                completed += 1
                continue
            db.execute("UPDATE subworkflow_call SET state='resumed' WHERE parent=? AND node=?", (parent, node))
            call_event(db, parent, node, child, "step.child_resumed", now)
            joins.complete(db, parent, node, output, now)
            completed += 1
        return completed


def callee(workflow="child", value=None):
    fields = {} if value is None else {"child": value}
    return {
        "schema_version": 5, "id": workflow, "name": "Pinned child",
        "nodes": [{"id": "start", "kind": "manual"}, {"id": "leaf", "kind": "set", "fields": fields}],
        "edges": [joins.edge("start", "leaf")],
    }


def caller(workflow="parent", child="child", revision=1, count=1):
    return {
        "schema_version": 7, "id": workflow, "name": "Call pinned publication",
        "nodes": [{"id": "start", "kind": "manual"}] + [
            {"id": f"invoke-{index}", "kind": "call", "workflow_id": child, "revision": revision}
            for index in range(count)
        ],
        "edges": [joins.edge("start", f"invoke-{index}") for index in range(count)],
    }


class SubworkflowContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="reddington-subworkflow-")
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "call.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def prepare(self, data=None, child=None, parent=None):
        joins.publish(self.db, child or callee())
        root = admit(self.db, publish(self.db, parent or caller()), data if data is not None else {})
        self.assertEqual(self.dispatch_next()[0].node, "start")
        return root

    def dispatch_next(self, now=0):
        ticket = engine.claim(self.db, "worker", now)
        self.assertIsNotNone(ticket)
        return ticket, dispatch(self.db, ticket, now)

    def drive(self, now=0):
        for _ in range(100):
            resumed = resume(self.db, now)
            ticket = engine.claim(self.db, "driver", now)
            if ticket is None and not resumed:
                return
            if ticket is not None:
                dispatch(self.db, ticket, now)
        self.fail("unexpected work after bounded drain")

    def state(self, run):
        return self.db.execute("SELECT state FROM run WHERE id=?", (run,)).fetchone()[0]

    def step(self, run, node):
        return tuple(self.db.execute("SELECT state,attempt,epoch FROM step WHERE run=? AND node=?", (run, node)).fetchone())

    def links(self, event, parent):
        return [row[0] for row in self.db.execute(
            "SELECT related_run FROM event WHERE kind=? AND run=? ORDER BY seq", (event, parent))]

    def test_publication_requires_a_pure_pinned_revision_and_safe_reference(self):
        for revision in (None, True, 1.0, 0, -1, 9007199254740992, 1):
            with self.subTest(revision=revision), self.assertRaises(ValueError):
                publish(self.db, caller(revision=revision))
        too_old = engine.legacy()
        engine.publish(self.db, too_old)
        with self.assertRaisesRegex(ValueError, "qualified pure"):
            publish(self.db, caller(child=too_old["id"]))
        joins.publish(self.db, callee("parent"))
        with self.assertRaisesRegex(ValueError, "recursive"):
            publish(self.db, caller(child="parent"))
        for doc in (caller(child="p3"), caller("p3", "p2"), caller("p2", "p1")):
            # Future references are never publishable.
            with self.assertRaises(ValueError):
                publish(self.db, doc)
        joins.publish(self.db, callee())
        bad = caller()
        bad["nodes"][1]["provider"] = "arbitrary"
        with self.assertRaises(ValueError):
            publish(self.db, bad)

    def test_depth_and_worst_case_reservation_are_bounded(self):
        joins.publish(self.db, callee())
        target = "child"
        for depth in range(1, MAX_DEPTH + 1):
            workflow = f"layer-{depth}"
            publish(self.db, caller(workflow, target))
            target = workflow
        with self.assertRaisesRegex(ValueError, "nesting"):
            publish(self.db, caller("parent", target))
        with self.assertRaisesRegex(ValueError, "reserve"):
            publish(self.db, caller(count=MAX_TREE_RUNS))
        accepted = publish(self.db, caller(count=MAX_TREE_RUNS - 1))
        with writer(self.db):
            self.assertEqual(reserve_tree(self.db, pinned(self.db, "parent", accepted)), MAX_TREE_RUNS)

    def test_maximum_depth_returns_typed_output_through_each_parent(self):
        joins.publish(self.db, callee())
        target = "child"
        for depth in range(1, MAX_DEPTH + 1):
            workflow = f"layer-{depth}"
            revision = publish(self.db, caller(workflow, target))
            target = workflow
        with writer(self.db):
            run = admit_within(self.db, target, revision, {"typed":1.0}, 0)
        self.assertEqual(capacity_used(self.db), MAX_DEPTH + 1)
        self.drive()
        data = joins.output(self.db, run)
        for _ in range(MAX_DEPTH):
            data = data["invoke-0"]["outputs"]
        self.assertEqual(data["leaf"]["typed"], 1.0)
        self.assertIs(type(data["leaf"]["typed"]), float)
        self.assertEqual(capacity_used(self.db), 0)

    def test_parent_waits_without_a_lease_and_admits_child_only_once(self):
        root = self.prepare({"value": 314})
        original = capacity_used(self.db)
        ticket, child = self.dispatch_next()
        self.assertEqual((ticket.node, self.step(root, ticket.node)), ("invoke-0", ("awaiting_child", 1, 1)))
        self.assertEqual(self.state(child), "queued")
        self.assertEqual(capacity_used(self.db), original)
        with self.assertRaisesRegex(ValueError, "stale lease"):
            dispatch(self.db, ticket, 0)
        self.assertEqual(self.links("step.child_admitted", root), [child])
        self.drive()
        self.assertEqual(joins.output(self.db, root), {"invoke-0": {"outputs": {"leaf": {"value": 314}}}})
        self.assertEqual(self.links("step.child_resumed", root), [child])
        self.assertEqual(capacity_used(self.db), 0)

    def test_child_result_remains_durable_across_reopen_and_resumes_once(self):
        root = self.prepare({"value": 1.0})
        _, child = self.dispatch_next()
        self.assertEqual(self.dispatch_next()[0].run, child)
        self.assertEqual(self.dispatch_next()[0].run, child)
        self.assertEqual((self.state(child), self.state(root)), ("succeeded", "running"))
        with closing(connect(self.path)) as worker:
            self.assertEqual(resume(worker, 1), 1)
            self.assertEqual(resume(worker, 1), 0)
        self.assertEqual(self.state(root), "succeeded")
        self.assertIs(type(joins.output(self.db, root)["invoke-0"]["outputs"]["leaf"]["value"]), float)
        self.assertEqual(self.links("step.child_resumed", root), [child])

    def test_child_can_use_an_older_batch_publication_under_the_same_reservation(self):
        document = batches.fixture(size=2)
        document["id"] = "child"
        batches.publish(self.db, document)
        root = admit(self.db, publish(self.db, caller()), {"items":[1,2,3]})
        self.drive()
        child = self.links("step.child_admitted", root)[0]
        self.assertEqual(self.state(child), "succeeded")
        view = joins.output(self.db, root)["invoke-0"]["outputs"]["end"]
        self.assertEqual(view, {"batches":[[1,2],[3]], "done":True, "item_count":3})
        self.assertEqual(capacity_used(self.db), 0)

    def test_child_admission_rolls_back_with_event_and_retry_reuses_the_same_lease(self):
        root = self.prepare()
        ticket = engine.claim(self.db, "worker", 0)
        self.db.execute("""
            CREATE TRIGGER reject_child_event BEFORE INSERT ON event WHEN NEW.kind='step.child_admitted'
            BEGIN SELECT RAISE(ABORT,'child event fault'); END
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "child event fault"):
            dispatch(self.db, ticket, 0)
        self.assertEqual(self.step(root, ticket.node), ("leased", 1, 1))
        self.assertEqual(self.db.execute("SELECT count(*) FROM subworkflow_member").fetchone()[0], 1)
        self.assertEqual(self.links("step.child_admitted", root), [])
        self.db.execute("DROP TRIGGER reject_child_event")
        child = dispatch(self.db, ticket, 0)
        self.assertEqual(self.links("step.child_admitted", root), [child])
        self.drive()
        self.assertEqual(self.state(root), "succeeded")

    def test_concurrent_reconcilers_have_one_parent_result(self):
        root = self.prepare()
        _, child = self.dispatch_next()
        self.dispatch_next()
        self.dispatch_next()
        barrier = Barrier(2)

        def reconcile():
            with closing(connect(self.path)) as other:
                barrier.wait(timeout=5)
                return resume(other, 1)

        with ThreadPoolExecutor(max_workers=2) as group:
            observed = [group.submit(reconcile), group.submit(reconcile)]
            self.assertEqual(sorted(item.result() for item in observed), [0, 1])
        self.assertEqual(self.links("step.child_resumed", root), [child])
        self.assertEqual(self.state(root), "succeeded")

    def test_parent_resume_rolls_back_when_its_event_cannot_commit(self):
        root = self.prepare()
        _, child = self.dispatch_next()
        self.dispatch_next()
        self.dispatch_next()
        self.db.execute("""
            CREATE TRIGGER reject_child_resume BEFORE INSERT ON event WHEN NEW.kind='step.child_resumed'
            BEGIN SELECT RAISE(ABORT,'resume event fault'); END
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "resume event fault"):
            resume(self.db, 1)
        self.assertEqual(self.step(root, "invoke-0"), ("awaiting_child", 1, 1))
        self.assertEqual(self.db.execute("SELECT state FROM subworkflow_call WHERE child=?", (child,)).fetchone()[0],
                         "pending")
        self.db.execute("DROP TRIGGER reject_child_resume")
        with closing(connect(self.path)) as other:
            self.assertEqual(resume(other, 1), 1)
        self.assertEqual(self.links("step.child_resumed", root), [child])
        self.assertEqual(self.state(root), "succeeded")

    def test_cancel_root_closes_a_leased_child_and_blocks_direct_child_cancel(self):
        root = self.prepare()
        _, child = self.dispatch_next()
        leased = engine.claim(self.db, "child-worker", 0)
        self.assertEqual(leased.run, child)
        with self.assertRaisesRegex(ValueError, "open root"):
            cancel(self.db, child, 1)
        cancel(self.db, root, 1)
        cancel(self.db, root, 1)
        with self.assertRaisesRegex(ValueError, "stale lease"):
            dispatch(self.db, leased, 1)
        self.assertEqual((self.state(root), self.state(child)), ("cancelled", "cancelled"))
        self.assertEqual(self.links("step.child_resumed", root), [])
        self.assertEqual(capacity_used(self.db), 0)

    def test_nested_child_failure_propagates_and_releases_tree_capacity(self):
        joins.publish(self.db, callee())
        publish(self.db, caller("middle"))
        root = admit(self.db, publish(self.db, caller(child="middle")), {})
        self.dispatch_next()
        _, child = self.dispatch_next()
        self.dispatch_next()
        _, grandchild = self.dispatch_next()
        leased = engine.claim(self.db, "faulty", 0)
        self.assertEqual(leased.run, grandchild)
        engine.fail(self.db, leased, 0, transient=False)
        self.assertEqual(resume(self.db, 0), 1)
        self.assertEqual([self.state(run) for run in (root, child, grandchild)], ["dead_letter"] * 3)
        self.assertEqual(self.links("step.child_failed", root), [child])
        self.assertEqual(self.links("step.child_failed", child), [grandchild])
        self.assertEqual(capacity_used(self.db), 0)

    def test_failure_in_root_sibling_closes_the_pending_child(self):
        parent = caller()
        parent["nodes"].append({"id": "z-fail", "kind": "set", "fields": {}})
        parent["edges"].append(joins.edge("start", "z-fail"))
        root = self.prepare(parent=parent)
        _, child = self.dispatch_next()
        leased = engine.claim(self.db, "faulty", 0)
        self.assertEqual((leased.run, leased.node), (root, "z-fail"))
        engine.fail(self.db, leased, 0, transient=False)
        self.assertEqual(self.state(root), "dead_letter")
        self.assertEqual(self.state(child), "cancelled")
        self.assertEqual(self.links("step.child_resumed", root), [])
        self.assertEqual(capacity_used(self.db), 0)

    def test_replay_pins_both_parent_and_child_revisions(self):
        root = self.prepare({"source": "input"}, callee(value=314))
        self.drive()
        self.assertEqual(joins.publish(self.db, callee(value=999)), 2)
        self.assertEqual(publish(self.db, caller(revision=2)), 2)
        other = replay(self.db, root, 1)
        self.drive(1)
        self.assertEqual(joins.output(self.db, root), joins.output(self.db, other))
        old, updated = (self.links("step.child_admitted", run)[0] for run in (root, other))
        self.assertNotEqual(old, updated)
        self.assertEqual(self.db.execute("SELECT publication FROM run WHERE id=?", (updated,)).fetchone()[0], 1)
        self.assertEqual(joins.output(self.db, other)["invoke-0"]["outputs"]["leaf"]["child"], 314)

    def test_reserved_tree_can_admit_its_child_when_the_pool_is_full(self):
        root = self.prepare()
        joins.publish(self.db, callee("independent"))
        with writer(self.db):
            for _ in range(timed.MAX_OPEN_RUNS - 2):
                admit_within(self.db, "independent", 1, {}, 0)
        self.assertEqual(capacity_used(self.db), timed.MAX_OPEN_RUNS)
        with self.assertRaisesRegex(ValueError, "shared queue capacity"):
            with writer(self.db):
                admit_within(self.db, "independent", 1, {}, 0)
        # Reserve is already charged to the root. The child uses one of its slots.
        _, child = self.dispatch_next()
        self.assertEqual(self.state(child), "queued")
        self.assertEqual(capacity_used(self.db), timed.MAX_OPEN_RUNS)
        cancel(self.db, root, 1)
        self.assertEqual(capacity_used(self.db), timed.MAX_OPEN_RUNS - 2)
        self.assertEqual(self.state(child), "cancelled")

    def test_child_output_envelope_must_fit_existing_payload_limit(self):
        root = self.prepare({"large": "x" * 65_518})
        self.drive()
        child = self.links("step.child_admitted", root)[0]
        self.assertEqual(self.state(child), "succeeded")
        self.assertEqual(self.state(root), "dead_letter")
        self.assertEqual(self.links("step.child_failed", root), [child])
        self.assertEqual(self.links("step.child_resumed", root), [])
