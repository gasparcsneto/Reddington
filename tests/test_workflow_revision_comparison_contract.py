"""Reference contract for scoped workflow comparisons without payload disclosure."""

from collections import Counter
from dataclasses import dataclass
import json
import sqlite3
import unittest


@dataclass(frozen=True)
class Number:
    literal: str


def document(text):
    return json.loads(text, parse_int=Number, parse_float=Number)


def by_node(workflow):
    nodes = {node["id"]: node for node in workflow["nodes"]}
    if len(nodes) != len(workflow["nodes"]):
        raise ValueError("duplicate node IDs")
    return nodes


def edge_counts(workflow):
    return Counter(
        (edge["from"], "route" if "from_route" in edge else "port",
         edge.get("from_route", edge.get("from_port", "main")), edge["to"],
         edge.get("to_port", "main"))
        for edge in workflow["edges"]
    )


def changes(before, after):
    result = [
        {"kind": "workflow_field", "field": key}
        for key in ("name", "schema_version") if before[key] != after[key]
    ]
    old, new = by_node(before), by_node(after)
    for identity in sorted(old.keys() | new.keys()):
        if identity not in old:
            result.append({"kind": "node_added", "node": identity})
        elif identity not in new:
            result.append({"kind": "node_removed", "node": identity})
        else:
            missing = object()
            fields = [field for field in sorted(old[identity].keys() | new[identity].keys())
                      if old[identity].get(field, missing) != new[identity].get(field, missing)]
            if fields:
                result.append({"kind": "node_changed", "node": identity, "fields": fields})
    prior, current = edge_counts(before), edge_counts(after)
    for edge in sorted(prior.keys() | current.keys()):
        if prior[edge] != current[edge]:
            result.append({"kind": "edge_changed", "edge": edge, "before_count": prior[edge],
                           "after_count": current[edge]})
    return result


class Conflict(Exception):
    pass


def compare(db, *, operator, workflow, revision, generation, after=0, limit=20):
    if not operator:
        raise PermissionError("operator session required")
    if min(revision, generation) < 1 or after < 0 or not 1 <= limit <= 50:
        raise ValueError("invalid comparison selector")
    row = db.execute("SELECT p.body, d.generation, d.body FROM drafts d JOIN publications p "
                     "ON p.workflow=d.workflow WHERE d.workflow=? AND p.revision=?",
                     (workflow, revision)).fetchone()
    if row is None:
        raise KeyError(workflow)
    saved, actual_generation, draft = row
    if actual_generation != generation:
        raise Conflict()
    result = changes(document(saved), document(draft))
    end = after + limit
    return {"workflow": workflow, "revision": revision, "generation": generation,
            "items": result[after:end], "next_after": end if end < len(result) else None}


def fixture(nodes, edges=(), name="Workflow"):
    return json.dumps({"name": name, "schema_version": 9, "nodes": nodes, "edges": edges})


class DraftComparison(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(":memory:")
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE drafts(workflow TEXT PRIMARY KEY,generation INTEGER,body TEXT);
            CREATE TABLE publications(workflow TEXT,revision INTEGER,body TEXT,
                                      PRIMARY KEY(workflow,revision));
        """)

    def seed(self, before, after):
        self.db.execute("INSERT INTO publications VALUES ('sample',1,?)", (before,))
        self.db.execute("INSERT INTO drafts VALUES ('sample',2,?)", (after,))

    def read(self, **overrides):
        selector = {"operator": True, "workflow": "sample", "revision": 1, "generation": 2}
        return compare(self.db, **(selector | overrides))

    def test_values_keep_exact_numeric_type_and_ignore_object_key_order(self):
        before = fixture([{"id": "a", "fields": {"x": 1, "y": "sensitive-synthetic"}},
                          {"id": "b", "fields": {"x": 4, "y": 2}}])
        after = fixture([{"id": "b", "fields": {"y": 2, "x": 4}},
                         {"id": "a", "fields": {"y": "sensitive-synthetic", "x": 1.0}}])
        self.seed(before, after)
        page = self.read()
        self.assertEqual(page["items"], [{"kind": "node_changed", "node": "a", "fields": ["fields"]}])
        self.assertNotIn("sensitive-synthetic", json.dumps(page))

    def test_routes_and_ports_are_distinct_and_edge_multiplicity_is_visible(self):
        edge = {"from": "a", "to": "b"}
        self.seed(fixture([], [edge, edge]),
                  fixture([], [edge | {"from_port": "main", "to_port": "main"},
                               edge | {"from_route": "main"}]))
        self.assertEqual(self.read()["items"], [
            {"kind": "edge_changed", "edge": ("a", "port", "main", "b", "main"),
             "before_count": 2, "after_count": 1},
            {"kind": "edge_changed", "edge": ("a", "route", "main", "b", "main"),
             "before_count": 0, "after_count": 1},
        ])

    def test_scope_and_generation_are_checked_on_every_page(self):
        self.seed(fixture([{"id": "a"}]), fixture([{"id": "b"}], name="Draft"))
        first = self.read(limit=2)
        second = self.read(limit=2, after=first["next_after"])
        self.assertEqual([item["kind"] for item in first["items"] + second["items"]],
                         ["workflow_field", "node_removed", "node_added"])
        self.assertIsNone(second["next_after"])
        with self.assertRaises(PermissionError):
            self.read(operator=False)
        with self.assertRaises(KeyError):
            self.read(revision=2)
        self.db.execute("UPDATE drafts SET generation=3")
        with self.assertRaises(Conflict):
            self.read(after=2)

    def test_ambiguous_node_id_does_not_hide_changes(self):
        self.seed(fixture([{"id": "a"}]), fixture([{"id": "b"}, {"id": "b"}]))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.read()


if __name__ == "__main__":
    unittest.main()
