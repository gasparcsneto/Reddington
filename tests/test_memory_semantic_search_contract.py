"""SQLite contract reference and a synthetic lexical/vector comparison."""

from contextlib import closing
import hashlib
import json
import math
import sqlite3
import struct
import sys
import unittest

from test_memory_retention_contract import writer
from test_memory_text_search_contract import SEARCH as TEXT_SEARCH


SCHEMA = """
PRAGMA foreign_keys=ON;
CREATE TABLE profile_memory (
    profile TEXT, key TEXT, value TEXT, updated_ms INTEGER, expires_ms INTEGER, revision TEXT,
    PRIMARY KEY (profile,key)
);
CREATE TABLE configuration (profile TEXT PRIMARY KEY, fingerprint TEXT, generation INTEGER);
CREATE TABLE vectors (
    profile TEXT, key TEXT, revision TEXT, fingerprint TEXT, generation INTEGER, value BLOB,
    PRIMARY KEY (profile,key),
    FOREIGN KEY (profile,key) REFERENCES profile_memory(profile,key) ON DELETE CASCADE
);
CREATE TRIGGER replace_vector AFTER UPDATE ON profile_memory BEGIN
    DELETE FROM vectors WHERE profile=OLD.profile AND key=OLD.key;
END;
"""
DIMENSION = 3
MANIFEST = {"version": 1, "runtime": "synthetic", "weights": "synthetic",
            "tokenizer": "synthetic", "pooling": "mean", "dimension": DIMENSION,
            "prefixes": ["document:", "query:"], "format": "normalized-f32le"}
CORPUS = [
    ("alpha", "transit", "recarregar o bilhete de transporte coletivo", [1, 0, 0]),
    ("alpha", "currency", "cotação da moeda estrangeira", [0, 1, 0]),
    ("alpha", "bike", "ajustar os freios da bicicleta", [0, 0, 1]),
    ("beta", "foreign", "crédito para pegar o ônibus", [1, 0, 0]),
]
CASES = [
    ("literal", "cotação", [0, 1, 0], {"currency"}),
    ("paraphrase-pt", "crédito para pegar o ônibus", [1, 0, 0], {"transit"}),
    ("paraphrase-en", "add money to my transit card", [1, 0, 0], {"transit"}),
    ("no-relevant", "mapa astronômico", [-1, -1, -1], set()),
]


