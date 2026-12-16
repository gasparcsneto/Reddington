"""Independent SQLite model for one ordered, named workflow route."""

from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_partial_execution_contract as partial
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

SCHEMA = partial.SCHEMA + """
ALTER TABLE step ADD COLUMN chosen_route TEXT CHECK(chosen_route IS NULL OR (chosen IS NULL AND state='succeeded'));
ALTER TABLE event ADD COLUMN route TEXT CHECK((kind='step.route_selected')=(route IS NOT NULL));
"""
FIXED_PORTS = {"main", "true", "false"}
MAX_ROUTES = 8


def ports(node):
    if set(node) - {"position"} != {"id", "kind", "routes", "fallback_port"}:
        raise ValueError("invalid switch fields")
    routes = node["routes"]
    if not isinstance(routes, list) or not 1 <= len(routes) <= MAX_ROUTES:
        raise ValueError("switch requires one to eight routes")
    names = [node["fallback_port"]]
    for route in routes:
        if not isinstance(route, dict) or set(route) != {"port", "predicate"}:
            raise ValueError("invalid switch rule")
        names.append(route["port"])
        engine.predicate(route["predicate"])
    if not all(engine.identifier(name) and name not in FIXED_PORTS for name in names):
        raise ValueError("invalid named switch port")
    if len(names) != len(set(names)):
        raise ValueError("duplicate switch port")
    return set(names)


def select(node, data):
    return next((rule["port"] for rule in node["routes"]
                 if engine.choose(rule["predicate"], data) == "true"), node["fallback_port"])


def topology(document):
    if not isinstance(document, dict) or type(document.get("schema_version")) is not int or document["schema_version"] != 9:
        raise ValueError("expected workflow IR v9")
    nodes, edges = document.get("nodes"), document.get("edges")
    if not isinstance(nodes, list) or not isinstance(edges, list):
        raise ValueError("invalid graph")
    named = {}
    normalized_nodes = []
    for node in nodes:
        if not isinstance(node, dict) or not engine.identifier(node.get("id")):
            raise ValueError("invalid node")
        key = node["id"]
        if node.get("kind") == "switch":
            named[key] = ports(node)
            normalized_nodes.append({"id": key, "kind": "set", "fields": {}})
        else:
            normalized_nodes.append(node)
    normalized_edges = []
    for edge in edges:
        if not isinstance(edge, dict) or not engine.identifier(edge.get("from")):
            raise ValueError("invalid edge source")
        if edge["from"] in named:
            if (set(edge) != {"from", "from_route", "to", "to_port"}
                    or not engine.identifier(edge["from_route"]) or edge["from_route"] not in named[edge["from"]]):
                raise ValueError("edge must use one declared switch route")
            normalized_edges.append({key: value for key, value in edge.items() if key != "from_route"} |
                                    {"from_port": "main"})
        elif "from_route" in edge:
            raise ValueError("named output requires a switch source")
        else:
            normalized_edges.append(edge)
    normalized = document | {"schema_version": 5, "nodes": normalized_nodes, "edges": normalized_edges}
    root, _, inputs = joins.graph(normalized)
    return normalized, root, inputs


