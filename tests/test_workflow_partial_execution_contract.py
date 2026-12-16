"""Reference model for manual execution through one selected workflow node."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_subworkflow_contract as calls
import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_wait_contract as timed
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

SCHEMA = joins.SCHEMA + """
CREATE TABLE execution_plan (
    run INTEGER PRIMARY KEY REFERENCES run(id),
    document TEXT NOT NULL
);
CREATE TABLE admission_key (
    workflow TEXT NOT NULL,
    key TEXT NOT NULL,
    run INTEGER NOT NULL REFERENCES run(id),
    PRIMARY KEY(workflow,key)
);
CREATE TABLE effect_link (run INTEGER PRIMARY KEY REFERENCES run(id));
"""


def topology(document):
    if document["schema_version"] == 7:
        return joins.graph(calls.projection(document))
    return joins.graph(document)


def projection(document, target=None):
    _, nodes, _ = topology(document)
    if target is None:
        members = set(nodes)
    else:
        if target not in nodes:
            raise ValueError("unknown destination node")
        parents = {key: [] for key in nodes}
        for edge in document["edges"]:
            parents[edge["to"]].append(edge["from"])
        members = set()
        pending = [target]
        while pending:
            node = pending.pop()
            if node not in members:
                members.add(node)
                pending.extend(parents[node])
        actual = {node["id"]: node["kind"] for node in document["nodes"]}
        if any(actual[node] == "call" for node in members):
            raise ValueError("selected ancestors include a subworkflow call")
    edges = [edge for edge in document["edges"] if edge["to"] in members and edge["from"] in members]
    return {"version": 1, "target": target, "nodes": sorted(members),
            "edges": sorted(edges, key=lambda edge: (edge["to"], edge["to_port"], edge["from"], edge["from_port"]))}


def publish(db, document):
    topology(document)
    with writer(db):
        workflow = document["id"]
        number = db.execute("SELECT coalesce(max(number),0)+1 FROM revision WHERE workflow=?",
                            (workflow,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (workflow, number, engine.encoded(document)))
        return number


def pinned(db, workflow, publication):
    if type(publication) is not int or publication < 1:
        raise ValueError("select an explicit positive revision")
    row = db.execute("SELECT document FROM revision WHERE workflow=? AND number=?",
                     (workflow, publication)).fetchone()
    if row is None:
        raise LookupError("publication missing")
    return json.loads(row["document"])


def enqueue(db, document, revision, plan, serialized_input, now, source=None, request_key=None):
    if db.execute("SELECT count(*) FROM run WHERE state IN ('queued','running')").fetchone()[0] >= timed.MAX_OPEN_RUNS:
        raise ValueError("queue capacity")
    root, _, ports = topology(document)
    workflow = document["id"]
    run = db.execute("INSERT INTO run(workflow,publication,input,replay_of) VALUES(?,?,?,?)",
                     (workflow, revision, serialized_input, source)).lastrowid
    db.execute("INSERT INTO execution_plan VALUES(?,?)", (run, engine.encoded(plan)))
    db.executemany("INSERT INTO step(run,node,state,ready_ms) VALUES(?,?,?,?)", [
        (run, node, "ready" if node == root else "waiting", now if node == root else None)
        for node in plan["nodes"]
    ])
    db.executemany("INSERT INTO input_edge(run,target,port,ordinal,source,source_port) VALUES(?,?,?,?,?,?)", [
        (run, edge["to"], edge["to_port"], ports[edge["to"]].index(edge["to_port"]), edge["from"], edge["from_port"])
        for edge in plan["edges"]
    ])
    if request_key is not None:
        db.execute("INSERT INTO admission_key VALUES(?,?,?)", (workflow, request_key, run))
    engine.event(db, run, "run.queued" if source is None else "run.replayed", now)
    return run


def submit(db, workflow, revision, target, value, *, key=None, now=0):
    serialized_input = engine.encoded(engine.payload(value))
    with writer(db):
        selected = pinned(db, workflow, revision)
        if key is not None:
            previous = db.execute("""
                SELECT r.id,r.publication,r.input,p.document FROM admission_key k
                JOIN run r ON r.id=k.run JOIN execution_plan p ON p.run=r.id
                WHERE k.workflow=? AND k.key=?
            """, (workflow, key)).fetchone()
            if previous:
                original = json.loads(previous["document"])
                if (previous["publication"], original["target"], previous["input"]) != (
                        revision, target, serialized_input):
                    raise ValueError("idempotency scope differs")
                return previous["id"], True
        plan = projection(selected, target)
        run = enqueue(db, selected, revision, plan, serialized_input, now, request_key=key)
        return run, False


def replay(db, run, now=0):
    with writer(db):
        source = db.execute("""
            SELECT r.workflow,r.publication,r.input,r.state,p.document FROM run r JOIN execution_plan p ON p.run=r.id
            WHERE r.id=?
        """, (run,)).fetchone()
        if source is None or source["state"] in ("queued", "running"):
            raise ValueError("source is missing or open")
        document = pinned(db, source["workflow"], source["publication"])
        return enqueue(db, document, source["publication"], json.loads(source["document"]),
                       source["input"], now, source=run)


def visibility(db, run):
    row = db.execute("""
        SELECT r.state,r.publication,p.document FROM run r JOIN execution_plan p ON p.run=r.id WHERE r.id=?
    """, (run,)).fetchone()
    plan = json.loads(row["document"])
    if plan["target"] is None:
        return row["state"], row["publication"], None, joins.output(db, run)
    target = db.execute("SELECT state,output FROM step WHERE run=? AND node=?", (run, plan["target"])).fetchone()
    output = {plan["target"]: json.loads(target["output"])} if target["state"] == "succeeded" else {}
    return row["state"], row["publication"], target["state"], output


def bind_effect(db, run):
    with writer(db):
        state, _, target, _ = visibility(db, run)
        if target is not None or state != "succeeded":
            raise PermissionError("external effects require a successful integral run")
        db.execute("INSERT INTO effect_link VALUES(?)", (run,))


def drain(db, now=0):
    for _ in range(engine.MAX_NODES):
        ticket = engine.claim(db, "model", now)
        if ticket is None:
            return
        joins.finish(db, ticket, now)
    raise AssertionError("unsettled graph")


class PartialExecutionContractTests(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "partial.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def test_admission_omits_children_and_unrelated_branches(self):
        workflow = joins.fixture()
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "left", {"typed": 1.0})
        drain(self.db)
        present = [item["node"] for item in self.db.execute("SELECT node FROM step WHERE run=? ORDER BY node", (run,))]
        self.assertEqual(present, ["left", "start"])
        self.assertEqual(visibility(self.db, run), ("succeeded", 1, "succeeded", {"left": {"typed": 1.0, "route": "left"}}))
        self.assertIs(type(visibility(self.db, run)[3]["left"]["typed"]), float)
        root, _ = submit(self.db, workflow["id"], revision, "start", {"amount": 9})
        drain(self.db)
        self.assertEqual(visibility(self.db, root)[3], {"start": {"amount": 9}})

    def test_condition_skips_destination_without_leaking_other_branch_output(self):
        workflow = joins.fixture(conditional=True)
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "left", {})
        drain(self.db)
        self.assertEqual(visibility(self.db, run), ("succeeded", revision, "skipped", {}))
        self.assertIsNone(self.db.execute("SELECT 1 FROM step WHERE run=? AND node='right'", (run,)).fetchone())

    def test_join_keeps_named_input_order_and_a_skipped_slot(self):
        workflow = joins.fixture(conditional=True)
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "join", {"enabled": True})
        drain(self.db)
        view = visibility(self.db, run)
        self.assertEqual(view, ("succeeded", revision, "succeeded", {"join": {"inputs": [
            {"port": "later", "state": "skipped"},
            {"port": "earlier", "state": "produced", "value": {"enabled": True, "route": "left"}},
        ]}}))
        self.assertIsNone(self.db.execute("SELECT 1 FROM step WHERE run=? AND node='output'", (run,)).fetchone())

    def test_selection_depends_on_topology_and_rejects_protected_ancestors(self):
        workflow = joins.fixture()
        expected = projection(workflow, "join")
        self.assertEqual(projection(workflow | {"nodes": workflow["nodes"][::-1], "edges": workflow["edges"][::-1]}, "join"),
                         expected)
        with self.assertRaisesRegex(ValueError, "unknown destination"):
            projection(workflow, "unknown")
        call_node = {"id": "service", "kind": "call", "workflow_id": "child", "revision": 1}
        related = workflow | {"schema_version": 7, "nodes": workflow["nodes"] + [call_node],
                              "edges": workflow["edges"] + [joins.edge("left", "service")]}
        self.assertEqual(projection(related, "left")["nodes"], ["left", "start"])
        revision = publish(self.db, related)
        run, _ = submit(self.db, related["id"], revision, "left", {})
        drain(self.db)
        self.assertEqual(visibility(self.db, run)[3], {"left": {"route": "left"}})
        with self.assertRaisesRegex(ValueError, "subworkflow call"):
            projection(related, "service")

    def test_idempotency_binds_mode_target_revision_and_input(self):
        workflow = joins.fixture()
        revision = publish(self.db, workflow)
        first = submit(self.db, workflow["id"], revision, "left", {"typed": 1.0}, key="same")
        self.assertEqual(submit(self.db, workflow["id"], revision, "left", {"typed": 1.0}, key="same"),
                         (first[0], True))
        new_revision = publish(self.db, workflow)
        for target, number, value in [(None, revision, 1.0), ("right", revision, 1.0),
                                      ("left", new_revision, 1.0), ("left", revision, 1)]:
            with self.subTest(target=target, publication=number, typed=value), self.assertRaisesRegex(ValueError, "idempotency"):
                submit(self.db, workflow["id"], number, target, {"typed": value}, key="same")

    def test_replay_reuses_own_plan_and_recomputes_current_scope_inputs(self):
        workflow = joins.fixture()
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "left", {"value": 7})
        drain(self.db)
        updated = joins.fixture()
        updated["nodes"][1]["fields"] = {"route":"changed"}
        later = publish(self.db, updated)
        with closing(connect(self.path)) as reopened:
            repeated = replay(reopened, run, 4)
            independent, _ = submit(reopened, workflow["id"], later, "left", {"value": 9}, now=4)
            drain(reopened, 4)
            self.assertEqual(visibility(reopened, repeated), visibility(reopened, run))
            self.assertEqual(visibility(reopened, independent)[3], {"left": {"route": "changed", "value": 9}})

    def test_competing_admissions_and_rollback_leave_one_complete_plan(self):
        workflow = joins.fixture()
        revision = publish(self.db, workflow)
        self.db.executescript("""
            CREATE TRIGGER injected_admission BEFORE INSERT ON event WHEN NEW.kind='run.queued'
            BEGIN SELECT RAISE(ABORT,'controlled plan write failure'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "controlled plan write failure"):
            submit(self.db, workflow["id"], revision, "join", {}, key="joint")
        for table in ("run", "step", "input_edge", "execution_plan", "admission_key"):
            self.assertEqual(self.db.execute(f"SELECT count(*) FROM {table}").fetchone()[0], 0)
        self.db.execute("DROP TRIGGER injected_admission")
        barrier = Barrier(2, timeout=5)

        def contender():
            with closing(connect(self.path)) as db:
                barrier.wait()
                return submit(db, workflow["id"], revision, "join", {}, key="joint")

        with ThreadPoolExecutor(2) as pool:
            futures = [pool.submit(contender) for _ in range(2)]
            first, second = (future.result() for future in futures)
        self.assertEqual(first[0], second[0])
        self.assertNotEqual(first[1], second[1])
        self.assertEqual(self.db.execute("SELECT count(*) FROM execution_plan").fetchone()[0], 1)

    def test_partial_result_cannot_bind_an_external_effect(self):
        workflow = joins.fixture()
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "join", {})
        full, _ = submit(self.db, workflow["id"], revision, None, {})
        drain(self.db)
        self.assertEqual(visibility(self.db, run)[0], "succeeded")
        with self.assertRaises(PermissionError):
            bind_effect(self.db, run)
        bind_effect(self.db, full)
        self.assertEqual(self.db.execute("SELECT run FROM effect_link").fetchone()[0], full)

    def test_restart_does_not_replay_an_in_scope_ancestor_checkpoint(self):
        workflow = joins.fixture(delay=5)
        revision = publish(self.db, workflow)
        run, _ = submit(self.db, workflow["id"], revision, "join", {"value": 3})
        drain(self.db)
        self.assertEqual(visibility(self.db, run)[2], "waiting")
        with closing(connect(self.path)) as reopened:
            self.assertEqual(joins.wake(reopened, 5), 1)
            drain(reopened, 5)
            self.assertEqual(visibility(reopened, run)[2], "succeeded")
            claimed = reopened.execute("SELECT count(*) FROM event WHERE run=? AND node='start' AND kind='step.claimed'",
                                       (run,)).fetchone()[0]
            self.assertEqual(claimed, 1)
            self.assertIsNone(reopened.execute("SELECT 1 FROM step WHERE run=? AND node='output'", (run,)).fetchone())


if __name__ == "__main__":
    unittest.main()