def fingerprint(manifest):
    return hashlib.sha256(json.dumps(manifest, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def normalize(values):
    if len(values) != DIMENSION or any(
        type(value) not in (int, float) or not abs(value) <= 3.4028234663852886e38
        for value in values
    ):
        raise ValueError("invalid embedding values")
    norm = math.hypot(*values)
    if not norm:
        raise ValueError("zero embedding norm")
    return struct.pack(f"<{DIMENSION}f", *(value / norm for value in values))


def opt_in(db, profile, manifest):
    with writer(db):
        db.execute(
            """INSERT INTO configuration VALUES (?,?,1)
               ON CONFLICT(profile) DO UPDATE SET fingerprint=excluded.fingerprint,generation=generation+1""",
            (profile, fingerprint(manifest)),
        )
        db.execute("DELETE FROM vectors WHERE profile=?", (profile,))


def source(db, profile, key, now):
    return db.execute(
        """SELECT n.revision,c.fingerprint,c.generation FROM profile_memory n
           JOIN configuration c ON c.profile=n.profile
           WHERE n.profile=? AND n.key=? AND (n.expires_ms IS NULL OR n.expires_ms>?)""",
        (profile, key, now),
    ).fetchone()


def publish(db, profile, key, snapshot, values, now):
    encoded = normalize(values)
    with writer(db):
        if snapshot is None or source(db, profile, key, now) != snapshot:
            return False
        db.execute("""INSERT INTO vectors VALUES(?,?,?,?,?,?) ON CONFLICT(profile,key) DO UPDATE SET
                      revision=excluded.revision,fingerprint=excluded.fingerprint,generation=excluded.generation,
                      value=excluded.value""", (profile, key, *snapshot, encoded))
        return True


def rank(db, login_profile, profile, embedding, now=20, limit=10):
    # The provider callback runs only after scope and configuration have been checked.
    if login_profile is None or profile != login_profile:
        raise PermissionError("semantic search requires own profile")
    current = db.execute("SELECT fingerprint,generation FROM configuration WHERE profile=?", (profile,)).fetchone()
    if current is None:
        raise RuntimeError("semantic search unavailable")
    if type(limit) is not int or not 1 <= limit <= 16:
        raise ValueError("invalid limit")
    query = struct.unpack(f"<{DIMENSION}f", normalize(embedding()))
    db.execute("BEGIN")
    with db:
        live_config = db.execute(
            "SELECT fingerprint,generation FROM configuration WHERE profile=?", (profile,)
        ).fetchone()
        if live_config != current:
            raise RuntimeError("semantic search unavailable")
        rows = db.execute(
            """SELECT n.key,n.updated_ms,n.expires_ms,v.value FROM profile_memory n LEFT JOIN vectors v ON
                      v.profile=n.profile AND v.key=n.key AND v.revision=n.revision AND v.fingerprint=? AND v.generation=?
               WHERE n.profile=? AND (n.expires_ms IS NULL OR n.expires_ms>?)""",
            (*current, profile, now),
        ).fetchall()
    scored = []
    for key, updated, expiry, encoded in rows:
        if encoded is None:
            continue
        values = struct.unpack(f"<{DIMENSION}f", encoded)
        score = sum(a * b for a, b in zip(query, values, strict=True))
        item = {"key": key, "updated_ms": updated}
        if expiry is not None:
            item["expires_ms"] = expiry
        scored.append((score, item))
    scored.sort(key=lambda pair: (-pair[0], pair[1]["key"].encode()))
    return {"index_state": "ready" if len(rows) == len(scored) else "indexing",
            "items": [item for _, item in scored[:limit]]}


def seed(db):
    db.executescript(SCHEMA)
    for profile in ("alpha", "beta"):
        opt_in(db, profile, MANIFEST)
    for profile, key, text, fixture in CORPUS:
        with db:
            db.execute("INSERT INTO profile_memory VALUES (?,?,?,10,NULL,?)", (profile, key, text, key + "-v1"))
        assert publish(db, profile, key, source(db, profile, key, 20), fixture, 20)


def metrics(items, relevant):
    if not relevant:
        return {"returned": len(items), "recall_at_5": None, "ndcg_at_5": None}
    recall = len(set(items) & relevant) / len(relevant)
    dcg = sum(1 / math.log2(pos + 2) for pos, key in enumerate(items) if key in relevant)
    ideal = sum(1 / math.log2(pos + 2) for pos in range(min(len(relevant), 5)))
    return {"returned": len(items), "recall_at_5": recall, "ndcg_at_5": dcg / ideal}


def compare(db):
    result = []
    for name, term, embedding, relevant in CASES:
        literal = [key for key, _, _ in db.execute(TEXT_SEARCH, ("alpha", "", 20, term, 5))]
        vector = [item["key"] for item in rank(db, "alpha", "alpha", lambda: embedding, limit=5)["items"]]
        result.append({"case": name, "relevant": sorted(relevant), "literal": literal, "fixture_vectors": vector,
                       "literal_metrics": metrics(literal, relevant), "fixture_metrics": metrics(vector, relevant)})
    return result


class MemorySemanticContract(unittest.TestCase):
    def setUp(self):
        self.db = self.enterContext(closing(sqlite3.connect(":memory:")))
        seed(self.db)

    def test_profile_authorization_precedes_the_embedding_provider(self):
        def forbidden():
            self.fail("unauthorized request reached the provider")

        for profile in (None, "beta"):
            with self.subTest(profile=profile), self.assertRaises(PermissionError):
                rank(self.db, profile, "alpha", forbidden)
        with self.assertRaises(RuntimeError):
            rank(self.db, "ordinary", "ordinary", forbidden)
        page = rank(self.db, "alpha", "alpha", lambda: [1, 0, 0], limit=1)
        self.assertEqual(page, {"index_state": "ready", "items": [{"key": "transit", "updated_ms": 10}]})

    def test_edit_and_expiry_fence_in_flight_publication(self):
        original = source(self.db, "alpha", "transit", 20)
        with self.db:
            self.db.execute("UPDATE profile_memory SET revision='new',expires_ms=25 WHERE key='transit'")
        self.assertFalse(publish(self.db, "alpha", "transit", original, [1, 0, 0], 21))
        pending = source(self.db, "alpha", "transit", 24)
        self.assertEqual(rank(self.db, "alpha", "alpha", lambda: [1, 0, 0], 24)["index_state"], "indexing")
        self.assertTrue(publish(self.db, "alpha", "transit", pending, [1, 0, 0], 24))
        self.assertFalse(publish(self.db, "alpha", "transit", pending, [1, 0, 0], 25))
        self.assertNotIn("transit", [item["key"] for item in rank(self.db, "alpha", "alpha", lambda: [1, 0, 0], 25)["items"]])
        with self.db:
            self.db.execute("DELETE FROM profile_memory WHERE key='transit'")
        self.assertIsNone(self.db.execute("SELECT 1 FROM vectors WHERE key='transit'").fetchone())

    def test_model_reconfiguration_fences_pending_work_and_pending_requests(self):
        original = source(self.db, "alpha", "transit", 20)
        opt_in(self.db, "alpha", MANIFEST | {"pooling": "cls"})
        modified = source(self.db, "alpha", "transit", 20)
        self.assertNotEqual(original[1], modified[1])
        opt_in(self.db, "alpha", MANIFEST)
        returned = source(self.db, "alpha", "transit", 20)
        self.assertEqual(original[1], returned[1])
        self.assertNotEqual(original[2], returned[2])
        self.assertFalse(publish(self.db, "alpha", "transit", original, [1, 0, 0], 20))
        self.assertEqual(rank(self.db, "alpha", "alpha", lambda: [1, 0, 0]), {"index_state": "indexing", "items": []})

        def embed_while_reconfigured():
            opt_in(self.db, "alpha", MANIFEST)
            return [1, 0, 0]

        with self.assertRaises(RuntimeError):
            rank(self.db, "alpha", "alpha", embed_while_reconfigured)

    def test_invalid_vectors_and_stable_ties(self):
        for malformed in ([1, 2], [0, 0, 0], [1, float("nan"), 2], [1, float("inf"), 2],
                          [1, 1e100, 2], [1, 10 ** 1000, 2], [1, True, 2]):
            with self.subTest(malformed=malformed), self.assertRaises(ValueError):
                rank(self.db, "alpha", "alpha", lambda: malformed)
        self.assertEqual([row["key"] for row in rank(self.db, "alpha", "alpha", lambda: [1, 1, 1])["items"]],
                         ["bike", "currency", "transit"])

    def test_restore_rebuilds_from_live_notes_and_does_not_read_backup_vectors(self):
        restored = self.enterContext(closing(sqlite3.connect(":memory:")))
        self.db.backup(restored)
        with restored:
            restored.execute("DELETE FROM vectors")
            restored.execute("UPDATE configuration SET generation=generation+1")
        self.assertEqual(rank(restored, "alpha", "alpha", lambda: [1, 0, 0]), {"index_state": "indexing", "items": []})
        self.assertTrue(publish(restored, "alpha", "transit", source(restored, "alpha", "transit", 20), [1, 0, 0], 20))
        self.assertEqual(rank(restored, "alpha", "alpha", lambda: [1, 0, 0])["items"][0]["key"], "transit")

    def test_comparison_uses_the_same_corpus_and_reports_nonrelevant_results(self):
        literal, pt, en, empty = compare(self.db)
        self.assertEqual(literal["literal"], ["currency"])
        self.assertEqual(literal["fixture_vectors"][0], "currency")
        for paraphrase in (pt, en):
            self.assertEqual(paraphrase["literal"], [])
            self.assertEqual(paraphrase["fixture_vectors"][0], "transit")
        self.assertEqual(empty["literal_metrics"]["returned"], 0)
        self.assertEqual(empty["fixture_metrics"]["returned"], 3)
        self.assertIsNone(empty["fixture_metrics"]["recall_at_5"])


if __name__ == "__main__":
    if sys.argv[1:] == ["--report"]:
        with closing(sqlite3.connect(":memory:")) as database:
            seed(database)
            print(json.dumps({"sqlite": sqlite3.sqlite_version, "embedding_method": "handcrafted fixture vectors",
                              "profile": "alpha", "k": 5, "cases": compare(database)}, indent=2))
    else:
        unittest.main()
