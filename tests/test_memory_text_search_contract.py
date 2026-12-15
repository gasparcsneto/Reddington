"""Executable SQLite reference for proposed profile memory text search."""

from contextlib import closing
import re
import sqlite3
import unittest

from test_memory_retention_contract import LEGACY, MIGRATION


SEARCH = """
SELECT key, updated_ms, expires_ms
FROM profile_memory
WHERE profile = ? AND key COLLATE BINARY > ?
    AND (expires_ms IS NULL OR expires_ms > ?)
    AND (instr(key, ?4) > 0 OR instr(value, ?4) > 0)
ORDER BY key COLLATE BINARY
LIMIT ?
"""
ID = re.compile(r"[A-Za-z0-9_-]{1,64}")


def search(db, profile, body, now, *, login):
    """Model the authorization decision and one-page query, with no HTTP server."""
    if login is None or login not in {("operator", None), ("profile", profile)}:
        raise PermissionError("profile access required")
    if not ID.fullmatch(profile):
        raise ValueError("invalid profile")
    if not isinstance(body, dict) or "query" not in body or body.keys() - {"query", "limit", "after"}:
        raise TypeError("invalid search request")
    if not isinstance(body["query"], str) or ("limit" in body and type(body["limit"]) is not int) or (
        "after" in body and not isinstance(body["after"], str)
    ):
        raise TypeError("invalid search request")
    query = body["query"]
    limit = body.get("limit", 10)
    after = body.get("after", "")
    if not query.strip(" \t\r\n\v\f") or "\0" in query or len(query.encode("utf-8")) > 256:
        raise ValueError("invalid search query")
    if not 1 <= limit <= 16 or ("after" in body and not ID.fullmatch(after)):
        raise ValueError("invalid search page")

    rows = db.execute(SEARCH, (profile, after, now, query, limit + 1)).fetchall()
    items = []
    for key, updated_ms, expires_ms in rows[:limit]:
        item = {"key": key, "updated_ms": updated_ms}
        if expires_ms is not None:
            item["expires_ms"] = expires_ms
        items.append(item)
    return {"items": items, "next_after": items[-1]["key"] if len(rows) > limit else None}


class MemoryTextSearchContract(unittest.TestCase):
    def setUp(self):
        self.db = self.enterContext(closing(sqlite3.connect(":memory:")))
        self.db.executescript(LEGACY)
        self.db.execute("INSERT INTO profile_memory VALUES ('alpha', 'search', 'legacy literal', 1)")
        self.db.commit()
        self.db.executescript(MIGRATION)

    def put(self, key, value, *, profile="alpha", expires=None):
        self.db.execute("INSERT INTO profile_memory VALUES (?, ?, ?, 1, ?)", (profile, key, value, expires))
        self.db.commit()

    def find(self, query, now=20, **page):
        return search(self.db, "alpha", {"query": query, **page}, now, login=("profile", "alpha"))

    def test_legacy_key_and_literal_matching(self):
        self.put("unicode", "café %_ '")
        self.put("upper", "CAFÉ")
        self.put("decomposed", "cafe\u0301")
        self.assertEqual(self.find("search")["items"], [{"key": "search", "updated_ms": 1}])
        self.assertEqual(self.find("legacy literal")["items"], self.find("search")["items"])
        self.assertEqual(self.find("café")["items"], [{"key": "unicode", "updated_ms": 1}])
        self.assertEqual(self.find("café %_ '")["items"], self.find("café")["items"])
        self.assertEqual(self.find(" %_ ")["items"], self.find("café")["items"])
        self.assertEqual(self.find("' OR 1=1 --"), {"items": [], "next_after": None})

    def test_scope_before_sql_and_operator_explicit_scope(self):
        self.put("alpha-only", "shared term")
        self.put("beta-only", "shared term", profile="beta")
        statements = []
        self.db.set_trace_callback(statements.append)
        for denied in (None, ("profile", "beta"), ("revoked", "alpha")):
            with self.subTest(denied=denied), self.assertRaises(PermissionError):
                search(self.db, "alpha", {"query": "shared term"}, 20, login=denied)
        self.assertEqual(statements, [])
        self.db.set_trace_callback(None)
        self.assertEqual(self.find("shared term")["items"], [{"key": "alpha-only", "updated_ms": 1}])
        self.assertEqual(
            search(self.db, "beta", {"query": "shared term"}, 20, login=("operator", None))["items"],
            [{"key": "beta-only", "updated_ms": 1}],
        )

    def test_expiry_boundary_and_metadata_only_before_collection(self):
        self.put("at-boundary", "temporary private value", expires=20)
        self.put("future", "temporary private value", expires=21)
        self.put("permanent", "temporary private value")
        self.assertEqual(self.find("private", now=20), {"items": [
            {"key": "future", "updated_ms": 1, "expires_ms": 21},
            {"key": "permanent", "updated_ms": 1},
        ], "next_after": None})
        self.assertEqual(self.find("private", now=21)["items"], [{"key": "permanent", "updated_ms": 1}])
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM profile_memory").fetchone()[0], 4)

    def test_binary_pagination_with_deleted_cursor_and_live_changes(self):
        for key in ("b", "_", "A", "a"):
            self.put(key, "page token")
        first = self.find("page token", limit=2)
        self.assertEqual(first["items"], [{"key": "A", "updated_ms": 1}, {"key": "_", "updated_ms": 1}])
        self.assertEqual(first["next_after"], "_")
        self.db.execute("DELETE FROM profile_memory WHERE profile='alpha' AND key='_'")
        self.put("B", "page token")
        self.put("c", "page token", expires=21)
        second = self.find("page token", now=21, limit=2, after=first["next_after"])
        self.assertEqual(second, {"items": [{"key": "a", "updated_ms": 1}, {"key": "b", "updated_ms": 1}],
                                  "next_after": None})

    def test_bounded_page_sizes(self):
        for index in range(31):
            self.put(f"note{index:02d}", "bounded")
        default = self.find("bounded")
        first = self.find("bounded", limit=16)
        final = self.find("bounded", limit=16, after=first["next_after"])
        self.assertEqual((len(default["items"]), default["next_after"]), (10, "note09"))
        self.assertEqual((len(first["items"]), first["next_after"]), (16, "note15"))
        self.assertEqual((len(final["items"]), final["next_after"]), (15, None))

    def test_validation_by_type_value_and_byte_length(self):
        for body in ({}, [], {"query": None}, {"query": "x", "limit": True}, {"query": "x", "after": None},
                     {"query": "x", "extra": "secret"}):
            with self.subTest(body=body), self.assertRaisesRegex(TypeError, "^invalid search request$"):
                search(self.db, "alpha", body, 20, login=("profile", "alpha"))
        for body in ({"query": ""}, {"query": "   \t\n"}, {"query": "x\0y"}, {"query": "é" * 129},
                     {"query": "x", "limit": 0}, {"query": "x", "limit": 17},
                     {"query": "x", "after": ""}, {"query": "x", "after": "invalid cursor"}):
            with self.subTest(body=body), self.assertRaises(ValueError):
                search(self.db, "alpha", body, 20, login=("profile", "alpha"))
        self.put("max-length", "é" * 128)
        self.assertEqual(self.find("é" * 128)["items"], [{"key": "max-length", "updated_ms": 1}])


if __name__ == "__main__":
    unittest.main()
