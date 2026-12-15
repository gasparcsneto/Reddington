"""Executable reference for versioned pure conditions and durable decisions."""

from contextlib import closing
from dataclasses import dataclass
import json
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

IDENTIFIER = re.compile(r"[A-Za-z0-9_-]{1,64}")
MAX_NODES = 100
MAX_BYTES = 65_536
MAX_EXACT_INTEGER = (1 << 53) - 1
LEASE_MS = 5_000
MAX_ATTEMPTS = 3
MISSING = object()
SCHEMA = """
CREATE TABLE revision (
    workflow TEXT NOT NULL,
    number INTEGER NOT NULL,
    document TEXT NOT NULL,
    PRIMARY KEY(workflow,number)
);
CREATE TABLE run (
    id INTEGER PRIMARY KEY,
    workflow TEXT NOT NULL,
    publication INTEGER NOT NULL,
    input TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','running','succeeded','dead_letter')),
    replay_of INTEGER REFERENCES run(id),
    FOREIGN KEY(workflow,publication) REFERENCES revision(workflow,number)
);
CREATE TABLE step (
    run INTEGER NOT NULL REFERENCES run(id),
    node TEXT NOT NULL,
    parent TEXT,
    state TEXT NOT NULL CHECK(state IN ('waiting','ready','leased','succeeded','skipped','cancelled','dead_letter')),
    ready_ms INTEGER,
    attempt INTEGER NOT NULL DEFAULT 0,
    epoch INTEGER NOT NULL DEFAULT 0,
    worker TEXT,
    deadline_ms INTEGER,
    output TEXT,
    chosen TEXT CHECK(chosen IN ('true','false')),
    skipped_by TEXT,
    CHECK((state='leased')=(worker IS NOT NULL)),
    CHECK((state='leased')=(deadline_ms IS NOT NULL)),
    CHECK((state='succeeded')=(output IS NOT NULL)),
    CHECK((state='skipped')=(skipped_by IS NOT NULL)),
    CHECK(state<>'skipped' OR attempt=0),
    CHECK(chosen IS NULL OR state='succeeded'),
    PRIMARY KEY(run,node),
    FOREIGN KEY(run,parent) REFERENCES step(run,node) DEFERRABLE INITIALLY DEFERRED,
    FOREIGN KEY(run,skipped_by) REFERENCES step(run,node)
);
CREATE TABLE event (
    seq INTEGER PRIMARY KEY,
    run INTEGER NOT NULL REFERENCES run(id),
    node TEXT,
    kind TEXT NOT NULL,
    time_ms INTEGER NOT NULL,
    branch TEXT CHECK(branch IN ('true','false')),
    decision TEXT,
    CHECK((kind='step.branch_selected')=(branch IS NOT NULL)),
    CHECK((kind='step.skipped')=(decision IS NOT NULL)),
    FOREIGN KEY(run,node) REFERENCES step(run,node),
    FOREIGN KEY(run,decision) REFERENCES step(run,node)
);
"""


