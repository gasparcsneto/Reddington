"""Independent reference for a closed, verifiable workflow bundle."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass
from hashlib import sha256
import json
import math
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

import test_subworkflow_contract as calls
import test_workflow_batch_contract as batches
import test_workflow_conditions_contract as engine
import test_workflow_join_contract as joins
import test_workflow_wait_contract as timed
from test_memory_retention_contract import writer
from test_profile_goals_contract import connect

FORMAT = "reddington.workflow-bundle"
MAX_BUNDLE = 2 * 1024 * 1024
MAX_DOCUMENT = 512 * 1024
MAX_DEPTH = 96
MAX_REVISION = (1 << 53) - 1
SCHEMA = """
CREATE TABLE publication (
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    document BLOB NOT NULL,
    PRIMARY KEY(workflow,revision)
);
CREATE TABLE import_receipt (
    namespace TEXT PRIMARY KEY,
    checksum TEXT NOT NULL,
    root TEXT NOT NULL
);
"""


def digest(data):
    return sha256(data).hexdigest()


def encode(value):
    return json.dumps(value, allow_nan=False, ensure_ascii=False, separators=(",", ":"), sort_keys=True).encode("utf-8")


def distinct(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def integer(raw):
    value = int(raw)
    if not -(1 << 63) <= value < (1 << 64):
        raise ValueError("integer out of portable range")
    return -0.0 if raw == "-0" else value


def decimal(raw):
    value = float(raw)
    if not math.isfinite(value):
        raise ValueError("invalid JSON number")
    return value


def reject_constant(_):
    raise ValueError("expected a JSON number")


def parse(data, limit, **options):
    if not isinstance(data, bytes) or not 0 < len(data) <= limit:
        raise ValueError("JSON size exceeds its envelope")
    try:
        value = json.loads(data.decode("utf-8"), object_pairs_hook=distinct, parse_constant=reject_constant,
                           **({"parse_int": integer, "parse_float": decimal} | options))
    except (UnicodeError, RecursionError) as error:
        raise ValueError("invalid UTF-8 or JSON nesting") from error
    pending = [(value, 1)]
    while pending:
        entry, depth = pending.pop()
        if depth > MAX_DEPTH:
            raise ValueError("JSON nesting exceeds its envelope")
        if isinstance(entry, dict):
            pending.extend((value, depth + 1) for value in entry.values())
        elif isinstance(entry, list):
            pending.extend((value, depth + 1) for value in entry)
    return value


def permit(access):
    if access != "operator":
        raise PermissionError("workflow bundle requires operator access")


def reference(value):
    if (not isinstance(value, dict) or set(value) != {"id", "revision"}
            or not engine.identifier(value["id"]) or type(value["revision"]) is not int
            or not 1 <= value["revision"] <= MAX_REVISION):
        raise ValueError("invalid publication reference")
    return value["id"], value["revision"]


def rendered_ref(pair):
    return {"id": pair[0], "revision": pair[1]}


def validate(doc, expected):
    if not isinstance(doc, dict) or doc.get("id") != expected or type(doc.get("schema_version")) is not int:
        raise ValueError("document identity or version does not match")
    version = doc["schema_version"]
    if version in (1, 3):
        engine.graph(doc)
    elif version == 4:
        nodes, edges = doc.get("nodes"), doc.get("edges")
        if (not isinstance(nodes, list) or not isinstance(edges, list)
                or not all(isinstance(node, dict) and node.get("kind") in ("manual", "set", "condition", "wait") for node in nodes)
                or any(not isinstance(edge, dict) or set(edge) != {"from","from_port","to"} for edge in edges)):
            raise ValueError("invalid IR v4 graph")
        joins.graph(doc | {"schema_version": 5, "edges": [edge | {"to_port": "main"} for edge in edges]})
    elif version == 5:
        joins.graph(doc)
    elif version == 6:
        batches.projection(doc)
    elif version == 7:
        calls.projection(doc)
    else:
        raise ValueError("publication IR is outside the pure portability contract")


def dependencies(doc):
    return [(node["workflow_id"], node["revision"]) for node in doc["nodes"] if node["kind"] == "call"]


def visit(root, get_document):
    documents = {}

    def walk(pair, ancestry):
        if pair[0] in ancestry:
            raise ValueError("recursive publication reference")
        if len(ancestry) > calls.MAX_DEPTH:
            raise ValueError("subworkflow nesting limit")
        if pair not in documents:
            data = get_document(pair)
            doc = parse(data, MAX_DOCUMENT)
            validate(doc, pair[0])
            if ancestry and doc["schema_version"] < 5:
                raise ValueError("subworkflow target requires IR v5 to v7")
            documents[pair] = data, doc
        else:
            _, doc = documents[pair]
        total = 1
        for child in dependencies(doc):
            total += walk(child, (*ancestry, pair[0]))
            if total > calls.MAX_TREE_RUNS:
                raise ValueError("subworkflow tree reserve limit")
        return total

    walk(root, ())
    return documents


def export(db, access, root):
    permit(access)
    root = reference(root)

    def get_document(pair):
        row = db.execute("SELECT document FROM publication WHERE workflow=? AND revision=?", pair).fetchone()
        if row is None:
            raise ValueError("publication dependency is unavailable")
        return row[0]

    with db:
        db.execute("BEGIN")
        documents = visit(root, get_document)
    bundle = {
        "format": FORMAT, "version": 1, "root": rendered_ref(root),
        "documents": [rendered_ref(pair) | {"sha256": digest(data), "json": data.decode("utf-8")}
                      for pair, (data, _) in sorted(documents.items())],
    }
    data = encode(bundle)
    if len(data) > MAX_BUNDLE:
        raise ValueError("bundle exceeds its size limit")
    return data


def unpack(data):
    bundle = parse(data, MAX_BUNDLE)
    if (not isinstance(bundle, dict) or set(bundle) != {"format","version","root","documents"}
            or bundle["format"] != FORMAT or type(bundle["version"]) is not int or bundle["version"] != 1):
        raise ValueError("unsupported workflow bundle version or format")
    root = reference(bundle["root"])
    if not isinstance(bundle["documents"], list) or not 1 <= len(bundle["documents"]) <= calls.MAX_TREE_RUNS:
        raise ValueError("invalid publication count")
    documents = {}
    for entry in bundle["documents"]:
        if not isinstance(entry, dict) or set(entry) != {"id","revision","sha256","json"}:
            raise ValueError("invalid publication entry")
        pair = reference({key: entry[key] for key in ("id", "revision")})
        if pair in documents:
            raise ValueError("duplicate publication entry")
        if not isinstance(entry["json"], str):
            raise ValueError("publication bytes must be encoded as JSON text")
        try:
            body = entry["json"].encode("utf-8")
        except UnicodeError as error:
            raise ValueError("publication is not valid UTF-8") from error
        if len(body) > MAX_DOCUMENT or digest(body) != entry["sha256"]:
            raise ValueError("publication size or digest mismatch")
        documents[pair] = body

    def get_document(pair):
        if pair not in documents:
            raise ValueError("bundle dependency is missing")
        return documents[pair]

    closed = visit(root, get_document)
    if set(closed) != set(documents):
        raise ValueError("bundle contains unreachable publications")
    return root, closed


@dataclass(frozen=True)
class Number:
    token: str


def render_with_tokens(value):
    if isinstance(value, Number):
        return value.token
    if isinstance(value, list):
        return "[" + ",".join(map(render_with_tokens, value)) + "]"
    if isinstance(value, dict):
        return "{" + ",".join(encode(key).decode("utf-8") + ":" + render_with_tokens(item)
                              for key, item in sorted(value.items())) + "}"
    return encode(value).decode("utf-8")


@dataclass(frozen=True)
class Plan:
    namespace: str
    checksum: str
    root: str
    mapping: tuple


def planned(data, namespace):
    if not engine.identifier(namespace) or len(namespace) > 32:
        raise ValueError("invalid destination namespace")
    root, sources = unpack(data)
    mapping = {pair: f"{namespace}-{index:02}" for index, pair in enumerate(sorted(sources), start=1)}
    rewritten = {}
    for pair, (body, doc) in sources.items():
        exact = parse(body, MAX_DOCUMENT, parse_int=Number, parse_float=Number)
        exact["id"] = mapping[pair]
        for node, raw_node in zip(doc["nodes"], exact["nodes"], strict=True):
            if node["kind"] == "call":
                raw_node["workflow_id"] = mapping[(node["workflow_id"], node["revision"])]
                raw_node["revision"] = 1
        result = render_with_tokens(exact).encode("utf-8")
        validate(parse(result, MAX_DOCUMENT), mapping[pair])
        rewritten[mapping[pair]] = result
    return Plan(namespace, digest(data), mapping[root], tuple(sorted(mapping.items()))), rewritten


def occupied(db, plan, docs):
    receipt = db.execute("SELECT checksum,root FROM import_receipt WHERE namespace=?", (plan.namespace,)).fetchone()
    if receipt is not None and tuple(receipt) != (plan.checksum, plan.root):
        raise ValueError("destination namespace has a different import")
    for workflow, data in docs.items():
        rows = db.execute("SELECT revision,document FROM publication WHERE workflow=? ORDER BY revision", (workflow,)).fetchall()
        if receipt is None and rows:
            raise ValueError("destination workflow already exists")
        if receipt is not None and (not rows or tuple(rows[0]) != (1, data)):
            raise ValueError("prior import checkpoint differs")
    return receipt is not None


def preview(db, access, data, namespace):
    permit(access)
    plan, docs = planned(data, namespace)
    with db:
        db.execute("BEGIN")
        occupied(db, plan, docs)
    return plan


def apply(db, access, data, expected):
    permit(access)
    plan, docs = planned(data, expected.namespace)
    if plan != expected:
        raise ValueError("import differs from the reviewed bundle")
    with writer(db):
        if occupied(db, plan, docs):
            return True
        db.executemany("INSERT INTO publication(workflow,revision,document) VALUES (?,1,?)",
                       sorted(docs.items()))
        db.execute("INSERT INTO import_receipt VALUES (?,?,?)", (plan.namespace, plan.checksum, plan.root))
    return False


def flat():
    nodes = [{"id":"start", "kind":"manual"}] + [
        {"id":f"node-{index}", "kind":"set", "fields":{"result":index}}
        for index in range(1,10)
    ]
    edges = [{"from":before["id"],"to":after["id"]} for before, after in zip(nodes, nodes[1:])]
    return {"schema_version":1, "id":"source", "name":"Portable source", "nodes":nodes, "edges":edges}


class WorkflowPortabilityContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="reddington-bundle-")
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "bundle.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)

    def store(self, doc, number=1, body=None):
        with writer(self.db):
            self.db.execute("INSERT INTO publication VALUES (?,?,?)", (doc["id"], number, body or encode(doc)))

    def source(self):
        self.store(flat())
        return export(self.db, "operator", rendered_ref(("source",1)))

    def publication(self, workflow, number=1):
        row = self.db.execute("SELECT document FROM publication WHERE workflow=? AND revision=?",
                              (workflow,number)).fetchone()
        return row[0] if row else None

    def count(self):
        return tuple(self.db.execute("SELECT (SELECT count(*) FROM publication),(SELECT count(*) FROM import_receipt)").fetchone())

    def test_exports_and_imports_ten_nodes_nine_edges_with_exact_number_tokens(self):
        doc = flat()
        doc["nodes"][1]["fields"] = {"large":9_007_199_254_740_993, "float":1.0, "exponent":1.0, "negative_zero":0}
        body = encode(doc).replace(b'"exponent":1.0', b'"exponent":1e0').replace(b'"negative_zero":0', b'"negative_zero":-0')
        self.store(doc, body=body)
        first = export(self.db, "operator", rendered_ref(("source",1)))
        self.assertEqual(export(self.db, "operator", rendered_ref(("source",1))), first)
        self.assertEqual(json.loads(first)["documents"][0]["json"].encode(), body)
        plan = preview(self.db,"operator",first,"new")
        self.assertEqual(self.count(), (1,0))
        self.assertFalse(apply(self.db,"operator",first,plan))
        imported = self.publication(plan.root)
        self.assertIn(b'"large":9007199254740993', imported)
        self.assertIn(b'"float":1.0', imported)
        self.assertIn(b'"exponent":1e0', imported)
        self.assertIn(b'"negative_zero":-0', imported)
        saved = json.loads(imported)
        self.assertEqual((len(saved["nodes"]),len(saved["edges"])), (10,9))
        self.assertEqual(self.publication("source"), body)

    def test_preserves_two_pinned_versions_of_the_same_imported_target(self):
        self.store(calls.callee(value=314))
        self.store(calls.callee(value=999), number=2)
        parent = calls.caller(count=2)
        parent["nodes"][2]["revision"] = 2
        self.store(parent)
        bundle = export(self.db, "operator", rendered_ref(("parent",1)))
        plan = preview(self.db,"operator",bundle,"copy")
        self.assertFalse(apply(self.db,"operator",bundle,plan))
        names = dict(plan.mapping)
        new_parent = json.loads(self.publication(names["parent",1]))
        self.assertNotEqual(names["child",1],names["child",2])
        self.assertEqual([(node["workflow_id"],node["revision"]) for node in new_parent["nodes"][1:]],
                         [(names["child",1],1),(names["child",2],1)])
        for source,value in [(1,314),(2,999)]:
            self.assertEqual(json.loads(self.publication(names["child",source]))["nodes"][1]["fields"]["child"], value)
        copied = export(self.db, "operator", rendered_ref((plan.root,1)))
        self.assertEqual(len(unpack(copied)[1]),3)

    def test_condition_wait_and_batch_publications_retain_their_ir_and_configuration(self):
        for spec in [engine.fixture(), timed.fixture(1_500), batches.fixture(5)]:
            with self.subTest(version=spec["schema_version"]):
                self.store(spec)
                archive = export(self.db,"operator",rendered_ref((spec["id"],1)))
                plan = preview(self.db,"operator",archive,f'ir-{spec["schema_version"]}')
                self.assertFalse(apply(self.db,"operator",archive,plan))
                imported = json.loads(self.publication(plan.root))
                self.assertEqual(imported,spec | {"id":plan.root})

    def test_detects_corruption_duplicate_documents_and_wrong_format(self):
        data = self.source()
        manifest = json.loads(data)
        altered = json.loads(data)
        altered["documents"][0]["json"] += " "
        with self.assertRaisesRegex(ValueError,"digest"):
            preview(self.db,"operator",encode(altered),"new")
        for field,value in [("version",2),("version",1.0),("format","foreign")]:
            with self.subTest(field=field,value=value), self.assertRaisesRegex(ValueError,"unsupported"):
                preview(self.db,"operator",encode(manifest | {field:value}),"new")
        doubled = manifest | {"documents":manifest["documents"]*2}
        with self.assertRaisesRegex(ValueError,"duplicate publication"):
            preview(self.db,"operator",encode(doubled),"new")
        repeated = data.replace(b'"version":1', b'"version":1,"version":1', 1)
        with self.assertRaisesRegex(ValueError,"duplicate JSON key"):
            preview(self.db,"operator",repeated,"new")
        self.assertEqual(self.count(),(1,0))

    def test_rejects_missing_unreachable_and_recursive_dependencies(self):
        self.store(calls.callee())
        self.store(calls.caller())
        manifest = json.loads(export(self.db,"operator",rendered_ref(("parent",1))))
        doc = encode(flat())
        foreign = rendered_ref(("source",1)) | {"json":doc.decode(),"sha256":digest(doc)}
        with self.assertRaisesRegex(ValueError,"unreachable"):
            preview(self.db,"operator",encode(manifest | {"documents":manifest["documents"]+[foreign]}),"new")
        without_child = [entry for entry in manifest["documents"] if entry["id"]!="child"]
        with self.assertRaisesRegex(ValueError,"missing"):
            preview(self.db,"operator",encode(manifest | {"documents":without_child}),"new")
        recursive = calls.caller(workflow="circle", child="circle")
        data = encode(recursive)
        loop = manifest | {"root":rendered_ref(("circle",1)), "documents":[rendered_ref(("circle",1)) | {
            "json":data.decode(),"sha256":digest(data),
        }]}
        with self.assertRaisesRegex(ValueError,"recursive"):
            preview(self.db,"operator",encode(loop),"new")

    def test_review_requires_operator_and_compares_exact_bytes(self):
        data = self.source()
        plan = preview(self.db,"operator",data,"new")
        for action,args in [(export,(self.db,"profile",rendered_ref(("source",1)))),
                            (preview,(self.db,"profile",data,"new")),(apply,(self.db,"profile",data,plan))]:
            with self.assertRaises(PermissionError):
                action(*args)
        with self.assertRaisesRegex(ValueError,"reviewed bundle"):
            apply(self.db,"operator",data+b"\n",plan)
        self.assertEqual(self.count(),(1,0))

    def test_new_publication_between_preview_and_commit_is_a_conflict(self):
        data = self.source()
        plan = preview(self.db,"operator",data,"new")
        self.store(flat() | {"id":plan.root})
        with self.assertRaisesRegex(ValueError,"already exists"):
            apply(self.db,"operator",data,plan)
        self.assertEqual(self.count(),(2,0))
        self.assertIsNone(self.publication(plan.root,2))

    def test_same_review_is_idempotent_but_another_bundle_needs_a_new_namespace(self):
        data = self.source()
        plan = preview(self.db,"operator",data,"new")
        self.assertFalse(apply(self.db,"operator",data,plan))
        self.assertTrue(apply(self.db,"operator",data,plan))
        with self.assertRaisesRegex(ValueError,"different import"):
            preview(self.db,"operator",data+b"\n","new")
        self.assertEqual(self.count(),(2,1))

    def test_import_of_all_documents_and_receipt_rolls_back_on_failure(self):
        self.store(calls.callee())
        self.store(calls.caller())
        bundle = export(self.db,"operator",rendered_ref(("parent",1)))
        plan = preview(self.db,"operator",bundle,"new")
        self.db.execute("""CREATE TRIGGER fail_receipt BEFORE INSERT ON import_receipt
                           BEGIN SELECT RAISE(ABORT,'receipt fault'); END""")
        with self.assertRaisesRegex(sqlite3.IntegrityError,"receipt fault"):
            apply(self.db,"operator",bundle,plan)
        self.assertEqual(self.count(),(2,0))
        self.db.execute("DROP TRIGGER fail_receipt")
        with closing(connect(self.path)) as restarted:
            self.assertFalse(apply(restarted,"operator",bundle,plan))
        self.assertEqual(self.count(),(4,1))

    def test_concurrent_imports_have_one_commit_and_one_idempotent_result(self):
        data = self.source()
        plan = preview(self.db,"operator",data,"new")
        barrier = Barrier(2)

        def attempt():
            with closing(connect(self.path)) as executor:
                barrier.wait(timeout=5)
                return apply(executor,"operator",data,plan)

        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(attempt),pool.submit(attempt)]
            self.assertEqual(sorted(future.result() for future in futures),[False,True])
        self.assertEqual(self.count(),(2,1))

    def test_encoded_content_rejects_duplicate_keys_and_unsafe_numbers(self):
        data = self.source()
        manifest = json.loads(data)
        for initial,changed in [(b'"result":1', b'"result":1,"result":2'),
                                (b'"result":1', b'"result":18446744073709551616'),
                                (b'"result":1', b'"result":1e1000')]:
            body = manifest["documents"][0]["json"].encode().replace(initial,changed,1)
            entry = manifest["documents"][0] | {"json":body.decode(),"sha256":digest(body)}
            with self.assertRaises(ValueError):
                preview(self.db,"operator",encode(manifest | {"documents":[entry]}),"new")

    def test_bundle_and_document_limits_are_checked_before_import(self):
        with self.assertRaisesRegex(ValueError,"size"):
            preview(self.db,"operator",b"x"*(MAX_BUNDLE+1),"new")
        data = self.source()
        manifest = json.loads(data)
        body = "x"*(MAX_DOCUMENT+1)
        entry = manifest["documents"][0] | {"json":body,"sha256":digest(body.encode())}
        with self.assertRaisesRegex(ValueError,"size"):
            preview(self.db,"operator",encode(manifest | {"documents":[entry]}),"new")
        deep = b"["*(MAX_DEPTH+1)+b"null"+b"]"*(MAX_DEPTH+1)
        with self.assertRaisesRegex(ValueError,"nesting"):
            preview(self.db,"operator",deep,"new")
        self.assertEqual(self.count(),(1,0))

    def test_mcp_revision_and_outer_execution_state_are_outside_the_pure_bundle(self):
        self.store(flat() | {"schema_version":2})
        with self.assertRaisesRegex(ValueError,"outside"):
            export(self.db,"operator",rendered_ref(("source",1)))
        candidate = flat() | {"id":"other"}
        self.store(candidate)
        data = export(self.db,"operator",rendered_ref(("other",1)))
        extended = json.loads(data) | {"runs":[{"id":1}]}
        with self.assertRaisesRegex(ValueError,"unsupported"):
            preview(self.db,"operator",encode(extended),"new")
        self.assertEqual(self.count(),(2,0))
