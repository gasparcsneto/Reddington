"""Read-only SQLite model for revision-scoped inspection of a single workflow step."""

from contextlib import closing
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import unittest

import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_switch_contract as switch
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

SCHEMA = switch.SCHEMA + """
ALTER TABLE run ADD COLUMN expired_ms INTEGER;
ALTER TABLE step ADD COLUMN failure_code TEXT;
"""
SAFE_FAILURES = {"invalid_output", "expression_missing", "expression_type", "expression_range",
                 "expression_budget", "payload_too_large", "lease_attempt_limit", "transient"}


def source(node, edge):
    if "from_route" in edge:
        return {"kind": "step", "node": node, "from_route": edge["from_route"]}
    return {"kind": "step", "node": node, "from_port": edge.get("from_port", "main")}


def ports(db, run, node, step, publication, materialized):
    if node["kind"] == "manual":
        return [{"port":"main","state":"produced","source":{"kind":"workflow_input"}}]
    incoming = db.execute("""
        SELECT port,source,source_port,state,decision FROM input_edge WHERE run=? AND target=? ORDER BY ordinal
    """, (run, node["id"])).fetchall()
    if incoming:
        return [{
            "port":row["port"], "state":row["state"],
            "source": source(row["source"], {"from_port" if row["source_port"] in switch.FIXED_PORTS else "from_route":
                                               row["source_port"]}),
            **({"decision":row["decision"]} if row["decision"] is not None else {}),
        } for row in incoming]
    if materialized:
        raise ValueError("materialized workflow has no input disposition")
    parent, = [edge for edge in publication["edges"] if edge["to"] == node["id"]]
    if step["state"] == "skipped":
        state = "skipped"
    else:
        predecessor = db.execute("SELECT state FROM step WHERE run=? AND node=?", (run, parent["from"])).fetchone()
        state = "produced" if predecessor["state"] == "succeeded" else "pending"
    return [{"port":"main","state":state,"source":source(parent["from"], parent),
             **({"decision":step["skipped_by"]} if state == "skipped" else {})}]


def load_payload(db, run, node=None):
    if node is None:
        row = db.execute("SELECT input FROM run WHERE id=?", (run,)).fetchone()
    else:
        row = db.execute("SELECT output FROM step WHERE run=? AND node=? AND state='succeeded'",
                         (run, node)).fetchone()
    if row is None or row[0] is None or len(row[0].encode("utf-8")) > engine.MAX_BYTES:
        raise ValueError("invalid workflow checkpoint")
    return engine.payload(json.loads(row[0]))


def examine(db, run, node_id, *, role, payload=None, port=None):
    if role != "operator":
        raise PermissionError("operator required")
    if (not engine.identifier(node_id) or payload not in (None, "input", "output")
            or (payload == "input") != (port is not None) or (port is not None and not engine.identifier(port))):
        raise ValueError("invalid inspection request")
    with db:
        db.execute("BEGIN")
        return inspect_snapshot(db, run, node_id, payload, port)


def inspect_snapshot(db, run, node_id, payload, port):
    row = db.execute("""
        SELECT r.workflow,r.publication,r.expired_ms,json_extract(d.document,'$.schema_version') version,
            EXISTS(SELECT 1 FROM execution_plan p WHERE p.run=r.id AND json_extract(p.document,'$.target') IS NOT NULL) partial
        FROM run r JOIN revision d ON r.workflow=d.workflow AND r.publication=d.number WHERE r.id=?
    """, (run,)).fetchone()
    if row is None:
        raise LookupError("run not found")
    if row["expired_ms"] is not None:
        raise FileNotFoundError("run details expired")
    if row["version"] == 2:
        raise PermissionError("protected workflow")
    workflow = json.loads(db.execute("SELECT document FROM revision WHERE workflow=? AND number=?",
                                     (row["workflow"], row["publication"])).fetchone()[0])
    node = next((node for node in workflow["nodes"] if node["id"] == node_id), None)
    if node is None:
        raise LookupError("node not found")
    scope = {"run":run,"workflow":row["workflow"],"revision":row["publication"],"node":node_id}
    step = db.execute("SELECT state,attempt,skipped_by,failure_code FROM step WHERE run=? AND node=?",
                      (run, node_id)).fetchone()
    if step is None:
        if not row["partial"]:
            raise ValueError("missing step in integral execution")
        return scope | {"state":"outside_projection","inputs":[],"output":"unavailable"}
    incoming = ports(db, run, node, step, workflow, row["partial"] or row["version"] >= 5)
    result = scope | {"state":step["state"],"attempt":step["attempt"],"inputs":incoming,
                      "output":"produced" if step["state"] == "succeeded" else "unavailable"}
    if step["state"] == "dead_letter":
        code = step["failure_code"]
        result["failure"] = code if code in SAFE_FAILURES else "execution_failed"
    if payload == "input":
        selected = next((item for item in incoming if item["port"] == port), None)
        if selected is None:
            raise LookupError("input port not found")
        if selected["state"] == "produced":
            predecessor = selected["source"].get("node")
            result["checkpoint"] = load_payload(db, run, predecessor)
    if payload == "output" and result["output"] == "produced":
        result["checkpoint"] = load_payload(db, run, node_id)
    return result