def publish(db, document):
    topology(document)
    with writer(db):
        workflow = document["id"]
        revision = db.execute("SELECT coalesce(max(number),0)+1 FROM revision WHERE workflow=?",
                              (workflow,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (workflow, revision, engine.encoded(document)))
        return revision


def output_port(edge):
    return edge["from_route"] if "from_route" in edge else edge["from_port"]


def enqueue(db, document, revision, data, now, target=None, replay_of=None, plan=None):
    normalized, root, inputs = topology(document)
    if plan is None:
        plan = partial.projection(normalized, target)
        members = set(plan["nodes"])
        plan["edges"] = sorted((edge for edge in document["edges"]
                                if edge["from"] in members and edge["to"] in members),
                               key=lambda edge: (edge["to"], edge["to_port"], edge["from"], output_port(edge)))
    run = db.execute("INSERT INTO run(workflow,publication,input,replay_of) VALUES(?,?,?,?)",
                     (document["id"], revision, data, replay_of)).lastrowid
    db.execute("INSERT INTO execution_plan VALUES(?,?)", (run, engine.encoded(plan)))
    db.executemany("INSERT INTO step(run,node,state,ready_ms) VALUES(?,?,?,?)", [
        (run, node, "ready" if node == root else "waiting", now if node == root else None)
        for node in plan["nodes"]
    ])
    db.executemany("INSERT INTO input_edge(run,target,port,ordinal,source,source_port) VALUES(?,?,?,?,?,?)", [
        (run, edge["to"], edge["to_port"], inputs[edge["to"]].index(edge["to_port"]), edge["from"], output_port(edge))
        for edge in plan["edges"]
    ])
    engine.event(db, run, "run.queued" if replay_of is None else "run.replayed", now)
    return run


def submit(db, revision, data, target=None, now=0):
    with writer(db):
        document = partial.pinned(db, "routing", revision)
        return enqueue(db, document, revision, engine.encoded(engine.payload(data)), now, target)


def replay(db, run, now=0):
    with writer(db):
        previous = db.execute("""
            SELECT r.workflow,r.publication,r.input,r.state,p.document FROM run r
            JOIN execution_plan p ON p.run=r.id WHERE r.id=?
        """, (run,)).fetchone()
        if previous is None or previous["state"] in ("queued", "running"):
            raise ValueError("source is missing or open")
        document = partial.pinned(db, previous["workflow"], previous["publication"])
        return enqueue(db, document, previous["publication"], previous["input"], now,
                       replay_of=run, plan=json.loads(previous["document"]))


def finish(db, ticket, now):
    row = db.execute("""
        SELECT rev.document FROM run r JOIN revision rev ON rev.workflow=r.workflow AND rev.number=r.publication
        WHERE r.id=?
    """, (ticket.run,)).fetchone()
    node = next(node for node in json.loads(row["document"])["nodes"] if node["id"] == ticket.node)
    if node["kind"] != "switch":
        joins.finish(db, ticket, now)
        return
    with writer(db):
        engine.live(db, ticket, now)
        source, = joins.inputs(db, ticket.run, ticket.node)
        if source["state"] != "produced":
            raise ValueError("switch input must be produced")
        data = json.loads(source["output"])
        joins.complete(db, ticket.run, ticket.node, data, now, route=select(node, data))


def drain(db, now=0):
    for _ in range(engine.MAX_NODES):
        ticket = engine.claim(db, "worker", now)
        if ticket is None:
            return
        finish(db, ticket, now)
    raise AssertionError("unsettled graph")


def fixture():
    gate = {"id": "gate", "kind": "switch", "fallback_port": "routine", "routes": [
        {"port": "critical", "predicate": {"op": "gt", "path": ["score"], "value": 90}},
        {"port": "review", "predicate": {"op": "gt", "path": ["score"], "value": 60}},
    ]}
    return {"id": "routing", "name": "Routes", "schema_version": 9, "nodes": [
        {"id": "start", "kind": "manual"}, gate,
        {"id": "urgent", "kind": "set", "fields": {"bucket": "urgent"}},
        {"id": "audit", "kind": "set", "fields": {"bucket": "audit"}},
        {"id": "review", "kind": "set", "fields": {"bucket": "review"}},
        {"id": "join", "kind": "join", "inputs": ["staff", "express"]},
    ], "edges": [
        joins.edge("start", "gate"),
        {"from": "gate", "from_route": "critical", "to": "urgent", "to_port": "main"},
        {"from": "gate", "from_route": "critical", "to": "audit", "to_port": "main"},
        {"from": "gate", "from_route": "review", "to": "review", "to_port": "main"},
        joins.edge("review", "join", port="staff"),
        joins.edge("urgent", "join", port="express"),
    ]}


class SwitchContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "route.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def selected(self, run):
        choice = self.db.execute("SELECT chosen,chosen_route FROM step WHERE run=? AND node='gate'", (run,)).fetchone()
        self.assertIsNone(choice["chosen"])
        return choice["chosen_route"]

    def plan(self, run):
        return json.loads(self.db.execute("SELECT document FROM execution_plan WHERE run=?", (run,)).fetchone()[0])

    def test_first_match_fans_out_and_join_keeps_skipped_port_order(self):
        revision = publish(self.db, fixture())
        run = submit(self.db, revision, {"score": 95, "exact": 1.0})
        drain(self.db)
        self.assertEqual(self.selected(run), "critical")
        expected = {"score": 95, "exact": 1.0}
        output = joins.output(self.db, run)
        self.assertEqual(output, {"audit": expected | {"bucket": "audit"}, "join": {"inputs": [
            {"port": "staff", "state": "skipped"},
            {"port": "express", "state": "produced", "value": expected | {"bucket": "urgent"}},
        ]}})
        self.assertIs(type(output["audit"]["exact"]), float)
        skipped = self.db.execute("SELECT attempt,skipped_by FROM step WHERE run=? AND node='review'", (run,)).fetchone()
        self.assertEqual(tuple(skipped), (0, "gate"))
        event = self.db.execute("SELECT route,branch,decision FROM event WHERE run=? AND kind='step.route_selected'",
                                (run,)).fetchall()
        self.assertEqual([tuple(row) for row in event], [("critical", None, None)])

    def test_fallback_without_edges_produces_switch_leaf_and_skips_join(self):
        revision = publish(self.db, fixture())
        for source in ({}, {"score": None}, {"score": 95.0}, {"score": "95"}, {"score": False}, {"score": 60}):
            with self.subTest(source=source):
                run = submit(self.db, revision, source)
                drain(self.db)
                self.assertEqual(self.selected(run), "routine")
                self.assertEqual(partial.visibility(self.db, run), ("succeeded", revision, None, {"gate": source}))
                self.assertEqual(self.db.execute("SELECT state FROM step WHERE run=? AND node='join'",
                                                 (run,)).fetchone()[0], "skipped")

    def test_named_route_joins_second_match_with_an_inactive_primary_route(self):
        revision = publish(self.db, fixture())
        run = submit(self.db, revision, {"score": 90})
        drain(self.db)
        self.assertEqual(self.selected(run), "review")
        self.assertEqual(joins.output(self.db, run), {"join": {"inputs": [
            {"port": "staff", "state": "produced", "value": {"score": 90, "bucket": "review"}},
            {"port": "express", "state": "skipped"},
        ]}})

    def test_partial_retains_named_connection_and_uses_the_full_switch_decision(self):
        revision = publish(self.db, fixture())
        run = submit(self.db, revision, {"score": 95}, "review")
        drain(self.db)
        self.assertEqual(self.selected(run), "critical")
        self.assertEqual(partial.visibility(self.db, run), ("succeeded", revision, "skipped", {}))
        plan = self.plan(run)
        self.assertEqual(plan["nodes"], ["gate", "review", "start"])
        self.assertIn({"from": "gate", "from_route": "review", "to": "review", "to_port": "main"}, plan["edges"])
        self.assertIsNone(self.db.execute("SELECT 1 FROM step WHERE run=? AND node='urgent'", (run,)).fetchone())
        with patch.object(partial, "projection", side_effect=AssertionError("replay must load the persisted plan")):
            self.assertEqual(self.plan(replay(self.db, run)), plan)

    def test_binary_and_named_checkpoints_coexist_without_sharing_identifiers(self):
        document = fixture()
        document["nodes"].append({"id": "binary", "kind": "condition",
                                  "predicate": {"op": "exists", "path": ["score"]}})
        document["edges"][0] = joins.edge("start", "binary")
        document["edges"].append(joins.edge("binary", "gate", out="true"))
        revision = publish(self.db, document)
        run = submit(self.db, revision, {"score": 95})
        drain(self.db)
        events = self.db.execute("""
            SELECT node,branch,route FROM event WHERE run=? AND kind IN ('step.branch_selected','step.route_selected')
            ORDER BY seq
        """, (run,)).fetchall()
        self.assertEqual([tuple(event) for event in events], [("binary", "true", None), ("gate", None, "critical")])
        skipped = submit(self.db, revision, {})
        drain(self.db)
        self.assertIsNone(self.selected(skipped))
        self.assertEqual(self.db.execute("SELECT state,skipped_by FROM step WHERE run=? AND node='gate'",
                                         (skipped,)).fetchone()[:], ("skipped", "binary"))

    def test_replay_on_another_connection_preserves_order_after_new_publication(self):
        document = fixture()
        first = publish(self.db, document)
        run = submit(self.db, first, {"score": 95})
        drain(self.db)
        document["nodes"][1]["routes"].reverse()
        second = publish(self.db, document)
        current = submit(self.db, second, {"score": 95})
        with closing(connect(self.path)) as restarted:
            repeated = replay(restarted, run)
            drain(restarted)
        self.assertEqual(self.selected(current), "review")
        self.assertEqual(self.selected(repeated), "critical")
        self.assertEqual(partial.visibility(self.db, repeated), partial.visibility(self.db, run))

    def test_route_event_failure_reverts_choice_checkpoint_and_disposition(self):
        run = submit(self.db, publish(self.db, fixture()), {"score": 95})
        finish(self.db, engine.claim(self.db, "worker", 0), 0)
        ticket = engine.claim(self.db, "worker", 0)
        self.db.executescript("""
            CREATE TRIGGER fail_route BEFORE INSERT ON event WHEN NEW.kind='step.route_selected'
            BEGIN SELECT raise(ABORT,'route event unavailable'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "route event unavailable"):
            finish(self.db, ticket, 1)
        self.assertIsNone(self.selected(run))
        self.assertEqual(self.db.execute("SELECT state,output FROM step WHERE run=? AND node='gate'",
                                         (run,)).fetchone()[:], ("leased", None))
        self.assertEqual({item[0] for item in self.db.execute("SELECT DISTINCT state FROM input_edge WHERE run=? AND source='gate'",
                                                             (run,))}, {"pending"})
        self.db.execute("DROP TRIGGER fail_route")
        finish(self.db, ticket, 2)
        drain(self.db, 2)
        self.assertEqual(self.selected(run), "critical")

    def test_expired_lease_cannot_record_a_second_choice_after_reclaim(self):
        run = submit(self.db, publish(self.db, fixture()), {"score": 95})
        finish(self.db, engine.claim(self.db, "worker", 0), 0)
        stale = engine.claim(self.db, "worker-a", 0)
        deadline = engine.LEASE_MS
        with closing(connect(self.path)) as restarted:
            live = engine.claim(restarted, "worker-b", deadline)
            self.assertEqual(live.epoch, stale.epoch + 1)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                finish(self.db, stale, deadline)
            finish(restarted, live, deadline)
            drain(restarted, deadline)
        self.assertEqual(self.selected(run), "critical")
        self.assertEqual(self.db.execute("SELECT count(*) FROM event WHERE run=? AND route IS NOT NULL",
                                         (run,)).fetchone()[0], 1)

    def test_validation_rejects_duplicate_reserved_ambiguous_and_unknown_routes(self):
        for field, value, error in (
            ("fallback_port", "critical", "duplicate switch port"),
            ("fallback_port", "main", "invalid named switch port"),
            ("fallback_port", "a b", "invalid named switch port"),
            ("routes", [], "one to eight routes"),
            ("routes", fixture()["nodes"][1]["routes"] * 5, "one to eight routes"),
            ("routes", [{"port": "another", "predicate": {"op": "gt", "path": ["score"], "value": 4.5}}],
             "invalid predicate"),
        ):
            with self.subTest(field=field, value=value):
                document = fixture()
                document["nodes"][1][field] = value
                with self.assertRaisesRegex(ValueError, error):
                    publish(self.db, document)
        for change, error in (
            ({"from_route": "missing"}, "declared switch route"),
            ({"from_port": "main"}, "declared switch route"),
            ({"from": "start"}, "requires a switch source"),
        ):
            with self.subTest(change=change):
                document = fixture()
                document["edges"][1].update(change)
                with self.assertRaisesRegex(ValueError, error):
                    publish(self.db, document)
        older = fixture() | {"schema_version": 8}
        with self.assertRaisesRegex(ValueError, "IR v9"):
            publish(self.db, older)
