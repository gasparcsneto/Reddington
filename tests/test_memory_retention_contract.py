"""Reference SQLite and receipt rules for the proposed profile-memory contract."""

from contextlib import closing, contextmanager
from dataclasses import asdict, dataclass
import json
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
import unittest

YEAR_MS = 365 * 24 * 60 * 60 * 1000
CAPACITY = 32
BATCH = 128
OMITTED = object()

LEGACY = """
CREATE TABLE profile_memory (
    profile TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, updated_ms INTEGER NOT NULL,
    PRIMARY KEY (profile, key)
);
CREATE TABLE agent_turns (id INTEGER PRIMARY KEY, reply TEXT NOT NULL);
PRAGMA user_version=9;
"""
MIGRATION = """
BEGIN IMMEDIATE;
ALTER TABLE profile_memory ADD COLUMN expires_ms INTEGER
    CHECK (expires_ms IS NULL OR (typeof(expires_ms)='integer' AND expires_ms > updated_ms));
CREATE INDEX profile_memory_expiry ON profile_memory (expires_ms, profile, key)
    WHERE expires_ms IS NOT NULL;
PRAGMA user_version=10;
COMMIT;
"""
LIVE = "(expires_ms IS NULL OR expires_ms > ?)"


@dataclass(frozen=True)
class Note:
    key: str
    value: str
    updated_ms: int
    expires_ms: int | None


@contextmanager
def writer(db):
    db.execute("BEGIN IMMEDIATE")
    with db:
        yield


def expires_at(policy, current, now, *, authenticated):
    if policy is OMITTED:
        return current.expires_ms if current else None
    if not authenticated:
        raise PermissionError("retention requires an authenticated scope")
    if policy == {"mode": "until_deleted"}:
        return None
    if isinstance(policy, dict) and policy.keys() == {"mode", "expires_ms"} and policy["mode"] == "until":
        deadline = policy["expires_ms"]
        if type(deadline) is int and now < deadline <= now + YEAR_MS:
            return deadline
    raise ValueError("invalid retention")


def recall(db, profile, key, now):
    row = db.execute(
        f"SELECT key,value,updated_ms,expires_ms FROM profile_memory WHERE profile=? AND key=? AND {LIVE}",
        (profile, key, now),
    ).fetchone()
    return Note(*row) if row is not None else None


def remember(db, profile, key, value, now, retention=OMITTED, *, authenticated=True):
    with writer(db):
        db.execute("DELETE FROM profile_memory WHERE profile=? AND expires_ms<=?", (profile, now))
        current = recall(db, profile, key, now)
        deadline = expires_at(retention, current, now, authenticated=authenticated)
        count = db.execute("SELECT COUNT(*) FROM profile_memory WHERE profile=?", (profile,)).fetchone()[0]
        if current is None and count >= CAPACITY:
            raise ValueError("profile capacity")
        db.execute(
            """INSERT INTO profile_memory(profile,key,value,updated_ms,expires_ms) VALUES(?,?,?,?,?)
               ON CONFLICT(profile,key) DO UPDATE SET value=excluded.value,
                 updated_ms=excluded.updated_ms,expires_ms=excluded.expires_ms""",
            (profile, key, value, now, deadline),
        )


def forget(db, profile, key, now):
    with writer(db):
        return db.execute(
            f"DELETE FROM profile_memory WHERE profile=? AND key=? AND {LIVE}", (profile, key, now)
        ).rowcount


def prune(db, now):
    with writer(db):
        return db.execute(
            """DELETE FROM profile_memory WHERE (profile,key) IN (
                 SELECT profile,key FROM profile_memory WHERE expires_ms<=?
                 ORDER BY expires_ms,profile,key LIMIT ?)""",
            (now, BATCH),
        ).rowcount


def until(deadline):
    return {"mode": "until", "expires_ms": deadline}


def deterministic_receipt(snapshot):
    if snapshot is None:
        return {"recalled": None}
    if snapshot.expires_ms is None:
        return {"recalled": {"key": snapshot.key, "value": snapshot.value, "updated_ms": snapshot.updated_ms}}
    source = asdict(snapshot)
    del source["value"]
    return {"recalled": None, "recalled_source": source}


class MemoryRetentionContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory(prefix="reddington-memory-contract-")
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "ledger.sqlite"
        self.db = sqlite3.connect(self.path, isolation_level=None, timeout=0)
        self.addCleanup(self.db.close)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.executescript(LEGACY)

    def migrate(self):
        self.db.executescript(MIGRATION)

    def test_migration_preserves_legacy_note_and_historical_receipt_on_reopen(self):
        old_reply = json.dumps({"recalled": {"key": "note", "value": "legacy", "updated_ms": 20}})
        self.db.execute("INSERT INTO profile_memory VALUES('alpha','note','legacy',20)")
        self.db.execute("INSERT INTO agent_turns VALUES(1,?)", (old_reply,))
        self.migrate()
        with closing(sqlite3.connect(self.path)) as second:
            self.assertEqual(second.execute("PRAGMA user_version").fetchone()[0], 10)
            self.assertEqual(recall(second, "alpha", "note", 1_000_000), Note("note", "legacy", 20, None))
            self.assertEqual(second.execute("SELECT reply FROM agent_turns WHERE id=1").fetchone()[0], old_reply)

    def test_absolute_limit_and_retry_preserve_expiry_then_stop_recall(self):
        self.migrate()
        remember(self.db, "alpha", "note", "first", 10, until(30))
        remember(self.db, "alpha", "note", "revised", 20)
        remember(self.db, "alpha", "note", "revised", 25, until(30))
        self.assertEqual(recall(self.db, "alpha", "note", 29), Note("note", "revised", 25, 30))
        self.assertIsNone(recall(self.db, "alpha", "note", 30))
        with self.assertRaisesRegex(ValueError, "invalid retention"):
            remember(self.db, "alpha", "note", "late retry", 30, until(30))
        self.assertIsNone(recall(self.db, "alpha", "note", 31))

    def test_validation_authentication_and_explicit_removal_of_expiry(self):
        self.migrate()
        for policy in (None, until(True), until(100), until(101 + YEAR_MS),
                       {"mode": "until_deleted", "expires_ms": 200}):
            with self.subTest(policy=policy):
                with self.assertRaisesRegex(ValueError, "invalid retention"):
                    remember(self.db, "alpha", "note", "text", 100, policy)
        with self.assertRaises(PermissionError):
            remember(self.db, "alpha", "note", "text", 100, until(200), authenticated=False)
        remember(self.db, "alpha", "note", "allowed", 100, until(100 + YEAR_MS))
        with self.assertRaises(sqlite3.IntegrityError):
            self.db.execute("UPDATE profile_memory SET expires_ms=updated_ms WHERE profile='alpha'")
        remember(self.db, "alpha", "note", "keep", 110, {"mode": "until_deleted"})
        self.assertEqual(recall(self.db, "alpha", "note", 110 + YEAR_MS), Note("note", "keep", 110, None))

    def test_owner_delete_and_expiry_do_not_delete_neighbor_value(self):
        self.migrate()
        remember(self.db, "alpha", "same", "first", 100, until(200))
        remember(self.db, "beta", "same", "second", 100)
        self.assertEqual(forget(self.db, "alpha", "same", 199), 1)
        self.assertEqual(forget(self.db, "alpha", "same", 199), 0)
        remember(self.db, "alpha", "same", "again", 199, until(220))
        self.assertEqual(forget(self.db, "alpha", "same", 220), 0)
        self.assertEqual(prune(self.db, 220), 1)
        self.assertIsNone(recall(self.db, "alpha", "same", 220))
        self.assertEqual(recall(self.db, "beta", "same", 220), Note("same", "second", 100, None))

    def test_two_writers_serialize_and_purge_observes_committed_renewal(self):
        self.migrate()
        remember(self.db, "alpha", "note", "old", 100, until(200))
        with closing(sqlite3.connect(self.path, isolation_level=None, timeout=0)) as sweeper:
            with writer(self.db):
                self.db.execute("UPDATE profile_memory SET updated_ms=199,expires_ms=250 WHERE profile='alpha'")
                with self.assertRaises(sqlite3.OperationalError) as blocked:
                    prune(sweeper, 200)
                self.assertEqual(blocked.exception.sqlite_errorcode, sqlite3.SQLITE_BUSY)
            self.assertEqual(prune(sweeper, 200), 0)
            self.assertEqual(recall(sweeper, "alpha", "note", 200), Note("note", "old", 199, 250))
            self.assertEqual(prune(sweeper, 250), 1)

    def test_admitted_snapshot_survives_expiry_without_copying_timed_note_into_receipt(self):
        self.migrate()
        remember(self.db, "alpha", "note", "snapshot-only sentinel", 100, until(200))
        with writer(self.db):
            snapshot = recall(self.db, "alpha", "note", 199)
        self.assertEqual(prune(self.db, 200), 1)
        self.assertIsNone(recall(self.db, "alpha", "note", 200))
        self.assertEqual(snapshot.value, "snapshot-only sentinel")
        receipt = json.dumps(deterministic_receipt(snapshot))
        self.db.execute("INSERT INTO agent_turns VALUES(1,?)", (receipt,))
        with closing(sqlite3.connect(self.path)) as next_login:
            history = next_login.execute("SELECT reply FROM agent_turns WHERE id=1").fetchone()[0]
        self.assertEqual(history, receipt)
        self.assertNotIn(snapshot.value, history)
        self.assertEqual(json.loads(history), {"recalled": None, "recalled_source": {
            "key": "note", "updated_ms": 100, "expires_ms": 200,
        }})

    def test_write_reclaims_expired_profile_quota_atomically(self):
        self.migrate()
        for number in range(CAPACITY):
            remember(self.db, "alpha", str(number), "note", 10, until(30) if number == 0 else OMITTED)
        with self.assertRaisesRegex(ValueError, "profile capacity"):
            remember(self.db, "alpha", "new", "note", 29)
        remember(self.db, "beta", "new", "neighbor note", 29)
        remember(self.db, "alpha", "new", "available at expiry", 30)
        self.assertIsNone(recall(self.db, "alpha", "0", 30))
        self.assertEqual(recall(self.db, "alpha", "new", 30).value, "available at expiry")
        self.assertEqual(recall(self.db, "beta", "new", 30).value, "neighbor note")

    def test_bounded_prune_preserves_order_and_cannot_expose_expired_rows(self):
        self.migrate()
        entries = [(f"profile-{profile}", f"note-{number:02d}", "expired", 10, 30)
                   for profile in range(5) for number in range(CAPACITY)]
        self.db.executemany("INSERT INTO profile_memory VALUES(?,?,?,?,?)", entries)
        self.assertEqual(prune(self.db, 29), 0)
        self.assertEqual(prune(self.db, 30), BATCH)
        self.assertEqual(self.db.execute("SELECT DISTINCT profile FROM profile_memory").fetchall(), [("profile-4",)])
        self.assertIsNone(recall(self.db, "profile-4", "note-00", 30))
        self.assertEqual(prune(self.db, 30), len(entries) - BATCH)
        self.assertEqual(prune(self.db, 30), 0)


if __name__ == "__main__":
    unittest.main()