def inspected(db, run, node, **kwargs):
    return examine(db, run, node, role="operator", **kwargs)


def drive(db, completion, now=0):
    for _ in range(engine.MAX_NODES):
        ticket = engine.claim(db, "inspection-fixture", now)
        if ticket is None:
            return
        completion(db, ticket, now)
    raise AssertionError("fixture did not settle")


class WorkflowNodeInspectionContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "inspect.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.executescript(SCHEMA)

    def test_metadata_reads_no_checkpoint_and_root_input_is_a_typed_object(self):
        revision = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, revision, {"score":95,"price":1.0})
        with patch(__name__ + ".load_payload", side_effect=AssertionError("metadata loads no payload")):
            view = inspected(self.db, run, "start")
        self.assertEqual(view["state"], "ready")
        self.assertEqual(view["inputs"], [{"port":"main","state":"produced","source":{"kind":"workflow_input"}}])
        self.assertEqual(view["output"],"unavailable")
        checkpoint = inspected(self.db, run, "start", payload="input", port="main")["checkpoint"]
        self.assertEqual(checkpoint, {"score":95,"price":1.0})
        self.assertIs(type(checkpoint["price"]), float)
        self.assertNotIn("checkpoint", inspected(self.db, run, "start", payload="output"))

    def test_join_preserves_named_input_order_and_only_reads_the_requested_predecessor(self):
        version = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, version, {"score":95})
        drive(self.db, switch.finish)
        view = inspected(self.db, run, "join")
        self.assertEqual([(entry["port"],entry["state"]) for entry in view["inputs"]],
                         [("staff","skipped"),("express","produced")])
        self.assertEqual(view["inputs"][0]["decision"], "gate")
        with patch(__name__ + ".load_payload", wraps=load_payload) as read:
            skipped = inspected(self.db, run, "join", payload="input", port="staff")
            self.assertNotIn("checkpoint", skipped)
            self.assertFalse(read.called)
            produced = inspected(self.db, run, "join", payload="input", port="express")
            read.assert_called_once_with(self.db, run, "urgent")
            self.assertEqual(produced["checkpoint"]["bucket"], "urgent")
        self.assertEqual(inspected(self.db, run, "urgent")["inputs"][0]["source"],
                         {"kind":"step","node":"gate","from_route":"critical"})
        aggregate = inspected(self.db, run, "join", payload="output")["checkpoint"]
        self.assertEqual(aggregate["inputs"][0], {"port":"staff","state":"skipped"})

    def test_join_can_distinguish_waiting_input_from_a_discarded_route(self):
        version = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, version, {"score":95})
        for _ in range(2):
            lease = engine.claim(self.db, "sequential", 0)
            switch.finish(self.db, lease, 0)
        pending = inspected(self.db, run, "join", payload="input", port="express")
        self.assertEqual(pending["state"], "waiting")
        self.assertEqual([item["state"] for item in pending["inputs"]], ["skipped", "pending"])
        self.assertNotIn("checkpoint", pending)

    def test_partial_scope_distinguishes_an_excluded_node_from_a_discarded_target(self):
        revision = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, revision, {"score":95}, "review")
        drive(self.db, switch.finish)
        excluded = inspected(self.db, run, "urgent", payload="output")
        self.assertEqual((excluded["state"],excluded["inputs"],excluded["output"]),
                         ("outside_projection",[],"unavailable"))
        self.assertNotIn("checkpoint", excluded)
        target = inspected(self.db, run, "review", payload="input", port="main")
        self.assertEqual(target["state"], "skipped")
        self.assertEqual(target["inputs"][0]["source"]["from_route"], "review")
        self.assertNotIn("checkpoint", target)

    def test_binary_legacy_provenance_remains_pinned_after_a_new_publication(self):
        version = engine.publish(self.db, engine.fixture(threshold=5))
        with writer(self.db):
            run = engine.queue(self.db, engine.fixture()["id"], version, {"value":8}, 0)
        drive(self.db, engine.finish)
        engine.publish(self.db, engine.fixture(threshold=20))
        plan = engine.plan(self.db, engine.fixture()["id"], 1)
        gate = next(node for node in plan.nodes.values() if node["kind"] == "condition")
        children = dict((port, node) for node, port in plan.children[gate["id"]])
        hit = inspected(self.db, run, children["true"], payload="input", port="main")
        self.assertEqual(hit["revision"], 1)
        self.assertEqual(hit["inputs"][0]["source"]["from_port"], "true")
        self.assertEqual(hit["checkpoint"], {"value":8})
        skipped = inspected(self.db, run, children["false"], payload="input", port="main")
        self.assertEqual(skipped["inputs"][0]["decision"], gate["id"])
        self.assertNotIn("checkpoint", skipped)

    def test_authority_and_retention_fence_checkpoint_loading(self):
        revision = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, revision, {"score":95})
        with patch(__name__ + ".load_payload", side_effect=AssertionError("private payload accessed")):
            with self.assertRaises(PermissionError):
                examine(self.db, run, "start", role="profile", payload="input", port="main")
            with writer(self.db):
                self.db.execute("UPDATE run SET expired_ms=10 WHERE id=?", (run,))
            with self.assertRaisesRegex(FileNotFoundError, "expired"):
                inspected(self.db, run, "start", payload="input", port="main")
            with writer(self.db):
                self.db.execute("INSERT INTO revision VALUES('protected',1,?)", (json.dumps({"schema_version":2}),))
                restricted = self.db.execute("INSERT INTO run(workflow,publication,input) VALUES('protected',1,'{}')").lastrowid
            with self.assertRaisesRegex(PermissionError, "protected"):
                inspected(self.db, restricted, "start", payload="input", port="main")

    def test_read_snapshot_and_concurrent_retention_linearize_without_writing(self):
        version = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, version, {"score":95})
        drive(self.db, switch.finish)
        writes = self.db.total_changes

        original = load_payload

        def expire_then_load(connection, run_id, node):
            with closing(connect(self.path)) as retention, writer(retention):
                retention.execute("UPDATE run SET expired_ms=10 WHERE id=?", (run_id,))
            return original(connection, run_id, node)

        with patch(__name__ + ".load_payload", side_effect=expire_then_load):
            first = inspected(self.db, run, "urgent", payload="output")
        self.assertEqual(first["checkpoint"]["bucket"], "urgent")
        self.assertEqual(self.db.total_changes, writes)
        with self.assertRaisesRegex(FileNotFoundError, "expired"):
            inspected(self.db, run, "urgent", payload="output")

    def test_payload_budget_rejects_oversize_storage_without_loading_it_for_metadata(self):
        version = switch.publish(self.db, switch.fixture())
        run = switch.submit(self.db, version, {})
        oversized = json.dumps({"fixture":"x" * engine.MAX_BYTES})
        with writer(self.db):
            self.db.execute("UPDATE run SET input=? WHERE id=?", (oversized, run))
        self.assertEqual(inspected(self.db, run, "start")["state"], "ready")
        with patch(__name__ + ".json.loads", wraps=json.loads) as parsed:
            with self.assertRaisesRegex(ValueError, "invalid workflow checkpoint"):
                inspected(self.db, run, "start", payload="input", port="main")
            self.assertEqual(parsed.call_count, 1)
            self.assertNotIn(oversized, [call.args[0] for call in parsed.call_args_list])

    def test_missing_port_and_failure_differ_from_a_valid_empty_checkpoint(self):
        document = switch.fixture()
        document["nodes"].append({"id":"empty","kind":"set","fields":{}})
        document["edges"].append(joins.edge("start","empty"))
        revision = switch.publish(self.db, document)
        run = switch.submit(self.db, revision, {})
        with self.assertRaisesRegex(LookupError, "node"):
            inspected(self.db, run, "missing")
        with self.assertRaisesRegex(LookupError, "port"):
            inspected(self.db, run, "join",payload="input",port="absent")
        with self.assertRaisesRegex(ValueError, "request"):
            inspected(self.db, run, "start",payload="output",port="main")
        drive(self.db, switch.finish)
        done = inspected(self.db, run, "empty",payload="output")
        self.assertEqual(done["output"], "produced")
        self.assertEqual(done["checkpoint"], {})
        broken = switch.submit(self.db, revision, {})
        lease = engine.claim(self.db, "failed-worker", 0)
        engine.fail(self.db, lease, 0, transient=False)
        with writer(self.db):
            self.db.execute("UPDATE step SET failure_code='arbitrary fixture text' WHERE run=? AND node=?", (broken,lease.node))
        failed = inspected(self.db, broken, lease.node,payload="output")
        self.assertEqual((failed["state"],failed["failure"],failed["output"]),
                         ("dead_letter","execution_failed","unavailable"))
        self.assertNotIn("checkpoint", failed)
