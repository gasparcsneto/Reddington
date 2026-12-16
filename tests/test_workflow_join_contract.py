"""SQLite reference for a deterministic rendezvous of pure workflow branches."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from copy import deepcopy
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_workflow_conditions_contract as engine
import test_workflow_wait_contract as timed
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

MAX_JOIN_INPUTS = 8
SCHEMA = timed.SCHEMA + """
CREATE TABLE input_edge (
    run INTEGER NOT NULL,
    target TEXT NOT NULL,
    port TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    source TEXT NOT NULL,
    source_port TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','produced','skipped')),
    decision TEXT,
    CHECK((state='skipped')=(decision IS NOT NULL)),
    PRIMARY KEY(run,target,port),
    UNIQUE(run,target,ordinal),
    FOREIGN KEY(run,target) REFERENCES step(run,node),
    FOREIGN KEY(run,source) REFERENCES step(run,node),
    FOREIGN KEY(run,decision) REFERENCES step(run,node)
);
CREATE INDEX input_by_source ON input_edge(run,source,target,ordinal);
"""


def graph(document):
    if (not isinstance(document, dict) or type(document.get("schema_version")) is not int
            or document["schema_version"] != 5):
        raise ValueError("expected workflow IR v5")
    nodes, edges = document.get("nodes"), document.get("edges")
    if (not isinstance(nodes, list) or not isinstance(edges, list) or len(edges) >= engine.MAX_NODES):
        raise ValueError("invalid graph size")

    projection = []
    ports_by_node = {}
    nodes_by_id = {}
    for node in nodes:
        if not isinstance(node, dict) or not engine.identifier(node.get("id")) or node["id"] in nodes_by_id:
            raise ValueError("invalid or duplicate node")
        kind = node.get("kind")
        key = node["id"]
        nodes_by_id[key] = node
        ports_by_node[key] = [] if kind == "manual" else ["main"]
        if kind == "join":
            inputs = node.get("inputs")
            if (set(node) - {"position"} != {"id", "kind", "inputs"}
                    or not isinstance(inputs, list) or not 2 <= len(inputs) <= MAX_JOIN_INPUTS
                    or not all(engine.identifier(value) for value in inputs) or len(set(inputs)) != len(inputs)):
                raise ValueError("join requires 2 to 8 distinct named input ports")
            ports_by_node[key] = inputs
            field = "inputs"
        elif kind == "wait":
            duration = node.get("wait_ms")
            if (set(node) - {"position"} != {"id", "kind", "wait_ms"}
                    or type(duration) is not int or not 1 <= duration <= timed.MAX_WAIT_MS):
                raise ValueError("invalid wait duration or fields")
            field = "wait_ms"
        else:
            projection.append(node)
            continue
        projection.append({k: v for k, v in node.items() if k != field} | {"kind": "set", "fields": {}})

    roots = [key for key, node in nodes_by_id.items() if node.get("kind") == "manual"]
    if len(roots) != 1:
        raise ValueError("expected one manual root")
    root = roots[0]
    # Reuse the v3 node rules on a private star projection. The v5 edges
    # below are checked separately, as the prior model accepts trees only.
    engine.graph(document | {"schema_version": 3, "nodes": projection, "edges": [
        {"from": root, "from_port": "main", "to": key} for key in nodes_by_id if key != root
    ]})

    seen = set()
    children = {key: [] for key in nodes_by_id}
    indegree = dict.fromkeys(nodes_by_id, 0)
    for edge in edges:
        if not isinstance(edge, dict) or set(edge) != {"from", "from_port", "to", "to_port"}:
            raise ValueError("v5 edges require explicit source and destination ports")
        source, out_port, target, in_port = (edge[key] for key in ("from", "from_port", "to", "to_port"))
        if not all(engine.identifier(key) for key in (source, out_port, target, in_port)):
            raise ValueError("invalid edge identifiers")
        if source not in nodes_by_id or target not in nodes_by_id or source == target:
            raise ValueError("invalid edge endpoints")
        sources = ("true", "false") if nodes_by_id[source]["kind"] == "condition" else ("main",)
        if (out_port not in sources or in_port not in ports_by_node[target]
                or (target, in_port) in seen):
            raise ValueError("invalid or duplicate edge port")
        seen.add((target, in_port))
        indegree[target] += 1
        children[source].append(target)
    if len(seen) != sum(map(len, ports_by_node.values())):
        raise ValueError("every declared input must be connected")
    pending = [root]
    visited = 0
    while pending:
        visited += 1
        for child in children[pending.pop()]:
            indegree[child] -= 1
            if indegree[child] == 0:
                pending.append(child)
    if visited != len(nodes_by_id):
        raise ValueError("cyclic or unreachable graph")
    return root, nodes_by_id, ports_by_node


def publish(db, document):
    graph(document)
    with writer(db):
        workflow = document["id"]
        number = db.execute("SELECT COALESCE(MAX(number),0)+1 FROM revision WHERE workflow=?",
                            (workflow,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES (?,?,?)", (workflow, number, engine.encoded(document)))
    return number


def enqueue(db, workflow, number, data, now, source=None):
    if db.execute("SELECT count(*) FROM run WHERE state IN ('queued','running')").fetchone()[0] >= timed.MAX_OPEN_RUNS:
        raise ValueError("queue capacity")
    document = json.loads(db.execute("SELECT document FROM revision WHERE workflow=? AND number=?",
                                    (workflow, number)).fetchone()[0])
    root, nodes, ports = graph(document)
    run = db.execute("INSERT INTO run(workflow,publication,input,replay_of) VALUES (?,?,?,?)",
                     (workflow, number, engine.encoded(engine.payload(data)), source)).lastrowid
    db.executemany("INSERT INTO step(run,node,state,ready_ms) VALUES (?,?,?,?)",
                   [(run, key, "ready" if key == root else "waiting", now if key == root else None)
                    for key in sorted(nodes)])
    db.executemany("INSERT INTO input_edge(run,target,port,ordinal,source,source_port) VALUES (?,?,?,?,?,?)", [
        (run, edge["to"], edge["to_port"], ports[edge["to"]].index(edge["to_port"]),
         edge["from"], edge["from_port"]) for edge in document["edges"]
    ])
    engine.event(db, run, "run.queued", now)
    if source is not None:
        engine.event(db, run, "run.replayed", now)
    return run


def admit(db, number, data, now=0):
    with writer(db):
        return enqueue(db, "join-demo", number, data, timed.utc(now))


def replay(db, source, now):
    with writer(db):
        original = db.execute("SELECT * FROM run WHERE id=?", (source,)).fetchone()
        if original["state"] in ("queued", "running"):
            raise ValueError("source still open")
        return enqueue(db, original["workflow"], original["publication"], json.loads(original["input"]),
                       timed.utc(now), source)


def inputs(db, run, target):
    return db.execute("""
        SELECT e.port,e.state,e.decision,s.output FROM input_edge e
        JOIN step s ON s.run=e.run AND s.node=e.source
        WHERE e.run=? AND e.target=? ORDER BY e.ordinal
    """, (run, target)).fetchall()


def propagate(db, run, source, now, selected=None):
    stack = [(source, selected, None)]
    while stack:
        node, active_port, cause = stack.pop()
        targets = db.execute("SELECT target,port,source_port FROM input_edge WHERE run=? AND source=? ORDER BY target,ordinal",
                             (run, node)).fetchall()
        for target, port, source_port in targets:
            decision = cause
            if decision is None and active_port is not None and source_port != active_port:
                decision = node
            changed = db.execute("""
                UPDATE input_edge SET state=?,decision=? WHERE run=? AND target=? AND port=? AND state='pending'
            """, ("produced" if decision is None else "skipped", decision, run, target, port)).rowcount
            if changed != 1:
                raise ValueError("input already settled")
            rows = db.execute("SELECT state,decision FROM input_edge WHERE run=? AND target=? ORDER BY ordinal",
                              (run, target)).fetchall()
            states = {row["state"] for row in rows}
            if "pending" in states:
                continue
            if "produced" in states:
                changed = db.execute("UPDATE step SET state='ready',ready_ms=? WHERE run=? AND node=? AND state='waiting'",
                                     (now, run, target)).rowcount
                if changed == 1 and len(rows) > 1:
                    engine.event(db, run, "step.join_ready", now, target)
            else:
                decision = rows[0]["decision"]
                changed = db.execute("UPDATE step SET state='skipped',skipped_by=? WHERE run=? AND node=? AND state='waiting'",
                                     (decision, run, target)).rowcount
                if changed == 1:
                    engine.event(db, run, "step.skipped", now, target, decision=decision)
                    stack.append((target, None, decision))
            if changed != 1:
                raise ValueError("unexpected target state")


def complete(db, run, node, data, now, selected=None, *, route=None):
    try:
        output = engine.encoded(engine.payload(data))
    except ValueError:
        engine.terminal(db, run, node, now)
        return
    db.execute("UPDATE step SET state='succeeded',output=?,chosen=?,worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
               (output, selected, run, node))
    engine.event(db, run, "step.succeeded", now, node)
    if route is not None:
        db.execute("UPDATE step SET chosen_route=? WHERE run=? AND node=?", (route, run, node))
        db.execute("INSERT INTO event(run,node,kind,time_ms,route) VALUES(?,?,'step.route_selected',?,?)",
                   (run, node, now, route))
    elif selected is not None:
        engine.event(db, run, "step.branch_selected", now, node, branch=selected)
    propagate(db, run, node, now, route if route is not None else selected)
    changed = db.execute("""
        UPDATE run SET state='succeeded' WHERE id=? AND state='running'
        AND NOT EXISTS(SELECT 1 FROM step WHERE run=? AND state NOT IN ('succeeded','skipped'))
    """, (run, run)).rowcount
    if changed:
        engine.event(db, run, "run.succeeded", now)


def finish(db, ticket, now):
    with writer(db):
        row = engine.live(db, ticket, timed.utc(now))
        run, node = ticket.run, ticket.node
        document = json.loads(db.execute("SELECT document FROM revision WHERE workflow=? AND number=?",
                                         (row["workflow"], row["publication"])).fetchone()[0])
        spec = next(entry for entry in document["nodes"] if entry["id"] == node)
        incoming = inputs(db, run, node)
        if any(item["state"] == "pending" for item in incoming):
            raise ValueError("inputs not settled")
        selected = None
        kind = spec["kind"]
        if kind == "join":
            data = {"inputs": [
                {"port": item["port"], "state": item["state"]} |
                ({"value": json.loads(item["output"])} if item["state"] == "produced" else {})
                for item in incoming
            ]}
        else:
            data = json.loads(incoming[0]["output"] if incoming else row["input"])
        if kind == "set":
            data.update(spec["fields"])
        elif kind == "condition":
            selected = engine.choose(spec["predicate"], data)
        elif kind == "wait":
            deadline = timed.utc(now + spec["wait_ms"])
            db.execute("INSERT INTO timer VALUES (?,?,?,?,?,'pending')", (run, node, ticket.epoch, now, deadline))
            db.execute("UPDATE step SET state='sleeping',worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
                       (run, node))
            timed.wait_event(db, run, node, "step.wait_armed", now, deadline)
            return
        complete(db, run, node, data, now, selected)


def wake(db, now):
    with writer(db):
        rows = db.execute("""
            SELECT t.run,t.node,t.wake_ms FROM timer t JOIN run r ON r.id=t.run AND r.state='running'
            JOIN step s ON s.run=t.run AND s.node=t.node AND s.epoch=t.epoch AND s.state='sleeping'
            WHERE t.state='pending' AND t.wake_ms<=? AND EXISTS (
                SELECT 1 FROM input_edge e WHERE e.run=t.run AND e.target=t.node AND e.state='produced'
            ) ORDER BY t.wake_ms,t.run,t.node LIMIT ?
        """, (timed.utc(now), timed.WAKE_BATCH)).fetchall()
        for run, node, deadline in rows:
            data = json.loads(inputs(db, run, node)[0]["output"])
            db.execute("UPDATE timer SET state='resumed' WHERE run=? AND node=?", (run, node))
            timed.wait_event(db, run, node, "step.wait_elapsed", now, deadline)
            complete(db, run, node, data, now)
        return len(rows)


def output(db, run):
    rows = db.execute("""
        SELECT s.node,s.output FROM step s WHERE s.run=? AND s.state='succeeded'
        AND NOT EXISTS(SELECT 1 FROM input_edge e WHERE e.run=s.run AND e.source=s.node AND e.state='produced')
        ORDER BY s.node
    """, (run,))
    return {row["node"]: json.loads(row["output"]) for row in rows}


def edge(source, target, *, out="main", port="main"):
    return {"from": source, "from_port": out, "to": target, "to_port": port}


def fixture(*, conditional=False, both_skipped=False, delay=None):
    nodes = [
        {"id": "start", "kind": "manual"},
        {"id": "left", "kind": "set", "fields": {"route": "left"}},
        {"id": "right", "kind": "set", "fields": {"route": "right"}},
        {"id": "join", "kind": "join", "inputs": ["later", "earlier"]},
        {"id": "output", "kind": "set", "fields": {"complete": True}},
    ]
    edges = [edge("left", "join", port="earlier"), edge("right", "join", port="later"),
             edge("join", "output")]
    if conditional:
        nodes.append({"id": "gate", "kind": "condition", "predicate": {"op": "exists", "path": ["enabled"]}})
        edges.extend([edge("start", "gate"), edge("gate", "left", out="true"),
                      edge("gate", "right", out="true" if both_skipped else "false")])
        if both_skipped:
            nodes.append({"id": "fallback", "kind": "set", "fields": {"fallback": True}})
            edges.append(edge("gate", "fallback", out="false"))
    else:
        edges.extend([edge("start", "left"), edge("start", "right")])
    if delay is not None:
        nodes[2] = {"id": "right", "kind": "wait", "wait_ms": delay}
    return {"schema_version": 5, "id": "join-demo", "name": "Join pure branches", "nodes": nodes, "edges": edges}


class WorkflowJoinContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="reddington-join-")
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "join.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def state(self, run, node):
        row = self.db.execute("SELECT state,attempt,skipped_by FROM step WHERE run=? AND node=?",
                              (run, node)).fetchone()
        return tuple(row)

    def run_state(self, run):
        return self.db.execute("SELECT state FROM run WHERE id=?", (run,)).fetchone()[0]

    def event_count(self, run, event):
        return self.db.execute("SELECT count(*) FROM event WHERE run=? AND kind=?", (run, event)).fetchone()[0]

    def drive(self, now=0):
        steps = []
        while (ticket := engine.claim(self.db, "driver", now)) is not None:
            steps.append(ticket.node)
            finish(self.db, ticket, now)
        return steps

    def prepare(self, document=None, data=None):
        number = publish(self.db, document if document is not None else fixture())
        return admit(self.db, number, data if data is not None else {})

    def test_validation_checks_port_cardinality_and_reachable_dag(self):
        valid = fixture()
        root, nodes, ports = graph(valid)
        self.assertEqual((root, set(nodes), ports["join"]),
                         ("start", {"start", "left", "right", "join", "output"}, ["later", "earlier"]))
        for value in (["single"], ["dup", "dup"], [str(i) for i in range(9)], ["bad space", "good"]):
            invalid = deepcopy(valid)
            invalid["nodes"][3]["inputs"] = value
            with self.subTest(value=value), self.assertRaises(ValueError):
                publish(self.db, invalid)
        alternatives = {
            "missing-input": valid["edges"][1:],
            "duplicate-input": valid["edges"] + [edge("right", "join", port="earlier")],
            "wrong-source-port": [edge("left", "join", out="true", port="earlier")] + valid["edges"][1:],
            "unknown-destination-port": [edge("left", "join", port="unknown")] + valid["edges"][1:],
            "root-input": valid["edges"] + [edge("left", "start")],
            "cycle": [edge("output", "join", port="earlier")] + valid["edges"][1:],
            "implicit-destination": [{"from": "left", "from_port": "main", "to": "join"}] + valid["edges"][1:],
        }
        for case, edges in alternatives.items():
            with self.subTest(case=case), self.assertRaises(ValueError):
                publish(self.db, valid | {"edges": edges})
        with self.assertRaises(ValueError):
            publish(self.db, valid | {"schema_version": 4})
        self.assertEqual(self.db.execute("SELECT count(*) FROM revision").fetchone()[0], 0)

    def test_outputs_follow_declared_port_order_not_source_completion_or_edge_order(self):
        run = self.prepare(data={"decimal": 1.0, "tag": "original"})
        finish(self.db, engine.claim(self.db, "root", 0), 0)
        left = engine.claim(self.db, "left-worker", 0)
        right = engine.claim(self.db, "right-worker", 0)
        self.assertEqual((left.node, right.node), ("left", "right"))
        finish(self.db, left, 1)
        self.assertEqual(self.state(run, "join"), ("waiting", 0, None))
        self.assertIsNone(engine.claim(self.db, "premature", 1))
        finish(self.db, right, 2)
        self.assertEqual(self.drive(2), ["join", "output"])
        self.assertEqual(output(self.db, run), {"output": {"complete": True, "inputs": [
            {"port": "later", "state": "produced", "value": {"route": "right", "decimal": 1.0, "tag": "original"}},
            {"port": "earlier", "state": "produced", "value": {"route": "left", "decimal": 1.0, "tag": "original"}},
        ]}})
        self.assertIs(type(output(self.db, run)["output"]["inputs"][0]["value"]["decimal"]), float)
        self.assertEqual(self.event_count(run, "step.join_ready"), 1)

    def test_selected_branch_settles_skipped_input_without_manufacturing_a_value(self):
        run = self.prepare(fixture(conditional=True), {"enabled": True})
        self.assertEqual(self.drive(), ["start", "gate", "left", "join", "output"])
        self.assertEqual(output(self.db, run)["output"]["inputs"], [
            {"port": "later", "state": "skipped"},
            {"port": "earlier", "state": "produced", "value": {"enabled": True, "route": "left"}},
        ])
        self.assertEqual(self.state(run, "right"), ("skipped", 0, "gate"))
        self.assertEqual(self.run_state(run), "succeeded")

    def test_empty_object_from_a_shared_predecessor_is_a_produced_value(self):
        document = fixture(conditional=True)
        document["nodes"] = [node for node in document["nodes"] if node["id"] not in ("left", "right")]
        document["edges"] = [
            edge("start", "gate"),
            edge("gate", "join", out="false", port="earlier"),
            edge("gate", "join", out="true", port="later"),
            edge("join", "output"),
        ]
        run = self.prepare(document)
        self.assertEqual(self.drive(), ["start", "gate", "join", "output"])
        self.assertEqual(output(self.db, run)["output"]["inputs"], [
            {"port": "later", "state": "skipped"},
            {"port": "earlier", "state": "produced", "value": {}},
        ])

    def test_all_skipped_propagates_without_claim_and_preserves_active_leaf(self):
        run = self.prepare(fixture(conditional=True, both_skipped=True), {})
        self.assertEqual(self.drive(), ["start", "gate", "fallback"])
        self.assertEqual(output(self.db, run), {"fallback": {"fallback": True}})
        self.assertEqual(self.state(run, "join"), ("skipped", 0, "gate"))
        self.assertEqual(self.state(run, "output"), ("skipped", 0, "gate"))
        self.assertEqual(self.event_count(run, "step.join_ready"), 0)
        self.assertEqual(self.run_state(run), "succeeded")

    def test_all_skipped_provenance_chooses_first_declared_input_after_concurrent_decisions(self):
        document = fixture()
        for name, target in (("gate-left", "left"), ("gate-right", "right")):
            document["nodes"].append({"id": name, "kind": "condition",
                                      "predicate": {"op": "exists", "path": ["enabled"]}})
            document["edges"].remove(edge("start", target))
            document["edges"].extend([edge("start", name), edge(name, target, out="true")])
        number = publish(self.db, document)
        for reverse in (False, True):
            run = admit(self.db, number, {})
            finish(self.db, engine.claim(self.db, "root", 0), 0)
            claims = [engine.claim(self.db, worker, 0) for worker in ("one", "two")]
            for claim in reversed(claims) if reverse else claims:
                finish(self.db, claim, 0)
            self.assertEqual(self.state(run, "join"), ("skipped", 0, "gate-right"))
            self.assertEqual(self.state(run, "output"), ("skipped", 0, "gate-right"))
            self.assertEqual(output(self.db, run), {"gate-left": {}, "gate-right": {}})

    def test_due_wait_with_reopen_resolves_only_its_port_and_replay_uses_pinned_order(self):
        run = self.prepare(fixture(delay=30), {"from": "original"})
        self.assertEqual(self.drive(1), ["start", "left", "right"])
        self.assertEqual(self.state(run, "right"), ("sleeping", 1, None))
        self.assertEqual(self.state(run, "join"), ("waiting", 0, None))
        replacement = fixture(delay=300)
        replacement["nodes"][3]["inputs"].reverse()
        self.assertEqual(publish(self.db, replacement), 2)
        with closing(connect(self.path)) as other:
            self.assertEqual(wake(other, 30), 0)
            self.assertEqual(wake(other, 31), 1)
            self.assertEqual(wake(other, 31), 0)
        self.assertEqual(self.drive(31), ["join", "output"])
        clone = replay(self.db, run, 40)
        self.assertEqual(self.drive(40), ["start", "left", "right"])
        self.assertEqual(wake(self.db, 69), 0)
        self.assertEqual(wake(self.db, 70), 1)
        self.assertEqual(self.drive(70), ["join", "output"])
        self.assertEqual(output(self.db, run), output(self.db, clone))
        self.assertEqual(self.db.execute("SELECT publication,replay_of FROM run WHERE id=?", (clone,)).fetchone()[:],
                         (1, run))
        self.assertEqual(self.event_count(run, "step.wait_elapsed"), 1)

    def test_join_output_can_feed_a_timed_leaf_without_recalculating_inputs(self):
        document = fixture()
        document["nodes"][-1] = {"id": "output", "kind": "wait", "wait_ms": 12}
        run = self.prepare(document)
        self.assertEqual(self.drive(1), ["start", "left", "right", "join", "output"])
        self.assertEqual(self.state(run, "output"), ("sleeping", 1, None))
        self.assertEqual(wake(self.db, 12), 0)
        self.assertEqual(wake(self.db, 13), 1)
        leaf = output(self.db, run)["output"]
        self.assertEqual(leaf["inputs"], [
            {"port": "later", "state": "produced", "value": {"route": "right"}},
            {"port": "earlier", "state": "produced", "value": {"route": "left"}},
        ])
        self.assertEqual(self.event_count(run, "step.join_ready"), 1)
        self.assertEqual(self.state(run, "output"), ("succeeded", 1, None))

    def test_cancel_and_terminal_failure_leave_unresolved_ports_fenced(self):
        run = self.prepare(fixture(delay=30))
        self.assertEqual(self.drive(), ["start", "left", "right"])
        timed.cancel(self.db, run, 29)
        self.assertEqual(wake(self.db, 30), 0)
        self.assertEqual(self.state(run, "join"), ("cancelled", 0, None))
        self.assertEqual(self.run_state(run), "cancelled")
        self.assertEqual(self.event_count(run, "step.join_ready"), 0)

        run = admit(self.db, 1, {}, 40)
        finish(self.db, engine.claim(self.db, "root", 40), 40)
        failed = engine.claim(self.db, "leased-failure", 40)
        waiting = engine.claim(self.db, "leased-wait", 40)
        finish(self.db, waiting, 40)
        engine.fail(self.db, failed, 41, transient=False)
        self.assertEqual(wake(self.db, 70), 0)
        self.assertEqual(self.state(run, "join"), ("cancelled", 0, None))
        self.assertEqual(self.run_state(run), "dead_letter")
        self.assertEqual(self.event_count(run, "step.join_ready"), 0)

    def test_rollback_and_expired_lease_cannot_settle_the_last_port_twice(self):
        run = self.prepare()
        finish(self.db, engine.claim(self.db, "root", 0), 0)
        finish(self.db, engine.claim(self.db, "first", 0), 0)
        ticket = engine.claim(self.db, "original", 0)
        self.db.execute("""
            CREATE TRIGGER rollback_join BEFORE INSERT ON event WHEN NEW.kind='step.join_ready'
            BEGIN SELECT RAISE(ABORT,'join event failed'); END
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "join event failed"):
            finish(self.db, ticket, 0)
        self.assertEqual(self.state(run, "join"), ("waiting", 0, None))
        self.assertEqual([value["state"] for value in inputs(self.db, run, "join")], ["pending", "produced"])
        self.assertEqual(self.state(run, "right"), ("leased", 1, None))
        self.db.execute("DROP TRIGGER rollback_join")
        with closing(connect(self.path)) as replacement:
            valid = engine.claim(replacement, "replacement", engine.LEASE_MS)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                finish(replacement, ticket, engine.LEASE_MS)
            finish(replacement, valid, engine.LEASE_MS)
        self.assertEqual(self.drive(engine.LEASE_MS), ["join", "output"])
        self.assertEqual(self.event_count(run, "step.join_ready"), 1)
        self.assertEqual(self.state(run, "right"), ("succeeded", 2, None))

    def test_independent_writers_settle_each_input_and_claim_the_join_once(self):
        run = self.prepare()
        finish(self.db, engine.claim(self.db, "root", 0), 0)
        tickets = [engine.claim(self.db, worker, 0) for worker in ("one", "two")]
        barrier = Barrier(2)

        def finish_from_worker(ticket):
            with closing(connect(self.path)) as worker:
                barrier.wait(timeout=5)
                finish(worker, ticket, 1)
                barrier.wait(timeout=5)
                return engine.claim(worker, ticket.worker, 1)

        with ThreadPoolExecutor(max_workers=2) as group:
            claims = [claim for claim in group.map(finish_from_worker, tickets) if claim is not None]
        self.assertEqual(len(claims), 1)
        self.assertEqual(claims[0].node, "join")
        finish(self.db, claims[0], 1)
        self.assertEqual(self.drive(1), ["output"])
        self.assertEqual(self.event_count(run, "step.join_ready"), 1)
        self.assertEqual(self.state(run, "join"), ("succeeded", 1, None))

    def test_join_output_must_fit_the_existing_payload_budget(self):
        run = self.prepare(data={"large": "x" * 33_000})
        self.assertEqual(self.drive(), ["start", "left", "right", "join"])
        self.assertEqual(self.state(run, "join"), ("dead_letter", 1, None))
        self.assertEqual(self.state(run, "output"), ("cancelled", 0, None))
        self.assertEqual(self.run_state(run), "dead_letter")

    def test_legacy_condition_and_timer_models_share_db_without_join_edges(self):
        previous = engine.fixture()
        revision = engine.publish(self.db, previous)
        with writer(self.db):
            original = engine.queue(self.db, previous["id"], revision, {"value": 6}, 0)
        while (ticket := engine.claim(self.db, "legacy", 0)) is not None:
            engine.finish(self.db, ticket, 0)
        timed_workflow = timed.fixture()
        fixed = timed.publish(self.db, timed_workflow)
        historical = timed.admit(self.db, timed_workflow["id"], fixed, {"old": True}, 1)
        for _ in range(2):
            timed.complete_claim(self.db, engine.claim(self.db, "legacy-timer", 1), 1)
        self.assertEqual(timed.wake_due(self.db, 1_001), [(historical, "wait")])
        timed.complete_claim(self.db, engine.claim(self.db, "legacy-timer", 1_001), 1_001)
        current = admit(self.db, publish(self.db, fixture()), {}, 1_002)
        self.assertEqual(self.drive(1_002), ["start", "left", "right", "join", "output"])
        self.assertEqual((self.run_state(original), self.run_state(historical), self.run_state(current)),
                         ("succeeded", "succeeded", "succeeded"))
        self.assertEqual(self.db.execute("SELECT DISTINCT run FROM input_edge").fetchone()[0], current)
        self.assertEqual(engine.result(self.db, original), {"keep": {"value": 6, "copy": True},
                                                            "yes": {"value": 6, "routed": "yes"}})
        self.assertEqual(engine.result(self.db, historical), {"done": {"old": True, "completed": True}})