def encoded(value):
    return json.dumps(value, allow_nan=False, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def payload(value):
    if not isinstance(value, dict) or len(encoded(value).encode("utf-8")) > MAX_BYTES:
        raise ValueError("invalid payload")
    return value


def identifier(value):
    return isinstance(value, str) and IDENTIFIER.fullmatch(value) is not None


def exact_integer(value):
    return type(value) is int and -MAX_EXACT_INTEGER <= value <= MAX_EXACT_INTEGER


def predicate(spec):
    if not isinstance(spec, dict) or type(spec.get("path")) is not list:
        raise ValueError("invalid predicate")
    path = spec["path"]
    op = spec.get("op")
    if not 1 <= len(path) <= 16 or any(not isinstance(key, str) or len(key.encode("utf-8")) > 64 for key in path):
        raise ValueError("invalid predicate path")
    if op == "exists" and set(spec) == {"path", "op"}:
        return
    if set(spec) == {"path", "op", "value"}:
        value = spec["value"]
        if op == "eq" and (value is None or type(value) is bool or exact_integer(value)
                           or isinstance(value, str) and len(value.encode("utf-8")) <= 256):
            return
        if op in ("gt", "lt") and exact_integer(value):
            return
    raise ValueError("invalid predicate operator or literal")


def choose(spec, data):
    for key in spec["path"]:
        data = data.get(key, MISSING) if isinstance(data, dict) else MISSING
    op = spec["op"]
    if op == "exists":
        decision = data is not MISSING
    elif op == "eq":
        literal = spec["value"]
        decision = type(data) is type(literal) and data == literal
    elif not exact_integer(data):
        decision = False
    elif op == "gt":
        decision = data > spec["value"]
    else:
        decision = data < spec["value"]
    return "true" if decision else "false"


@dataclass
class Graph:
    root: str
    nodes: dict
    children: dict
    parent: dict


def graph(document):
    if not isinstance(document, dict) or set(document) != {"schema_version", "id", "name", "nodes", "edges"}:
        raise ValueError("invalid workflow document")
    version = document["schema_version"]
    if type(version) is not int or version not in (1, 3) or not identifier(document["id"]):
        raise ValueError("invalid workflow version or id")
    name = document["name"]
    if not isinstance(name, str) or not name.strip() or len(name.encode("utf-8")) > 120:
        raise ValueError("invalid workflow name")
    nodes, edges = document["nodes"], document["edges"]
    if not isinstance(nodes, list) or not isinstance(edges, list) or not 1 <= len(nodes) <= MAX_NODES or len(edges) >= MAX_NODES:
        raise ValueError("invalid graph size")
    by_id = {}
    roots = []
    for node in nodes:
        if not isinstance(node, dict) or not identifier(node.get("id")) or node["id"] in by_id:
            raise ValueError("invalid or duplicate node")
        if version == 1:
            node = {key: value for key, value in node.items()
                    if key not in ("fields", "mcp", "position") or value is not None}
        keys = set(node) - {"position"}
        if "position" in node:
            position = node["position"]
            if not isinstance(position, dict) or set(position) != {"x", "y"} or any(
                type(coord) is not int or not -(1 << 31) <= coord < (1 << 31) for coord in position.values()
            ):
                raise ValueError("invalid position")
        if node.get("kind") == "manual" and keys == {"id", "kind"}:
            roots.append(node["id"])
        elif node.get("kind") == "set" and keys == {"id", "kind", "fields"}:
            payload(node["fields"])
        elif version == 3 and node.get("kind") == "condition" and keys == {"id", "kind", "predicate"}:
            predicate(node["predicate"])
        else:
            raise ValueError("invalid node configuration")
        by_id[node["id"]] = node
    if len(roots) != 1:
        raise ValueError("a single manual root is required")
    root = roots[0]
    children = {node: [] for node in by_id}
    parent = {}
    edge_fields = {"from", "to", "from_port"} if version == 3 else {"from", "to"}
    for edge in edges:
        if not isinstance(edge, dict) or set(edge) != edge_fields:
            raise ValueError("invalid edge fields")
        source, target = edge["from"], edge["to"]
        if (not identifier(source) or not identifier(target) or source not in by_id or target not in by_id
                or source == target or target == root or target in parent):
            raise ValueError("invalid edge or duplicate predecessor")
        port = edge.get("from_port", "main")
        ports = ("true", "false") if by_id[source]["kind"] == "condition" else ("main",)
        if port not in ports:
            raise ValueError("invalid source port")
        children[source].append((target, port))
        parent[target] = source
    for targets in children.values():
        targets.sort()
    reachable = set()
    pending = [root]
    while pending:
        node = pending.pop()
        if node in reachable:
            raise ValueError("cyclic graph")
        reachable.add(node)
        pending.extend(child for child, _ in children[node])
    if len(reachable) != len(by_id):
        raise ValueError("unreachable node")
    return Graph(root, by_id, children, parent)


@dataclass(frozen=True)
class Claim:
    run: int
    node: str
    worker: str
    epoch: int


def publish(db, document):
    graph(document)
    key = document["id"]
    with writer(db):
        number = db.execute("SELECT COALESCE(MAX(number),0)+1 FROM revision WHERE workflow=?", (key,)).fetchone()[0]
        db.execute("INSERT INTO revision VALUES(?,?,?)", (key, number, encoded(document)))
    return number


def event(db, run, kind, now, node=None, *, branch=None, decision=None):
    db.execute("INSERT INTO event(run,node,kind,time_ms,branch,decision) VALUES(?,?,?,?,?,?)",
               (run, node, kind, now, branch, decision))


def plan(db, workflow, publication):
    row = db.execute("SELECT document FROM revision WHERE workflow=? AND number=?", (workflow, publication)).fetchone()
    if row is None:
        raise ValueError("unknown publication")
    return graph(json.loads(row["document"]))


def queue(db, workflow, publication, data, now, *, replay_of=None):
    workflow_plan = plan(db, workflow, publication)
    run = db.execute("INSERT INTO run(workflow,publication,input,replay_of) VALUES(?,?,?,?)",
                     (workflow, publication, encoded(payload(data)), replay_of)).lastrowid
    for node in sorted(workflow_plan.nodes):
        root = node == workflow_plan.root
        db.execute("INSERT INTO step(run,node,parent,state,ready_ms) VALUES(?,?,?,?,?)",
                   (run, node, workflow_plan.parent.get(node), "ready" if root else "waiting", now if root else None))
    event(db, run, "run.queued", now)
    if replay_of is not None:
        event(db, run, "run.replayed", now)
    return run


def terminal(db, run, node, now):
    db.execute("UPDATE step SET state='dead_letter',worker=NULL,deadline_ms=NULL WHERE run=? AND node=?", (run, node))
    db.execute("UPDATE step SET state='cancelled',worker=NULL,deadline_ms=NULL WHERE run=? AND state IN ('waiting','ready','leased')", (run,))
    db.execute("UPDATE run SET state='dead_letter' WHERE id=?", (run,))
    event(db, run, "step.dead_letter", now, node)
    event(db, run, "run.dead_letter", now)


def claim(db, worker, now):
    with writer(db):
        expired = db.execute("SELECT run,node,attempt FROM step WHERE state='leased' AND deadline_ms<=? ORDER BY run,node", (now,)).fetchall()
        for item in expired:
            run, node, attempt = item
            released = db.execute("UPDATE step SET state='ready',ready_ms=?,worker=NULL,deadline_ms=NULL WHERE run=? AND node=? AND state='leased'",
                                  (now, run, node)).rowcount
            if released:
                event(db, run, "step.lease_expired", now, node)
                if attempt >= MAX_ATTEMPTS:
                    terminal(db, run, node, now)
        selected = db.execute("""
            SELECT step.run,step.node,step.epoch FROM step JOIN run ON step.run=run.id
            WHERE step.state='ready' AND step.ready_ms<=? AND run.state IN ('queued','running')
            ORDER BY step.ready_ms,step.run,step.node LIMIT 1
        """, (now,)).fetchone()
        if selected is None:
            return None
        run, node, epoch = selected
        db.execute("UPDATE step SET state='leased',attempt=attempt+1,epoch=epoch+1,worker=?,deadline_ms=? WHERE run=? AND node=?",
                   (worker, now + LEASE_MS, run, node))
        if db.execute("UPDATE run SET state='running' WHERE id=? AND state='queued'", (run,)).rowcount:
            event(db, run, "run.started", now)
        event(db, run, "step.claimed", now, node)
        return Claim(run, node, worker, epoch + 1)


def live(db, ticket, now):
    row = db.execute("""
        SELECT step.*,run.workflow,run.publication,run.input FROM step JOIN run ON step.run=run.id
        WHERE run.id=? AND step.node=? AND run.state='running' AND step.state='leased'
          AND step.worker=? AND step.epoch=? AND step.deadline_ms>?
    """, (ticket.run, ticket.node, ticket.worker, ticket.epoch, now)).fetchone()
    if row is None:
        raise ValueError("stale lease")
    return row


def fail(db, ticket, now, *, transient):
    with writer(db):
        item = live(db, ticket, now)
        if not transient or item["attempt"] >= MAX_ATTEMPTS:
            terminal(db, ticket.run, ticket.node, now)
            return
        ready = now + 100 * 2 ** (item["attempt"] - 1)
        db.execute("UPDATE step SET state='ready',ready_ms=?,worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
                   (ready, ticket.run, ticket.node))
        event(db, ticket.run, "step.retry_scheduled", now, ticket.node)


def finish(db, ticket, now):
    with writer(db):
        row = live(db, ticket, now)
        workflow = plan(db, row["workflow"], row["publication"])
        node = workflow.nodes[ticket.node]
        parent = row["parent"]
        prior = row["input"] if parent is None else db.execute(
            "SELECT output FROM step WHERE run=? AND node=? AND state='succeeded'", (ticket.run, parent),
        ).fetchone()[0]
        data = json.loads(prior)
        selected = None
        if node["kind"] == "set":
            data.update(node["fields"])
        elif node["kind"] == "condition":
            selected = choose(node["predicate"], data)
        db.execute("UPDATE step SET state='succeeded',output=?,chosen=?,worker=NULL,deadline_ms=NULL WHERE run=? AND node=?",
                   (encoded(payload(data)), selected, ticket.run, ticket.node))
        event(db, ticket.run, "step.succeeded", now, ticket.node)
        if selected is not None:
            event(db, ticket.run, "step.branch_selected", now, ticket.node, branch=selected)
        skipped = []
        for child, port in workflow.children[ticket.node]:
            if selected is None or selected == port:
                db.execute("UPDATE step SET state='ready',ready_ms=? WHERE run=? AND node=? AND state='waiting'", (now, ticket.run, child))
            else:
                skipped.append(child)
        subtree = []
        while skipped:
            child = skipped.pop()
            subtree.append(child)
            skipped.extend(next_child for next_child, _ in workflow.children[child])
        for child in sorted(subtree):
            updated = db.execute("UPDATE step SET state='skipped',skipped_by=? WHERE run=? AND node=? AND state='waiting'",
                                 (ticket.node, ticket.run, child)).rowcount
            if updated != 1:
                raise ValueError("unexpected child state")
            event(db, ticket.run, "step.skipped", now, child, decision=ticket.node)
        changed = db.execute("""
            UPDATE run SET state='succeeded' WHERE id=? AND NOT EXISTS(
                SELECT 1 FROM step WHERE run=run.id AND state NOT IN ('succeeded','skipped')
            )
        """, (ticket.run,)).rowcount
        if changed:
            event(db, ticket.run, "run.succeeded", now)


def replay(db, source, now):
    with writer(db):
        old = db.execute("SELECT workflow,publication,input,state FROM run WHERE id=?", (source,)).fetchone()
        if old["state"] in ("queued", "running"):
            raise ValueError("source still open")
        return queue(db, old["workflow"], old["publication"], json.loads(old["input"]), now, replay_of=source)


def result(db, run):
    rows = db.execute("""
        SELECT s.node,s.output FROM step s WHERE s.run=? AND s.state='succeeded'
        AND NOT EXISTS(SELECT 1 FROM step c WHERE c.run=s.run AND c.parent=s.node AND c.state<>'skipped')
        ORDER BY s.node
    """, (run,))
    return {item["node"]: json.loads(item["output"]) for item in rows}


def fixture(threshold=5):
    return {"schema_version": 3, "id": "routing", "name": "Route a value", "nodes": [
        {"id": "start", "kind": "manual"},
        {"id": "test", "kind": "condition", "predicate": {"op": "gt", "path": ["value"], "value": threshold}},
        {"id": "yes", "kind": "set", "fields": {"routed": "yes"}},
        {"id": "keep", "kind": "set", "fields": {"copy": True}},
        {"id": "no", "kind": "condition", "predicate": {"op": "exists", "path": ["extra"]}},
        {"id": "fallback", "kind": "set", "fields": {"routed": "fallback"}},
    ], "edges": [
        {"from": "start", "from_port": "main", "to": "test"},
        {"from": "test", "from_port": "true", "to": "yes"},
        {"from": "test", "from_port": "true", "to": "keep"},
        {"from": "test", "from_port": "false", "to": "no"},
        {"from": "no", "from_port": "false", "to": "fallback"},
    ]}


def legacy():
    return {"schema_version": 1, "id": "legacy", "name": "Existing fan-out", "nodes": [
        {"id": "start", "kind": "manual", "fields": None, "mcp": None, "position": None},
        {"id": "a", "kind": "set", "fields": {"copy": 1}},
        {"id": "b", "kind": "set", "fields": {"copy": 2}},
    ], "edges": [{"from": "start", "to": "a"}, {"from": "start", "to": "b"}]}


class WorkflowConditionsContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "conditions.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def queued(self, value, document=None):
        document = fixture() if document is None else document
        publication = publish(self.db, document)
        with writer(self.db):
            return queue(self.db, document["id"], publication, value, 0)

    def steps(self, run):
        return {row["node"]: (row["state"], row["attempt"], row["chosen"], row["skipped_by"])
                for row in self.db.execute("SELECT * FROM step WHERE run=?", (run,))}

    def events(self, run):
        return [tuple(row) for row in self.db.execute("SELECT kind,node,branch,decision FROM event WHERE run=? ORDER BY seq", (run,))]

    def drive(self, start=0, db=None):
        db = db or self.db
        for now in range(start, start + MAX_NODES):
            ticket = claim(db, "fixture", now)
            if ticket is None:
                return
            finish(db, ticket, now)
        self.fail("workflow did not settle")

    def test_predicates_are_typed_and_total(self):
        cases = [
            ({"op": "exists", "path": ["a", "b"]}, {"a": {"b": None}}, "true"),
            ({"op": "exists", "path": ["a", "b"]}, {"a": [None]}, "false"),
            ({"op": "eq", "path": ["a"], "value": None}, {}, "false"),
            ({"op": "eq", "path": ["a"], "value": None}, {"a": None}, "true"),
            ({"op": "eq", "path": ["a"], "value": True}, {"a": 1}, "false"),
            ({"op": "eq", "path": ["a"], "value": 1}, {"a": 1.0}, "false"),
            ({"op": "eq", "path": ["a.b"], "value": "exact"}, {"a.b": "exact", "a": {"b": "other"}}, "true"),
            ({"op": "gt", "path": ["a"], "value": 1}, {"a": "5"}, "false"),
            ({"op": "lt", "path": ["a"], "value": 1}, {"a": -3}, "true"),
            ({"op": "gt", "path": ["a"], "value": 1}, {"a": MAX_EXACT_INTEGER + 1}, "false"),
        ]
        for spec, data, selected in cases:
            with self.subTest(spec=spec):
                predicate(spec)
                self.assertEqual(choose(spec, data), selected)
        for spec in ({"op": "exists", "path": [], "value": True}, {"op": "gt", "path": ["a"], "value": True},
                     {"op": "eq", "path": ["é" * 33], "value": None}, {"op": "script", "path": ["a"]}):
            with self.assertRaises(ValueError):
                predicate(spec)

    def test_version_and_graph_validation(self):
        graph(legacy())
        graph(fixture())
        for version in (1, 2, True, 4):
            with self.assertRaises(ValueError):
                graph(fixture() | {"schema_version": version})
        for invalid in ({"from": "test", "from_port": "main", "to": "yes"},
                        {"from": "test", "from_port": "false", "to": "keep"},
                        {"from": "start", "from_port": "true", "to": "yes"},
                        {"from": "yes", "from_port": "main", "to": "start"},
                        {"from": "absent", "from_port": "main", "to": "yes"},
                        {"from": "test", "to": "yes"}):
            modified = fixture()
            modified["edges"][1] = invalid
            with self.subTest(edge=invalid), self.assertRaises(ValueError):
                graph(modified)
        cyclic = fixture()
        cyclic["edges"][0] = {"from": "yes", "from_port": "main", "to": "test"}
        with self.assertRaises(ValueError):
            graph(cyclic)

    def test_fanout_and_skipped_subtree_determinism(self):
        first = self.queued({"value": 8})
        altered = fixture()
        altered["nodes"].reverse()
        altered["edges"].reverse()
        second = self.queued({"value": 8}, altered)
        self.drive()
        expected = {"keep": {"value": 8, "copy": True}, "yes": {"value": 8, "routed": "yes"}}
        self.assertEqual(result(self.db, first), expected)
        self.assertEqual(result(self.db, second), expected)
        self.assertEqual(self.events(first), self.events(second))
        self.assertEqual(self.steps(first)["no"], ("skipped", 0, None, "test"))
        self.assertEqual(self.steps(first)["fallback"], ("skipped", 0, None, "test"))
        branch = self.events(first).index(("step.branch_selected", "test", "true", None))
        self.assertEqual(self.events(first)[branch + 1:branch + 3], [
            ("step.skipped", "fallback", None, "test"), ("step.skipped", "no", None, "test"),
        ])

    def test_unwired_selected_port_ends_at_condition(self):
        first = self.queued({"value": 0, "extra": None})
        second = self.queued({"value": 0})
        self.drive()
        self.assertEqual(result(self.db, first), {"no": {"value": 0, "extra": None}})
        self.assertEqual(result(self.db, second), {"fallback": {"value": 0, "routed": "fallback"}})
        self.assertEqual(self.steps(first)["fallback"], ("skipped", 0, None, "no"))
        self.assertEqual(self.events(first)[-1][0], "run.succeeded")

    def test_branch_commit_rolls_back_output_children_and_events(self):
        run = self.queued({"value": 8})
        finish(self.db, claim(self.db, "worker", 1), 1)
        gate = claim(self.db, "worker", 2)
        self.db.executescript("""
            CREATE TRIGGER fail_skip BEFORE INSERT ON event WHEN NEW.kind='step.skipped'
            BEGIN SELECT RAISE(ABORT,'reference failure'); END;
        """)
        with self.assertRaises(sqlite3.IntegrityError):
            finish(self.db, gate, 2)
        self.assertEqual(self.steps(run)["test"], ("leased", 1, None, None))
        self.assertTrue(all(self.steps(run)[child][0] == "waiting" for child in ("yes", "no", "keep", "fallback")))
        self.assertFalse(any(item[0] == "step.branch_selected" for item in self.events(run)))
        self.db.execute("DROP TRIGGER fail_skip;")
        finish(self.db, gate, 3)
        self.drive(3)
        self.assertEqual(sum(item[0] == "step.branch_selected" for item in self.events(run)), 1)

    def test_retry_expiry_and_reopen_do_not_repeat_committed_decision(self):
        run = self.queued({"value": 8})
        finish(self.db, claim(self.db, "worker", 1), 1)
        first = claim(self.db, "worker", 2)
        fail(self.db, first, 2, transient=True)
        self.assertIsNone(claim(self.db, "worker", 101))
        lost = claim(self.db, "worker", 102)
        with closing(connect(self.path)) as reopened:
            next_ticket = claim(reopened, "replacement", 102 + LEASE_MS)
            self.assertEqual(next_ticket.epoch, 3)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                finish(self.db, lost, 102 + LEASE_MS)
            finish(reopened, next_ticket, 102 + LEASE_MS)
            with self.assertRaisesRegex(ValueError, "stale lease"):
                finish(self.db, next_ticket, 103 + LEASE_MS)
        with closing(connect(self.path)) as reopened:
            self.drive(103 + LEASE_MS, reopened)
        self.assertEqual(self.steps(run)["test"], ("succeeded", 3, "true", None))
        self.assertEqual(sum(item[0] == "step.branch_selected" for item in self.events(run)), 1)

    def test_condition_exhausting_leases_never_records_a_branch(self):
        run = self.queued({"value": 8})
        finish(self.db, claim(self.db, "worker", 1), 1)
        for index in range(MAX_ATTEMPTS):
            ticket = claim(self.db, "worker", 2 + index * LEASE_MS)
            self.assertEqual(ticket.node, "test")
            self.assertEqual(ticket.epoch, index + 1)
        self.assertIsNone(claim(self.db, "reclaimer", 2 + MAX_ATTEMPTS * LEASE_MS))
        self.assertEqual(self.steps(run)["test"], ("dead_letter", MAX_ATTEMPTS, None, None))
        self.assertEqual(self.steps(run)["yes"], ("cancelled", 0, None, None))
        self.assertFalse(any(item[0] in ("step.branch_selected", "step.skipped") for item in self.events(run)))

    def test_dead_letter_preserves_previously_skipped_steps(self):
        run = self.queued({"value": 8})
        finish(self.db, claim(self.db, "worker", 1), 1)
        finish(self.db, claim(self.db, "worker", 2), 2)
        selected = claim(self.db, "worker", 3)
        fail(self.db, selected, 3, transient=False)
        self.assertEqual(self.steps(run)["no"], ("skipped", 0, None, "test"))
        self.assertEqual(self.steps(run)["yes"][0], "cancelled")
        self.assertEqual(self.events(run)[-1][0], "run.dead_letter")
        self.assertIsNone(claim(self.db, "worker", 4))

    def test_replay_uses_original_revision_and_input_after_edit(self):
        source = self.queued({"value": 8})
        with self.assertRaisesRegex(ValueError, "source still open"):
            replay(self.db, source, 1)
        self.drive()
        self.assertEqual(publish(self.db, fixture(20)), 2)
        repeated = replay(self.db, source, 100)
        with writer(self.db):
            latest = queue(self.db, "routing", 2, {"value": 8}, 100)
        self.drive(100)
        self.assertEqual(result(self.db, source), result(self.db, repeated))
        self.assertNotEqual(result(self.db, source), result(self.db, latest))
        row = self.db.execute("SELECT publication,replay_of FROM run WHERE id=?", (repeated,)).fetchone()
        self.assertEqual(tuple(row), (1, source))

    def test_existing_version_keeps_fanout_checkpoints_and_leaf_output(self):
        run = self.queued({"input": "existing"}, legacy())
        finish(self.db, claim(self.db, "worker", 1), 1)
        self.queued({"value": 8})
        with closing(connect(self.path)) as reopened:
            self.drive(2, reopened)
        self.assertEqual(result(self.db, run), {"a": {"input": "existing", "copy": 1}, "b": {"input": "existing", "copy": 2}})
        self.assertFalse(any("branch" in item[0] or "skipped" in item[0] for item in self.events(run)))
