"""Reference lifecycle for one workflow draft and immutable publications."""

from contextlib import closing
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier, Thread
import unittest


SCHEMA = """
CREATE TABLE IF NOT EXISTS publication (
    workflow TEXT NOT NULL,
    revision INTEGER NOT NULL,
    body TEXT NOT NULL,
    PRIMARY KEY(workflow, revision)
);
CREATE TABLE IF NOT EXISTS draft (
    workflow TEXT PRIMARY KEY,
    generation INTEGER NOT NULL,
    base INTEGER,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS draft_receipt (
    workflow TEXT NOT NULL,
    generation INTEGER NOT NULL,
    base INTEGER,
    revision INTEGER NOT NULL,
    PRIMARY KEY(workflow, generation),
    FOREIGN KEY(workflow, revision) REFERENCES publication(workflow, revision)
);
"""


class Conflict(Exception):
    pass


class Drafts:
    def __init__(self, database):
        self.db = sqlite3.connect(database, isolation_level="IMMEDIATE")
        self.db.execute("PRAGMA foreign_keys=ON")
        self.db.executescript(SCHEMA)

    def begin(self):
        self.db.execute("BEGIN IMMEDIATE")

    def head(self, workflow):
        return self.db.execute(
            "SELECT MAX(revision) FROM publication WHERE workflow=?", (workflow,),
        ).fetchone()[0]

    def read(self, workflow, revision=None):
        row = self.db.execute(
            "SELECT body FROM publication WHERE workflow=? AND revision=?",
            (workflow, self.head(workflow) if revision is None else revision),
        ).fetchone()
        if row is None:
            raise KeyError(workflow)
        return json.loads(row[0])

    def save(self, workflow, expected, base, graph):
        with self.db:
            self.begin()
            current = self.db.execute("SELECT generation FROM draft WHERE workflow=?", (workflow,)).fetchone()
            if expected != (current or (None,))[0] or base != self.head(workflow):
                raise Conflict()
            revision = (expected or 0) + 1
            self.db.execute(
                "INSERT INTO draft VALUES (?,?,?,?) ON CONFLICT(workflow) DO UPDATE "
                "SET generation=excluded.generation,base=excluded.base,body=excluded.body",
                (workflow, revision, base, json.dumps(graph)),
            )
            return revision

    def insert_publication(self, workflow, base, body):
        # Placeholder for the current complete graph and authority validators.
        if json.loads(body).get("entry") is None:
            raise ValueError("missing entry")
        revision = (base or 0) + 1
        self.db.execute("INSERT INTO publication VALUES (?,?,?)", (workflow, revision, body))
        return revision

    def legacy_publish(self, workflow, base, graph):
        with self.db:
            self.begin()
            if base != self.head(workflow):
                raise Conflict()
            return self.insert_publication(workflow, base, json.dumps(graph))

    def publish(self, workflow, generation, base, *, interrupt=False):
        with self.db:
            self.begin()
            receipt = self.db.execute(
                "SELECT base,revision FROM draft_receipt WHERE workflow=? AND generation=?",
                (workflow, generation),
            ).fetchone()
            if receipt is not None and receipt[0] == base:
                return receipt[1]
            draft = self.db.execute(
                "SELECT generation,base,body FROM draft WHERE workflow=?", (workflow,),
            ).fetchone()
            if draft is None or draft[:2] != (generation, base) or base != self.head(workflow):
                raise Conflict()
            revision = self.insert_publication(workflow, base, draft[2])
            if interrupt:
                raise InterruptedError()
            self.db.execute("INSERT INTO draft_receipt VALUES (?,?,?,?)",
                            (workflow, generation, base, revision))
            return revision


class PublicationContract(unittest.TestCase):
    def setUp(self):
        self.scratch = TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.database = Path(self.scratch.name) / "contract.sqlite"
        self.store = Drafts(self.database)
        self.addCleanup(self.store.db.close)

    def test_draft_only_is_not_resolvable_for_execution(self):
        self.assertEqual(self.store.save("flow", None, None, {}), 1)
        with self.assertRaises(KeyError):
            self.store.read("flow")
        with self.assertRaises(ValueError):
            self.store.publish("flow", 1, None)
        self.assertIsNone(self.store.head("flow"))

    def test_lost_acknowledgment_returns_same_old_revision_after_new_publication(self):
        self.store.save("flow", None, None, {"entry": "one"})
        self.assertEqual(self.store.publish("flow", 1, None), 1)
        self.store.save("flow", 1, 1, {"entry": "two"})
        self.assertEqual(self.store.publish("flow", 2, 1), 2)
        with closing(Drafts(self.database).db) as connection:
            self.assertEqual(connection.execute("SELECT COUNT(*) FROM draft_receipt").fetchone(), (2,))
        self.assertEqual(self.store.publish("flow", 1, None), 1)
        self.assertEqual(self.store.read("flow", 1), {"entry": "one"})
        self.assertEqual(self.store.read("flow"), {"entry": "two"})

    def test_legacy_publication_requires_explicit_rebase(self):
        self.assertEqual(self.store.legacy_publish("flow", None, {"entry": "existing"}), 1)
        self.store.save("flow", None, 1, {"entry": "from-draft"})
        self.store.legacy_publish("flow", 1, {"entry": "elsewhere"})
        with self.assertRaises(Conflict):
            self.store.publish("flow", 1, 1)
        with self.assertRaises(Conflict):
            self.store.save("flow", 1, 1, {"entry": "old-base"})
        self.assertEqual(self.store.save("flow", 1, 2, {"entry": "reviewed"}), 2)
        self.assertEqual(self.store.publish("flow", 2, 2), 3)
        self.assertEqual(self.store.read("flow", 1), {"entry": "existing"})

    def test_interrupted_publication_rolls_back_receipt_and_revision(self):
        self.store.save("flow", None, None, {"entry": "one"})
        with self.assertRaises(InterruptedError):
            self.store.publish("flow", 1, None, interrupt=True)
        self.assertIsNone(self.store.head("flow"))
        self.assertEqual(self.store.publish("flow", 1, None), 1)

    def test_concurrent_save_admits_one_generation(self):
        self.store.save("flow", None, None, {"entry": "one"})
        ready = Barrier(2)
        results = []

        def save(target):
            store = Drafts(self.database)
            with closing(store.db):
                ready.wait(timeout=3)
                try:
                    results.append(store.save("flow", 1, None, {"entry": target}))
                except Conflict:
                    results.append("conflict")

        workers = [Thread(target=save, args=(target,)) for target in ("a", "b")]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join(timeout=5)
        self.assertCountEqual(results, [2, "conflict"])

    def test_concurrent_publication_and_legacy_publish_cannot_share_base(self):
        self.store.save("flow", None, None, {"entry": "draft"})
        ready = Barrier(2)
        results = []

        def attempt(mode):
            store = Drafts(self.database)
            with closing(store.db):
                ready.wait(timeout=3)
                try:
                    revision = (store.publish("flow", 1, None) if mode == "draft"
                                else store.legacy_publish("flow", None, {"entry": "legacy"}))
                    results.append(revision)
                except Conflict:
                    results.append("conflict")

        workers = [Thread(target=attempt, args=(mode,)) for mode in ("draft", "legacy")]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join(timeout=5)
        self.assertCountEqual(results, [1, "conflict"])


if __name__ == "__main__":
    unittest.main()
