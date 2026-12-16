"""Reference contract for bounded operator discovery of workflow drafts."""

import re
import unittest
from tempfile import TemporaryDirectory
from pathlib import Path

from test_workflow_publication_contract import Drafts


def list_drafts(store, *, operator, after=None, limit=20):
    if not operator:
        raise PermissionError("operator session required")
    if not 1 <= limit <= 50 or (after is not None and not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", after)):
        raise ValueError("invalid draft page")
    rows = store.db.execute(
        """SELECT d.workflow, substr(json_extract(d.body,'$.name'),1,120),
                  d.generation, d.base,
                  (SELECT MAX(r.revision) FROM publication r WHERE r.workflow=d.workflow),
                  p.revision
           FROM draft d
           LEFT JOIN draft_receipt p ON p.workflow=d.workflow AND p.generation=d.generation
           WHERE d.workflow > ? COLLATE BINARY
           ORDER BY d.workflow COLLATE BINARY
           LIMIT ?""",
        (after or "", limit + 1),
    ).fetchall()
    items = [dict(zip(("workflow_id", "name", "generation", "base_revision",
                       "published_revision", "generation_publication"), row)) for row in rows[:limit]]
    return {"items": items, "next_after": items[-1]["workflow_id"] if len(rows) > limit else None}


class DraftCatalog(unittest.TestCase):
    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.store = Drafts(Path(scratch.name) / "test.sqlite")
        self.addCleanup(self.store.db.close)

    def save(self, workflow, name=None):
        self.store.save(workflow, None, None, {"name": name or workflow, "entry": "synthetic-only"})

    def test_operator_scope_and_metadata_projection(self):
        self.save("draft", "ç" * 150)
        self.store.legacy_publish("published-only", None, {"entry": "legacy"})
        with self.assertRaises(PermissionError):
            list_drafts(self.store, operator=False)
        result = list_drafts(self.store, operator=True)
        self.assertEqual(result, {"items": [{"workflow_id": "draft", "name": "ç" * 120,
                                           "generation": 1, "base_revision": None,
                                           "published_revision": None, "generation_publication": None}], "next_after": None})
        with self.assertRaises(KeyError):
            self.store.read("draft")

    def test_explicit_limits_and_cursor_validation(self):
        for limit in (0, 51):
            with self.assertRaises(ValueError):
                list_drafts(self.store, operator=True, limit=limit)
        for after in ("", "../draft", "x" * 65, "não"):
            with self.assertRaises(ValueError):
                list_drafts(self.store, operator=True, after=after)
        self.assertEqual(list_drafts(self.store, operator=True), {"items": [], "next_after": None})

    def test_binary_cursor_and_inserts_on_either_side(self):
        for key in ("a", "z", "B"):
            self.save(key)
        first = list_drafts(self.store, operator=True, limit=2)
        self.assertEqual([item["workflow_id"] for item in first["items"]], ["B", "a"])
        self.assertEqual(first["next_after"], "a")
        self.save("A")
        self.save("m")
        rest = list_drafts(self.store, operator=True, after=first["next_after"], limit=2)
        self.assertEqual([item["workflow_id"] for item in rest["items"]], ["m", "z"])
        self.assertIsNone(rest["next_after"])
        again = list_drafts(self.store, operator=True, limit=50)
        self.assertEqual([item["workflow_id"] for item in again["items"]], ["A", "B", "a", "m", "z"])

    def test_latest_revision_and_generation_receipt_are_independent(self):
        self.save("example")
        self.store.publish("example", 1, None)
        self.store.legacy_publish("example", 1, {"entry": "newer publication"})
        visible = list_drafts(self.store, operator=True)["items"][0]
        self.assertEqual(visible["published_revision"], 2)
        self.assertEqual(visible["generation_publication"], 1)
        self.store.save("example", 1, 2, {"name": "next_after", "entry": "draft only"})
        current = list_drafts(self.store, operator=True)["items"][0]
        self.assertEqual((current["generation"], current["base_revision"]), (2, 2))
        self.assertIsNone(current["generation_publication"])


if __name__ == "__main__":
    unittest.main()
