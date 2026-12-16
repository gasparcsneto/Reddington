"""SQLite contract for copying an immutable publication into a new draft."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass, replace
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest


SCHEMA = """
CREATE TABLE publication(id TEXT, revision INTEGER, graph TEXT, protected INTEGER, PRIMARY KEY(id,revision));
CREATE TABLE workflow(id TEXT PRIMARY KEY, revision INTEGER);
CREATE TABLE run(id INTEGER PRIMARY KEY, workflow TEXT, revision INTEGER);
CREATE TABLE draft(id TEXT PRIMARY KEY, generation INTEGER, base INTEGER, graph TEXT);
CREATE TABLE restore_receipt(id TEXT, key TEXT, actor TEXT, source INTEGER, base INTEGER, expected INTEGER,
                             generation INTEGER, PRIMARY KEY(id,key));
"""


class Conflict(Exception):
    """The confirmed selectors no longer match the current draft or publication."""


@dataclass(frozen=True)
class Restore:
    workflow: str
    key: str
    source: int
    base: int
    generation: int | None


def restore(db, actor, request):
    if not actor:
        raise PermissionError("operator session required")
    if not all(re.fullmatch(r"[A-Za-z0-9_-]{1,64}", value) for value in (request.workflow, request.key)):
        raise ValueError("invalid restore ID")
    if min(request.source, request.base) < 1 or (request.generation is not None and request.generation < 1):
        raise ValueError("invalid restore selector")
    with db:
        db.execute("BEGIN IMMEDIATE")
        prior = db.execute("""SELECT actor,source,base,expected,generation FROM restore_receipt
                              WHERE id=? AND key=?""", (request.workflow, request.key)).fetchone()
        selectors = (actor, request.source, request.base, request.generation)
        if prior is not None:
            if prior[:4] != selectors:
                raise Conflict()
            return prior[1], prior[2], prior[4]

        publication = db.execute(
            """SELECT w.revision,p.protected FROM workflow w JOIN publication p
               ON p.id=w.id AND p.revision=w.revision WHERE w.id=?""", (request.workflow,),
        ).fetchone()
        source = db.execute("SELECT graph,protected FROM publication WHERE id=? AND revision=?",
                            (request.workflow, request.source)).fetchone()
        if publication is None or source is None:
            raise LookupError("publication missing")
        if publication[1] or source[1]:
            raise PermissionError("manual restore requires an eligible publication")
        draft = db.execute("SELECT generation FROM draft WHERE id=?", (request.workflow,)).fetchone()
        generation = draft[0] if draft else None
        if generation != request.generation or publication[0] != request.base:
            raise Conflict()

        restored = (generation or 0) + 1
        db.execute("""INSERT INTO draft VALUES(?,?,?,?) ON CONFLICT(id) DO UPDATE SET
                      generation=excluded.generation,base=excluded.base,graph=excluded.graph""",
                   (request.workflow, restored, request.base, source[0]))
        db.execute("INSERT INTO restore_receipt VALUES(?,?,?,?,?,?,?)",
                   (request.workflow, request.key, *selectors, restored))
        return request.source, request.base, restored


class WorkflowRestoreContract(unittest.TestCase):
    def setUp(self):
        self.scratch = TemporaryDirectory(prefix="reddington-restore-contract-")
        self.addCleanup(self.scratch.cleanup)
        self.path = Path(self.scratch.name) / "workflow.sqlite"
        self.db = sqlite3.connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        self.db.executemany("INSERT INTO publication VALUES(?,?,?,?)",
                            [("demo", 1, "historical", 0), ("demo", 2, "published", 0),
                             ("other", 4, "other workflow", 0),
                             ("protected-source", 1, "protected history", 1),
                             ("protected-source", 2, "manual now", 0),
                             ("protected-live", 1, "manual history", 0),
                             ("protected-live", 2, "protected now", 1)])
        self.db.executemany("INSERT INTO workflow VALUES(?,?)",
                            [("demo", 2), ("protected-source", 2), ("protected-live", 2)])
        self.db.execute("INSERT INTO run VALUES(1, 'demo', 2)")
        self.db.commit()
        self.request = Restore("demo", "confirmed", 1, 2, None)

    def test_copy_creates_a_draft_but_keeps_publication_and_history(self):
        self.assertEqual(restore(self.db, "operator", self.request), (1, 2, 1))
        self.assertEqual(self.db.execute("SELECT generation,base,graph FROM draft").fetchone(),
                         (1, 2, "historical"))
        self.assertEqual(self.db.execute("SELECT revision FROM workflow").fetchone(), (2,))
        self.assertEqual(self.db.execute("SELECT workflow,revision FROM run").fetchone(), ("demo", 2))
        self.assertEqual(self.db.execute("SELECT graph FROM publication WHERE revision=1").fetchone(),
                         ("historical",))

    def test_replay_recovers_original_generation_after_reopen_and_new_draft(self):
        self.assertEqual(restore(self.db, "operator", self.request), (1, 2, 1))
        restore(self.db, "operator", replace(self.request, key="second", source=2, generation=1))
        with closing(sqlite3.connect(self.path)) as reopened:
            self.assertEqual(restore(reopened, "operator", self.request), (1, 2, 1))
            with self.assertRaises(Conflict):
                restore(reopened, "another-operator", self.request)
            with self.assertRaises(Conflict):
                restore(reopened, "operator", replace(self.request, source=2))
            self.assertEqual(reopened.execute("SELECT generation,graph FROM draft").fetchone(),
                             (2, "published"))

    def test_wrong_base_or_protected_source_cannot_change_draft(self):
        with self.assertRaises(ValueError):
            restore(self.db, "operator", replace(self.request, key="../invalid"))
        with self.assertRaises(Conflict):
            restore(self.db, "operator", replace(self.request, base=1))
        with self.assertRaises(PermissionError):
            restore(self.db, "operator", replace(self.request, workflow="protected-source"))
        with self.assertRaises(PermissionError):
            restore(self.db, "operator", replace(self.request, workflow="protected-live"))
        with self.assertRaises(LookupError):
            restore(self.db, "operator", replace(self.request, source=4))
        with self.assertRaises(PermissionError):
            restore(self.db, None, self.request)
        self.assertIsNone(self.db.execute("SELECT generation FROM draft").fetchone())

    def test_concurrent_restores_have_one_winner(self):
        barrier = Barrier(2)

        def attempt(key):
            with closing(sqlite3.connect(self.path)) as worker:
                barrier.wait(timeout=3)
                try:
                    restore(worker, "operator", replace(self.request, key=key))
                    return "saved"
                except Conflict:
                    return "conflict"

        with ThreadPoolExecutor(max_workers=2) as pool:
            self.assertCountEqual(pool.map(attempt, ("one", "two")), ["saved", "conflict"])
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM restore_receipt").fetchone(), (1,))

    def test_failed_receipt_rolls_back_draft(self):
        self.db.executescript("""CREATE TRIGGER failed_receipt BEFORE INSERT ON restore_receipt
                                 BEGIN SELECT RAISE(ABORT, 'receipt unavailable'); END;""")
        with self.assertRaises(sqlite3.IntegrityError):
            restore(self.db, "operator", self.request)
        self.assertIsNone(self.db.execute("SELECT generation FROM draft").fetchone())
        self.assertIsNone(self.db.execute("SELECT generation FROM restore_receipt").fetchone())


if __name__ == "__main__":
    unittest.main()
