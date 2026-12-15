"""Executable SQLite reference for the proposed one-level delegation contract."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer


SCHEMA = """
PRAGMA foreign_keys=ON;
CREATE TABLE parent (
    id INTEGER PRIMARY KEY, profile TEXT, actor TEXT, login TEXT, session TEXT, state TEXT
);
CREATE TABLE job (
    id INTEGER PRIMARY KEY, parent INTEGER NOT NULL REFERENCES parent(id),
    request_key TEXT, fingerprint TEXT, tool TEXT, manifest TEXT,
    created INTEGER, deadline INTEGER, ready INTEGER, state TEXT DEFAULT 'queued',
    epoch INTEGER DEFAULT 0, lease_until INTEGER, reason TEXT,
    UNIQUE(parent,request_key)
);
CREATE TABLE payload (
    job INTEGER PRIMARY KEY REFERENCES job(id) ON DELETE CASCADE,
    argument TEXT, result TEXT, expires INTEGER
);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY, job INTEGER REFERENCES job(id), event TEXT, at INTEGER
);
"""
CATALOG = {
    tool: hashlib.sha256(f"reference-core-v1:{tool}".encode()).hexdigest()
    for tool in ("math.sum", "text.uppercase")
}
LEASE_MS = 5000
DEADLINE_MS = 30000
BACKOFF_MS = 250
RESULT_MS = 300000
SIGNED = range(-(2 ** 63), 2 ** 63)
ACTIVE = ("queued", "running")


@dataclass(frozen=True)
class Login:
    profile: str
    actor: str
    scope: str


@dataclass(frozen=True)
class Lease:
    task: int
    epoch: int
    tool: str
    argument: object


ALPHA = Login("alpha", "alice", "login-a")
BETA = Login("beta", "bia", "login-b")
SAME_PROFILE = Login("alpha", "ana", "login-c")


def connect(path):
    connection = sqlite3.connect(path)
    connection.row_factory = sqlite3.Row
    connection.execute("PRAGMA foreign_keys=ON")
    return connection


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)


def request(tool="math.sum", argument=(1, 2), key="one"):
    return {"request_key": key, "tool": tool, "manifest_sha256": CATALOG[tool],
            "argument": list(argument) if isinstance(argument, tuple) else argument, "approved": True}


def validate(value):
    if (not isinstance(value, dict)
            or value.keys() != {"request_key", "tool", "manifest_sha256", "argument", "approved"}
            or value["approved"] is not True
            or not isinstance(value["request_key"], str)
            or not re.fullmatch(r"[a-zA-Z0-9_-]{1,64}", value["request_key"])):
        raise ValueError("invalid_envelope")
    tool, argument = value["tool"], value["argument"]
    fingerprint = value["manifest_sha256"]
    if (not isinstance(tool, str) or tool not in CATALOG
            or not isinstance(fingerprint, str) or not re.fullmatch(r"[a-f0-9]{64}", fingerprint)):
        raise ValueError("tool_unavailable")
    if tool == "math.sum":
        if not isinstance(argument, list) or len(argument) > 128 or any(
            type(item) is not int or item not in SIGNED for item in argument
        ):
            raise ValueError("invalid_argument")
    elif not isinstance(argument, str) or len(argument.encode()) > 2048:
        raise ValueError("invalid_argument")
    return hashlib.sha256(b"reddington:delegation:reference-v1\n" + canonical(value).encode()).hexdigest()


def audit(db, task, event, now):
    db.execute("INSERT INTO audit(job,event,at) VALUES(?,?,?)", (task, event, now))


def end(db, task, state, reason, now, result=None):
    db.execute("UPDATE job SET state=?,reason=?,lease_until=NULL WHERE id=?", (state, reason, task))
    db.execute("DELETE FROM payload WHERE job=?", (task,))
    if result is not None:
        db.execute("INSERT INTO payload(job,result,expires) VALUES(?,?,?)", (task, result, now + RESULT_MS))
    audit(db, task, state if reason is None else reason, now)


def jobs(db):
    return db.execute("""
        SELECT j.*,p.profile,p.actor,p.login FROM job j JOIN parent p ON p.id=j.parent
        WHERE j.state IN ('queued','running') ORDER BY j.created,j.id
    """).fetchall()


def retry_or_end(db, job, now):
    if job["epoch"] >= 2:
        end(db, job["id"], "interrupted", "attempts_exhausted", now)
    elif now + BACKOFF_MS >= job["deadline"]:
        end(db, job["id"], "failed", "deadline", now)
    else:
        db.execute("UPDATE job SET state='queued',ready=?,lease_until=NULL WHERE id=?",
                   (now + BACKOFF_MS, job["id"]))
        audit(db, job["id"], "retry_wait", now)


def recover(db, now, live, catalog, *, restarted=False):
    for job in jobs(db):
        owner = Login(job["profile"], job["actor"], job["login"])
        if restarted:
            end(db, job["id"], "interrupted", "server_restarted", now)
        elif owner not in live:
            end(db, job["id"], "cancelled", "session_ended", now)
        elif job["deadline"] <= now:
            end(db, job["id"], "failed", "deadline", now)
        elif catalog.get(job["tool"]) != job["manifest"]:
            end(db, job["id"], "failed", "catalog_changed", now)
        elif job["state"] == "running" and job["lease_until"] <= now:
            retry_or_end(db, job, now)
    db.execute("DELETE FROM payload WHERE expires<=?", (now,))
    db.execute("""DELETE FROM payload WHERE result IS NOT NULL AND job IN (
                     SELECT j.id FROM job j JOIN parent p ON p.id=j.parent WHERE p.login NOT IN
                     (SELECT value FROM json_each(?))
                 )""", (canonical(sorted(login.scope for login in live)),))


def parent_access(db, parent, session, caller, live):
    if caller not in live:
        raise PermissionError("unauthenticated")
    row = db.execute("SELECT * FROM parent WHERE id=?", (parent,)).fetchone()
    if (row is None or
            (row["profile"], row["actor"], row["login"], row["session"])
            != (caller.profile, caller.actor, caller.scope, session)):
        raise PermissionError("not_found")
    return row


def admit(db, parent, session, caller, value, now, live, catalog=CATALOG):
    with writer(db):
        authority = parent_access(db, parent, session, caller, live)
        if authority["state"] != "succeeded":
            raise PermissionError("parent_not_confirmed")
        fingerprint = validate(value)
        old = db.execute("SELECT id,fingerprint FROM job WHERE parent=? AND request_key=?",
                         (parent, value["request_key"])).fetchone()
        if old:
            if old["fingerprint"] != fingerprint:
                raise ValueError("conflict")
            recover(db, now, live, catalog)
            return old["id"], True
        if catalog.get(value["tool"]) != value["manifest_sha256"]:
            raise ValueError("tool_unavailable")
        recover(db, now, live, catalog)
        active = jobs(db)
        total = db.execute("SELECT count(*) FROM job WHERE parent=?", (parent,)).fetchone()[0]
        if len(active) >= 4 or any(row["profile"] == caller.profile for row in active) or total >= 2:
            raise ValueError("capacity")
        task = db.execute("""INSERT INTO job(parent,request_key,fingerprint,tool,manifest,created,deadline,ready)
                             VALUES(?,?,?,?,?,?,?,?)""",
                          (parent, value["request_key"], fingerprint, value["tool"],
                           value["manifest_sha256"], now, now + DEADLINE_MS, now)).lastrowid
        db.execute("INSERT INTO payload(job,argument) VALUES(?,?)", (task, canonical(value["argument"])))
        audit(db, task, "queued", now)
        return task, False


def claim(db, now, live, catalog=CATALOG):
    with writer(db):
        recover(db, now, live, catalog)
        active = jobs(db)
        if any(job["state"] == "running" for job in active):
            return None
        selected = next((job for job in active if job["ready"] <= now), None)
        if selected is None:
            return None
        task, epoch = selected["id"], selected["epoch"] + 1
        encoded = db.execute("SELECT argument FROM payload WHERE job=?", (task,)).fetchone()
        try:
            argument = json.loads(encoded[0]) if encoded is not None and encoded[0] is not None else None
            approved = {"request_key": selected["request_key"], "tool": selected["tool"],
                        "manifest_sha256": selected["manifest"], "argument": argument, "approved": True}
            digest = validate(approved)
        except ValueError:
            digest = None
        if digest != selected["fingerprint"]:
            end(db, task, "failed", "argument_changed", now)
            return None
        db.execute("UPDATE job SET state='running',epoch=?,lease_until=? WHERE id=?",
                   (epoch, min(now + LEASE_MS, selected["deadline"]), task))
        audit(db, task, "running", now)
        return Lease(task, epoch, selected["tool"], argument)


def finish(db, lease, value, now, live, catalog=CATALOG):
    with writer(db):
        recover(db, now, live, catalog)
        job = db.execute("SELECT * FROM job WHERE id=?", (lease.task,)).fetchone()
        if job["state"] != "running" or job["epoch"] != lease.epoch or job["tool"] != lease.tool:
            return False
        if job["tool"] == "math.sum":
            valid = type(value) is int and value in SIGNED
        else:
            valid = isinstance(value, str)
        if not valid or len(canonical(value).encode()) > 8192:
            end(db, job["id"], "failed", "invalid_output", now)
            return False
        end(db, job["id"], "succeeded", None, now, canonical(value))
        return True


def fail_transient(db, lease, now, live):
    with writer(db):
        recover(db, now, live, CATALOG)
        job = db.execute("SELECT * FROM job WHERE id=?", (lease.task,)).fetchone()
        if job["state"] != "running" or job["epoch"] != lease.epoch or job["tool"] != lease.tool:
            return False
        retry_or_end(db, job, now)
        return True


def cancel(db, task, parent, session, caller, now, live):
    with writer(db):
        parent_access(db, parent, session, caller, live)
        job = db.execute("SELECT state FROM job WHERE id=? AND parent=?", (task, parent)).fetchone()
        if job is None:
            raise PermissionError("not_found")
        if job["state"] in ACTIVE:
            end(db, task, "cancelled", "user_cancelled", now)
            return "cancelled"
        return job["state"]


def receipt(db, task, parent, session, caller, now, live):
    parent_access(db, parent, session, caller, live)
    row = db.execute("""SELECT j.id,j.state,j.reason,p.result FROM job j
                        LEFT JOIN payload p ON p.job=j.id AND p.expires>?
                        WHERE j.id=? AND j.parent=?""", (now, task, parent)).fetchone()
    if row is None:
        raise PermissionError("not_found")
    output = dict(row)
    if output["result"] is not None:
        output["result"] = json.loads(output["result"])
    return output


def managed_backup(db, copy, now):
    db.backup(copy)
    with writer(copy):
        recover(copy, now, set(), CATALOG, restarted=True)
        copy.execute("DELETE FROM payload")
    copy.execute("VACUUM")


class DelegationContract(unittest.TestCase):
    def setUp(self):
        directory = self.enterContext(TemporaryDirectory())
        self.path = Path(directory) / "reference.sqlite"
        self.db = self.enterContext(closing(connect(self.path)))
        self.db.executescript(SCHEMA)
        self.live = {ALPHA, BETA, SAME_PROFILE}
        self.parent(1, ALPHA)
        self.parent(2, BETA)

    def parent(self, ident, login, state="succeeded"):
        with self.db:
            self.db.execute("INSERT INTO parent VALUES(?,?,?,?,?,?)",
                            (ident, login.profile, login.actor, login.scope, "s1", state))

    def submit(self, value=None, now=1000):
        return admit(self.db, 1, "s1", ALPHA, request() if value is None else value, now, self.live)[0]

    def test_requires_the_originating_login_and_a_confirmed_parent(self):
        ident = self.submit()
        for outsider in (BETA, SAME_PROFILE, Login("alpha", "alice", "new-login")):
            with self.subTest(outsider=outsider), self.assertRaisesRegex(PermissionError, "not_found"):
                receipt(self.db, ident, 1, "s1", outsider, 1000, self.live | {outsider})
        with self.assertRaisesRegex(PermissionError, "not_found"):
            cancel(self.db, ident, 1, "s1", SAME_PROFILE, 1000, self.live)
        with self.assertRaisesRegex(PermissionError, "not_found"):
            admit(self.db, 1, "s1", BETA, request(), 1000, self.live)
        with self.assertRaisesRegex(PermissionError, "not_found"):
            admit(self.db, 1, "different", ALPHA, request(), 1000, self.live)
        self.parent(3, ALPHA, "running")
        with self.assertRaisesRegex(PermissionError, "parent_not_confirmed"):
            admit(self.db, 3, "s1", ALPHA, request(), 1000, self.live)

    def test_requires_an_exact_approved_pure_tool_and_keeps_repeats_idempotent(self):
        value = request()
        ident = self.submit(value)
        self.assertEqual(admit(self.db, 1, "s1", ALPHA, value, 1001, self.live), (ident, True))
        with self.assertRaisesRegex(ValueError, "conflict"):
            self.submit(value | {"argument": [8]}, 1001)
        for invalid in (value | {"approved": False}, value | {"memory": "private"},
                        value | {"tool": "shell"}, value | {"manifest_sha256": "other"},
                        value | {"argument": [True]}, value | {"argument": [2 ** 63]},
                        request("text.uppercase", "é" * 1025, "too-large")):
            with self.subTest(invalid=invalid.keys()), self.assertRaises(ValueError):
                self.submit(invalid)
        self.assertEqual(self.db.execute("SELECT count(*) FROM job").fetchone()[0], 1)

    def test_two_connections_cannot_share_a_claim_and_new_epoch_fences_completion(self):
        ident = self.submit()
        barrier = Barrier(2)

        def compete():
            with closing(connect(self.path)) as db:
                barrier.wait(timeout=3)
                return claim(db, 1000, self.live)

        with ThreadPoolExecutor(max_workers=2) as workers:
            first, second = [work.result(timeout=4) for work in [workers.submit(compete), workers.submit(compete)]]
        self.assertEqual(sum(item is not None for item in (first, second)), 1)
        original = first or second
        self.assertIsNone(claim(self.db, 6000, self.live))
        self.assertIsNone(claim(self.db, 6249, self.live))
        recovered = claim(self.db, 6250, self.live)
        self.assertEqual((recovered.task, recovered.epoch), (ident, 2))
        self.assertFalse(finish(self.db, original, 3, 6251, self.live))
        self.assertTrue(finish(self.db, recovered, 3, 6252, self.live))
        self.assertFalse(finish(self.db, recovered, 3, 6253, self.live))
        self.assertEqual(receipt(self.db, ident, 1, "s1", ALPHA, 6253, self.live)["result"], 3)
        self.assertIsNone(receipt(self.db, ident, 1, "s1", ALPHA, 6252 + RESULT_MS, self.live)["result"])

    def test_capacity_and_exhaustion_bound_recoverable_attempts(self):
        self.submit()
        with self.assertRaisesRegex(ValueError, "capacity"):
            self.submit(request(key="same-profile"), 1001)
        admit(self.db, 2, "s1", BETA, request(), 1001, self.live)
        for ident in range(3, 6):
            new = Login(f"profile-{ident}", f"actor-{ident}", f"login-{ident}")
            self.live.add(new)
            self.parent(ident, new)
            if ident < 5:
                admit(self.db, ident, "s1", new, request(), 1001, self.live)
            else:
                with self.assertRaisesRegex(ValueError, "capacity"):
                    admit(self.db, ident, "s1", new, request(), 1001, self.live)
        self.assertEqual(claim(self.db, 1002, self.live).task, 1)
        self.assertEqual(claim(self.db, 6002, self.live).task, 2)
        self.assertEqual(claim(self.db, 11002, self.live).task, 1)
        self.assertEqual(claim(self.db, 16002, self.live).task, 2)
        self.assertEqual(receipt(self.db, 1, 1, "s1", ALPHA, 16003, self.live)["reason"], "attempts_exhausted")

    def test_explicit_retry_does_not_extend_the_deadline_and_invalid_output_is_terminal(self):
        ident = self.submit(request("text.uppercase", "short text"))
        original = claim(self.db, 1001, self.live)
        self.assertTrue(fail_transient(self.db, original, 1002, self.live))
        self.assertIsNone(claim(self.db, 1251, self.live))
        retry = claim(self.db, 1252, self.live)
        self.assertEqual(retry.epoch, 2)
        self.assertFalse(fail_transient(self.db, original, 1253, self.live))
        self.assertEqual(self.db.execute("SELECT deadline FROM job WHERE id=?", (ident,)).fetchone()[0], 31000)
        self.assertFalse(finish(self.db, retry, "A" * 8193, 1254, self.live))
        self.assertIsNone(claim(self.db, 1255, self.live))
        final = receipt(self.db, ident, 1, "s1", ALPHA, 1255, self.live)
        self.assertEqual((final["state"], final["reason"], final["result"]), ("failed", "invalid_output", None))
        self.assertEqual(self.db.execute("SELECT count(*) FROM payload").fetchone()[0], 0)

    def test_parent_limit_persists_after_completion_and_replay_survives_catalog_change(self):
        first = self.submit()
        claimed = claim(self.db, 1001, self.live)
        self.assertTrue(finish(self.db, claimed, 3, 1002, self.live))
        self.assertEqual(admit(self.db, 1, "s1", ALPHA, request(), 1003, self.live, {}), (first, True))
        self.submit(request(key="second"), 1004)
        final = claim(self.db, 1005, self.live)
        self.assertTrue(finish(self.db, final, 3, 1006, self.live))
        with self.assertRaisesRegex(ValueError, "capacity"):
            self.submit(request(key="third"), 1007)

    def test_claim_rejects_changed_argument_without_reaching_the_worker(self):
        task = self.submit()
        with self.db:
            self.db.execute("UPDATE payload SET argument='[7,8]' WHERE job=?", (task,))
        self.assertIsNone(claim(self.db, 1001, self.live))
        final = receipt(self.db, task, 1, "s1", ALPHA, 1001, self.live)
        self.assertEqual((final["state"], final["reason"]), ("failed", "argument_changed"))
        self.assertEqual([row[0] for row in self.db.execute("SELECT event FROM audit ORDER BY seq")],
                         ["queued", "argument_changed"])

    def test_cancel_logout_deadline_and_catalog_change_refuse_late_output(self):
        events = (
            ("user_cancelled", lambda ident, now: cancel(self.db, ident, 1, "s1", ALPHA, now, self.live)),
            ("session_ended", lambda ident, now: self.live.remove(ALPHA)),
        )
        for index, (reason, stop) in enumerate(events):
            now = 1000 + 100 * index
            ident = self.submit(request(key=reason), now)
            future = claim(self.db, now, self.live)
            stop(ident, now + 1)
            self.assertFalse(finish(self.db, future, 3, now + 2, self.live))
            self.assertEqual(self.db.execute("SELECT reason FROM job WHERE id=?", (ident,)).fetchone()[0], reason)
        self.parent(3, BETA)
        for parent, when, catalog, reason in ((2, 2001, {}, "catalog_changed"),
                                               (3, 32000, CATALOG, "deadline")):
            task, _ = admit(self.db, parent, "s1", BETA, request(), 2000, self.live)
            held = claim(self.db, 2000 if when < 32000 else 31999, self.live)
            self.assertFalse(finish(self.db, held, 3, when, self.live, catalog))
            self.assertEqual(receipt(self.db, task, parent, "s1", BETA, when, self.live)["reason"], reason)

    def test_managed_backup_preserves_sanitized_receipts_and_discards_payloads(self):
        marker = "synthetic-secreto-da-nota"
        done = self.submit(request("text.uppercase", marker, "done"))
        finished = claim(self.db, 1001, self.live)
        self.assertTrue(finish(self.db, finished, marker.upper(), 1002, self.live))
        pending = self.submit(request("text.uppercase", marker, "pending"), 1003)
        self.assertIsNotNone(claim(self.db, 1004, self.live))
        copy = self.enterContext(closing(connect(":memory:")))
        managed_backup(self.db, copy, 1005)
        self.assertEqual(copy.execute("SELECT count(*) FROM payload").fetchone()[0], 0)
        self.assertEqual(self.db.execute("SELECT count(*) FROM payload").fetchone()[0], 2)
        self.assertNotIn(marker.encode(), copy.serialize())
        self.assertNotIn(marker.upper().encode(), copy.serialize())
        self.assertEqual(copy.execute("SELECT state,reason FROM job WHERE id=?", (pending,)).fetchone()[:],
                         ("interrupted", "server_restarted"))
        self.assertEqual(copy.execute("SELECT state FROM job WHERE id=?", (done,)).fetchone()[0], "succeeded")
        self.assertIsNone(claim(copy, 1006, set()))
        self.assertEqual(copy.execute("SELECT count(*) FROM audit").fetchone()[0], 6)


if __name__ == "__main__":
    unittest.main()
