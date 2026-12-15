"""Executable SQLite reference for manual, profile-scoped persistent goals."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import dataclass
from pathlib import Path
import re
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer


SCHEMA = """
PRAGMA foreign_keys=ON;
CREATE TABLE goal (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    goal_key TEXT NOT NULL,
    title TEXT NOT NULL,
    criteria TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('draft','active','paused','completed','cancelled')),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision>=1),
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL CHECK(updated_ms>=created_ms),
    UNIQUE(profile,goal_key)
);
CREATE TABLE goal_event (
    goal_id INTEGER NOT NULL REFERENCES goal(id),
    revision INTEGER NOT NULL CHECK(revision>=1),
    command TEXT NOT NULL CHECK(command IN ('create','revise','activate','pause','complete','cancel')),
    state TEXT NOT NULL CHECK(state IN ('draft','active','paused','completed','cancelled')),
    recorded_ms INTEGER NOT NULL,
    actor_ref TEXT NOT NULL,
    PRIMARY KEY(goal_id,revision)
);
"""

TRANSITIONS = {
    "revise": {"draft": "draft", "paused": "paused"},
    "activate": {"draft": "active", "paused": "active"},
    "pause": {"active": "paused"},
    "complete": {"active": "completed"},
    "cancel": {"draft": "cancelled", "paused": "cancelled", "active": "cancelled"},
}
COMMAND_FIELDS = {
    "revise": {"title", "criteria"},
    "activate": set(),
    "pause": set(),
    "complete": {"confirmed"},
    "cancel": set(),
}
MAX_REVISION = (1 << 53) - 1  # Exact transport through browser JSON.


@dataclass(frozen=True)
class Login:
    profile: str
    role: str
    actor_ref: str
    generation: int


ALPHA = Login("alpha", "profile", "fixture-a", 1)
ALPHA_RENEWED = Login("alpha", "profile", "fixture-a", 2)
COLLEAGUE = Login("alpha", "profile", "fixture-colleague", 1)
BETA = Login("beta", "profile", "fixture-b", 1)
OPERATOR = Login("", "operator", "fixture-operator", 1)


def connect(path):
    db = sqlite3.connect(path)
    db.row_factory = sqlite3.Row
    db.execute("PRAGMA foreign_keys=ON")
    return db


def check_scope(profile, key, login, live):
    if login not in live:
        raise PermissionError("unauthenticated")
    if login.role != "profile" or login.profile != profile:
        raise PermissionError("forbidden")
    if not isinstance(key, str) or not re.fullmatch(r"[A-Za-z0-9_-]{1,64}", key):
        raise ValueError("invalid_key")


def bounded_text(value, limit, *, multiline=False):
    if not isinstance(value, str) or not value.strip(" \t\n\r"):
        raise ValueError("invalid_text")
    try:
        size = len(value.encode("utf-8"))
    except UnicodeEncodeError as error:
        raise ValueError("invalid_text") from error
    allowed = {"\t", "\n"} if multiline else set()
    if size > limit or any((ord(c) < 32 or 127 <= ord(c) <= 159) and c not in allowed for c in value):
        raise ValueError("invalid_text")
    return value


def definition(title, criteria):
    return bounded_text(title, 160), bounded_text(criteria, 2048, multiline=True)


def find_goal(db, profile, key):
    row = db.execute("SELECT * FROM goal WHERE profile=? AND goal_key=?", (profile, key)).fetchone()
    if row is None:
        raise ValueError("not_found")
    return row


def record_event(db, row, command, actor_ref):
    db.execute("INSERT INTO goal_event VALUES(?,?,?,?,?,?)",
               (row["id"], row["revision"], command, row["state"], row["updated_ms"], actor_ref))


def create(db, profile, key, login, live, now, title, criteria):
    with writer(db):
        check_scope(profile, key, login, live)
        title, criteria = definition(title, criteria)
        inserted = db.execute("""
            INSERT INTO goal(profile,goal_key,title,criteria,state,revision,created_ms,updated_ms)
            VALUES(?,?,?,?,'draft',1,?,?) ON CONFLICT(profile,goal_key) DO NOTHING
        """, (profile, key, title, criteria, now, now))
        if inserted.rowcount != 1:
            raise ValueError("key_conflict")
        goal = find_goal(db, profile, key)
        record_event(db, goal, "create", login.actor_ref)
        return dict(goal)


def change(db, profile, key, login, live, now, command, revision, **fields):
    with writer(db):
        check_scope(profile, key, login, live)
        if (not isinstance(command, str) or command not in COMMAND_FIELDS
                or fields.keys() != COMMAND_FIELDS[command]
                or type(revision) is not int or not 1 <= revision <= MAX_REVISION):
            raise ValueError("invalid_command")
        goal = find_goal(db, profile, key)
        if goal["revision"] != revision:
            raise ValueError("revision_conflict")
        if revision == MAX_REVISION:
            raise ValueError("revision_exhausted")
        state = TRANSITIONS[command].get(goal["state"])
        if state is None:
            raise ValueError("invalid_transition")
        if command == "complete" and fields["confirmed"] is not True:
            raise ValueError("confirmation_required")
        title, criteria = goal["title"], goal["criteria"]
        if command == "revise":
            title, criteria = definition(fields["title"], fields["criteria"])
        update = db.execute("""
            UPDATE goal SET state=?,revision=revision+1,title=?,criteria=?,updated_ms=max(?,updated_ms)
            WHERE id=? AND revision=?
        """, (state, title, criteria, now, goal["id"], revision))
        if update.rowcount != 1:
            raise ValueError("revision_conflict")
        updated = find_goal(db, profile, key)
        record_event(db, updated, command, login.actor_ref)
        return dict(updated)


def snapshot(db, profile, key, login, live):
    db.execute("BEGIN")
    with db:
        check_scope(profile, key, login, live)
        goal = find_goal(db, profile, key)
        events = db.execute("""
            SELECT revision,command,state,recorded_ms FROM goal_event WHERE goal_id=? ORDER BY revision
        """, (goal["id"],)).fetchall()
        return dict(goal), [dict(event) for event in events]


class ProfileGoalsContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "goals.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        self.live = {ALPHA, COLLEAGUE, BETA, OPERATOR}

    def create_goal(self, *, login=ALPHA, profile="alpha", key="goal", title="Revisar orçamento",
                    criteria="Conferir três totais.\nRegistrar a decisão."):
        return create(self.db, profile, key, login, self.live, 10, title, criteria)

    def command(self, command, revision, now=20, **fields):
        return change(self.db, "alpha", "goal", ALPHA, self.live, now, command, revision, **fields)

    def read(self, login=ALPHA):
        return snapshot(self.db, "alpha", "goal", login, self.live)

    def test_lifecycle_freezes_the_definition_until_paused_and_completion_is_explicit(self):
        self.assertEqual(self.create_goal()["revision"], 1)
        self.assertEqual(self.command("activate", 1)["state"], "active")
        with self.assertRaisesRegex(ValueError, "invalid_transition"):
            self.command("revise", 2, title="Changed", criteria="Changed")
        with self.assertRaisesRegex(ValueError, "confirmation_required"):
            self.command("complete", 2, confirmed=1)
        self.assertEqual(self.command("pause", 2)["state"], "paused")
        updated = self.command("revise", 3, title="Plano", criteria="Revisão final")
        self.assertEqual((updated["revision"], updated["title"], updated["state"]), (4, "Plano", "paused"))
        self.assertEqual(self.command("activate", 4)["state"], "active")
        self.assertEqual(self.command("complete", 5, confirmed=True)["state"], "completed")
        for action, fields in (("activate", {}), ("revise", {"title":"a", "criteria":"b"}), ("cancel", {})):
            with self.subTest(action=action), self.assertRaisesRegex(ValueError, "invalid_transition"):
                self.command(action, 6, **fields)
        self.assertEqual([event["command"] for event in self.read()[1]],
                         ["create", "activate", "pause", "revise", "activate", "complete"])

    def test_cancel_is_terminal_and_duplicate_create_cannot_replace_it(self):
        self.create_goal()
        self.assertEqual(self.command("cancel", 1)["state"], "cancelled")
        with self.assertRaisesRegex(ValueError, "key_conflict"):
            self.create_goal(title="Outro")
        with self.assertRaisesRegex(ValueError, "revision_conflict"):
            self.command("cancel", 1)
        with self.assertRaisesRegex(ValueError, "invalid_transition"):
            self.command("activate", 2)
        goal, events = self.read()
        self.assertEqual((goal["title"], goal["revision"], len(events)), ("Revisar orçamento", 2, 2))

    def test_scope_reuses_the_profile_across_login_but_denies_operator_and_foreign_profile(self):
        first = self.create_goal()
        self.assertEqual(self.read(COLLEAGUE)[0]["id"], first["id"])
        second = self.create_goal(profile="beta", login=BETA)
        self.assertNotEqual(second["id"], first["id"])
        for login in (OPERATOR, BETA):
            with self.subTest(login=login), self.assertRaisesRegex(PermissionError, "forbidden"):
                self.read(login)
        self.live.remove(ALPHA)
        self.live.add(ALPHA_RENEWED)
        with self.assertRaisesRegex(PermissionError, "unauthenticated"):
            self.command("activate", 1)
        resumed = change(self.db, "alpha", "goal", ALPHA_RENEWED, self.live, 20, "activate", 1)
        self.assertEqual((resumed["id"], resumed["revision"]), (first["id"], 2))
        with self.assertRaisesRegex(ValueError, "not_found"):
            snapshot(self.db, "alpha", "unknown", ALPHA_RENEWED, self.live)

    def test_current_revision_has_one_winner_over_two_sqlite_connections(self):
        self.create_goal()
        start = Barrier(2, timeout=5)

        def attempt(command, login):
            with closing(connect(self.path)) as db:
                start.wait()
                try:
                    goal = change(db, "alpha", "goal", login, self.live, 20, command, 1)
                    return goal["state"]
                except ValueError as error:
                    return str(error)

        with ThreadPoolExecutor(max_workers=2) as pool:
            first = pool.submit(attempt, "activate", ALPHA)
            second = pool.submit(attempt, "cancel", COLLEAGUE)
            outcomes = [first.result(timeout=10), second.result(timeout=10)]
        self.assertIn("revision_conflict", outcomes)
        goal, events = self.read()
        self.assertIn(goal["state"], {"active", "cancelled"})
        self.assertEqual((goal["revision"], [item["revision"] for item in events]), (2, [1, 2]))

    def test_failed_audit_rolls_back_the_change_and_restart_exposes_only_committed_state(self):
        self.create_goal()
        self.command("activate", 1)
        self.db.execute("""
            CREATE TRIGGER fail_audit BEFORE INSERT ON goal_event WHEN NEW.command='pause'
            BEGIN SELECT RAISE(ABORT, 'audit_failure'); END
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "audit_failure"):
            self.command("pause", 2)
        self.db.close()
        with closing(connect(self.path)) as reopened:
            goal, events = snapshot(reopened, "alpha", "goal", ALPHA_RENEWED, {ALPHA_RENEWED})
        self.assertEqual((goal["state"], goal["revision"], len(events)), ("active", 2, 2))
        self.assertEqual([event["command"] for event in events], ["create", "activate"])

    def test_events_contain_only_fixed_metadata_and_time_never_regresses(self):
        self.create_goal(title="private-title", criteria="private-criteria")
        self.command("activate", 1, now=8)
        goal, events = self.read()
        self.assertEqual(goal["updated_ms"], 10)
        self.assertEqual([event["recorded_ms"] for event in events], [10, 10])
        self.assertEqual(set(events[0]), {"revision", "command", "state", "recorded_ms"})
        rows = self.db.execute("SELECT * FROM goal_event").fetchall()
        self.assertTrue(all(row["actor_ref"] == ALPHA.actor_ref for row in rows))
        self.assertNotIn("private-", repr([dict(row) for row in rows]))

    def test_rejects_unbounded_text_and_unrecognized_or_untyped_commands(self):
        for changes in ({"title": "é" * 81}, {"criteria": "é" * 1025}, {"title": "x\n"},
                        {"criteria": "\t"}, {"criteria": "x\0y"}, {"criteria": "\ud800"}):
            with self.subTest(changes=changes), self.assertRaisesRegex(ValueError, "invalid_text"):
                self.create_goal(**changes)
        with self.assertRaisesRegex(ValueError, "invalid_key"):
            self.create_goal(key="a/b")
        self.assertEqual(self.create_goal(title="é" * 80, criteria="é" * 1024)["revision"], 1)
        for command, revision, fields in (({}, 1, {}), ("execute", 1, {}), ("activate", True, {}),
                                           ("activate", 1, {"tool": "math.sum"}), ("complete", 1, {})):
            with self.subTest(command=command, fields=fields), self.assertRaisesRegex(ValueError, "invalid_command"):
                self.command(command, revision, **fields)
        self.assertEqual(len(self.read()[1]), 1)
