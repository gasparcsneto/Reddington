"""SQLite reference for a manually managed, profile-local Kanban graph."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
import unittest

from test_memory_retention_contract import writer
from test_profile_goals_contract import (
    ALPHA, ALPHA_RENEWED, BETA, COLLEAGUE, OPERATOR, bounded_text, check_scope, connect,
)


MAX_REVISION = (1 << 53) - 1
MAX_CARDS = 256
MAX_EDGES = 1024
MAX_PREREQUISITES = 16

SCHEMA = """
CREATE TABLE board (
    id INTEGER PRIMARY KEY,
    profile TEXT NOT NULL,
    board_key TEXT NOT NULL,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    updated_ms INTEGER NOT NULL,
    UNIQUE(profile,board_key)
);
CREATE TABLE card (
    id INTEGER NOT NULL,
    board INTEGER NOT NULL REFERENCES board(id),
    card_key TEXT NOT NULL,
    title TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('todo','in_progress','done','cancelled')),
    PRIMARY KEY(board,id),
    UNIQUE(board,card_key)
);
CREATE TABLE dependency (
    board INTEGER NOT NULL,
    card INTEGER NOT NULL,
    requires INTEGER NOT NULL,
    CHECK(card<>requires),
    PRIMARY KEY(board,card,requires),
    FOREIGN KEY(board,card) REFERENCES card(board,id),
    FOREIGN KEY(board,requires) REFERENCES card(board,id)
);
CREATE TABLE board_event (
    board INTEGER NOT NULL REFERENCES board(id),
    revision INTEGER NOT NULL CHECK(typeof(revision)='integer' AND revision BETWEEN 1 AND 9007199254740991),
    command TEXT NOT NULL CHECK(command IN ('create_board','create_card','rename_card',
        'add_dependency','remove_dependency','start','pause','complete','cancel')),
    card INTEGER,
    related INTEGER,
    state TEXT CHECK(state IN ('todo','in_progress','done','cancelled')),
    recorded_ms INTEGER NOT NULL,
    actor_ref TEXT NOT NULL,
    PRIMARY KEY(board,revision),
    FOREIGN KEY(board,card) REFERENCES card(board,id),
    FOREIGN KEY(board,related) REFERENCES card(board,id)
);
"""

COMMAND_FIELDS = {
    "create_card": {"key", "title"},
    "rename_card": {"key", "title"},
    "add_dependency": {"key", "requires"},
    "remove_dependency": {"key", "requires"},
    "start": {"key"},
    "pause": {"key"},
    "complete": {"key", "confirmed"},
    "cancel": {"key", "confirmed"},
}
TRANSITIONS = {
    "start": {"todo": "in_progress"},
    "pause": {"in_progress": "todo"},
    "complete": {"in_progress": "done"},
    "cancel": {"todo": "cancelled", "in_progress": "cancelled"},
}


def find_board(db, profile, key):
    value = db.execute("SELECT * FROM board WHERE profile=? AND board_key=?", (profile, key)).fetchone()
    if value is None:
        raise ValueError("board_not_found")
    return value


def find_card(db, board, key):
    value = db.execute("SELECT * FROM card WHERE board=? AND card_key=?", (board, key)).fetchone()
    if value is None:
        raise ValueError("card_not_found")
    return value


def event(db, board, revision, command, card, related, state, now, login):
    db.execute("INSERT INTO board_event VALUES(?,?,?,?,?,?,?,?)",
               (board, revision, command, card, related, state, now, login.actor_ref))


def create_board(db, profile, key, login, live, title, now):
    with writer(db):
        check_scope(profile, key, login, live)
        bounded_text(title, 160)
        changed = db.execute("""
            INSERT INTO board(profile,board_key,title,revision,updated_ms) VALUES(?,?,?,1,?)
            ON CONFLICT(profile,board_key) DO NOTHING
        """, (profile, key, title, now))
        if changed.rowcount != 1:
            raise ValueError("board_key_conflict")
        event(db, changed.lastrowid, 1, "create_board", None, None, None, now, login)
        return 1


def create_card(db, board, key, title):
    bounded_text(title, 160)
    if db.execute("SELECT count(*) FROM card WHERE board=?", (board,)).fetchone()[0] >= MAX_CARDS:
        raise ValueError("board_capacity")
    changed = db.execute("""
        INSERT INTO card(id,board,card_key,title,state)
        SELECT COALESCE(MAX(id),0)+1,?,?,?,'todo' FROM card WHERE board=?
        ON CONFLICT(board,card_key) DO NOTHING
    """, (board, key, title, board))
    if changed.rowcount != 1:
        raise ValueError("card_key_conflict")
    return find_card(db, board, key)


def reaches(db, board, first, target):
    return db.execute("""
        WITH RECURSIVE ancestors(id) AS (
            SELECT ?
            UNION
            SELECT d.requires FROM dependency d JOIN ancestors a ON d.card=a.id WHERE d.board=?
        )
        SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?)
    """, (first, board, target)).fetchone()[0]


def change_dependency(db, board, card, prerequisite, command):
    if card["state"] != "todo":
        raise ValueError("dependencies_frozen")
    edge = board, card["id"], prerequisite["id"]
    if command == "remove_dependency":
        if db.execute("DELETE FROM dependency WHERE board=? AND card=? AND requires=?", edge).rowcount != 1:
            raise ValueError("dependency_not_found")
        return
    if prerequisite["state"] == "cancelled":
        raise ValueError("cancelled_prerequisite")
    if reaches(db, board, prerequisite["id"], card["id"]):
        raise ValueError("dependency_cycle")
    total, direct = db.execute("""
        SELECT count(*),count(CASE WHEN card=? THEN 1 END) FROM dependency WHERE board=?
    """, (card["id"], board)).fetchone()
    if total >= MAX_EDGES or direct >= MAX_PREREQUISITES:
        raise ValueError("dependency_capacity")
    if db.execute("INSERT INTO dependency VALUES(?,?,?) ON CONFLICT DO NOTHING", edge).rowcount != 1:
        raise ValueError("dependency_exists")


def blocked(db, board, card):
    return bool(db.execute("""
        SELECT EXISTS(
            SELECT 1 FROM dependency d JOIN card p ON p.board=d.board AND p.id=d.requires
            WHERE d.board=? AND d.card=? AND p.state<>'done'
        )
    """, (board, card)).fetchone()[0])


def mutate_card(db, profile, board, login, live, command, fields):
    key = fields["key"]
    check_scope(profile, key, login, live)
    if command == "create_card":
        card = create_card(db, board, key, fields["title"])
        return card["id"], None, card["state"]

    card = find_card(db, board, key)
    if command == "rename_card":
        if card["state"] != "todo":
            raise ValueError("definition_frozen")
        db.execute("UPDATE card SET title=? WHERE board=? AND id=?",
                   (bounded_text(fields["title"], 160), board, card["id"]))
        return card["id"], None, card["state"]
    if command in {"add_dependency", "remove_dependency"}:
        check_scope(profile, fields["requires"], login, live)
        prerequisite = find_card(db, board, fields["requires"])
        change_dependency(db, board, card, prerequisite, command)
        return card["id"], prerequisite["id"], card["state"]

    target = TRANSITIONS[command].get(card["state"])
    if target is None:
        raise ValueError("invalid_transition")
    if command in {"complete", "cancel"} and fields["confirmed"] is not True:
        raise ValueError("confirmation_required")
    if command == "start" and blocked(db, board, card["id"]):
        raise ValueError("prerequisites_incomplete")
    db.execute("UPDATE card SET state=? WHERE board=? AND id=?", (target, board, card["id"]))
    return card["id"], None, target


def change(db, profile, board_key, login, live, command, expected, now, **fields):
    with writer(db):
        check_scope(profile, board_key, login, live)
        if (not isinstance(command, str) or command not in COMMAND_FIELDS
                or COMMAND_FIELDS[command] != fields.keys()
                or type(expected) is not int or not 1 <= expected <= MAX_REVISION):
            raise ValueError("invalid_command")
        board = find_board(db, profile, board_key)
        if board["revision"] != expected:
            raise ValueError("revision_conflict")
        if expected == MAX_REVISION:
            raise ValueError("revision_exhausted")
        card, related, state = mutate_card(db, profile, board["id"], login, live, command, fields)
        recorded = max(now, board["updated_ms"])
        updated = db.execute("UPDATE board SET revision=revision+1,updated_ms=? WHERE id=? AND revision=?",
                             (recorded, board["id"], expected))
        if updated.rowcount != 1:
            raise ValueError("revision_conflict")
        event(db, board["id"], expected + 1, command, card, related, state, recorded, login)
        return expected + 1


def snapshot(db, profile, key, login, live):
    db.execute("BEGIN")
    with db:
        check_scope(profile, key, login, live)
        board = find_board(db, profile, key)
        cards = [dict(row) | {"blocked": row["state"] == "todo" and blocked(db, board["id"], row["id"])}
                 for row in db.execute("SELECT id,card_key,title,state FROM card WHERE board=? ORDER BY card_key",
                                       (board["id"],))]
        edges = db.execute("SELECT card,requires FROM dependency WHERE board=? ORDER BY card,requires",
                           (board["id"],))
        events = db.execute("""
            SELECT revision,command,card,related,state,recorded_ms FROM board_event
            WHERE board=? ORDER BY revision
        """, (board["id"],))
        return board["revision"], cards, [tuple(edge) for edge in edges], [dict(value) for value in events]


class ProfileKanbanContractTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "kanban.sqlite"
        self.db = connect(self.path)
        self.addCleanup(self.db.close)
        self.db.executescript(SCHEMA)
        self.live = {ALPHA, COLLEAGUE, BETA, OPERATOR}
        self.revision = create_board(self.db, "alpha", "board", ALPHA, self.live, "Plano interno", 100)

    def command(self, command, key, **fields):
        self.revision = change(self.db, "alpha", "board", ALPHA, self.live,
                               command, self.revision, 102, key=key, **fields)

    def seed(self, *keys):
        for key in keys:
            self.command("create_card", key, title=f"Card {key}")

    def read(self):
        return snapshot(self.db, "alpha", "board", ALPHA, self.live)

    def test_authority_and_foreign_board_boundary(self):
        self.seed("same")
        create_board(self.db, "alpha", "neighbor", ALPHA, self.live, "Neighbor", 100)
        create_board(self.db, "beta", "board", BETA, self.live, "Beta", 100)
        change(self.db, "alpha", "neighbor", COLLEAGUE, self.live,
               "create_card", 1, 102, key="neighbor", title="First neighbor task")
        change(self.db, "alpha", "neighbor", COLLEAGUE, self.live,
               "create_card", 2, 102, key="foreign", title="Neighbor task")
        change(self.db, "beta", "board", BETA, self.live,
               "create_card", 1, 102, key="same", title="Beta task")
        for caller in (BETA, OPERATOR):
            with self.subTest(caller=caller), self.assertRaisesRegex(PermissionError, "forbidden"):
                snapshot(self.db, "alpha", "board", caller, self.live)
        with self.assertRaisesRegex(ValueError, "card_not_found"):
            self.command("add_dependency", "same", requires="foreign")
        boards = self.db.execute("SELECT id FROM board WHERE profile='alpha' ORDER BY id").fetchall()
        own = find_card(self.db, boards[0][0], "same")
        other = find_card(self.db, boards[1][0], "foreign")
        self.assertNotEqual(own["id"], other["id"])
        with self.assertRaisesRegex(sqlite3.IntegrityError, "FOREIGN KEY"), writer(self.db):
            self.db.execute("INSERT INTO dependency VALUES(?,?,?)", (boards[0][0], own[0], other[0]))
        self.live.remove(ALPHA)
        self.live.add(ALPHA_RENEWED)
        with self.assertRaisesRegex(PermissionError, "unauthenticated"):
            self.read()
        self.assertEqual(snapshot(self.db, "alpha", "board", ALPHA_RENEWED, self.live)[0], self.revision)

    def test_diamond_prerequisites_unblock_only_after_both_complete(self):
        self.seed("a", "b", "c", "d")
        for card, dependency in (("b", "a"), ("c", "a"), ("d", "b"), ("d", "c")):
            self.command("add_dependency", card, requires=dependency)
        with self.assertRaisesRegex(ValueError, "dependency_cycle"):
            self.command("add_dependency", "a", requires="d")
        for card in ("a", "b", "c"):
            with self.assertRaisesRegex(ValueError, "prerequisites_incomplete"):
                self.command("start", "d")
            self.command("start", card)
            self.command("complete", card, confirmed=True)
        self.assertFalse(self.read()[1][-1]["blocked"])
        self.command("start", "d")
        self.assertEqual(self.read()[1][-1]["state"], "in_progress")

    def test_cancelled_prerequisite_is_not_done_and_can_be_removed(self):
        self.seed("first", "next")
        self.command("add_dependency", "next", requires="first")
        self.command("cancel", "first", confirmed=True)
        self.assertTrue(self.read()[1][-1]["blocked"])
        with self.assertRaisesRegex(ValueError, "prerequisites_incomplete"):
            self.command("start", "next")
        self.command("remove_dependency", "next", requires="first")
        self.assertFalse(self.read()[1][-1]["blocked"])
        with self.assertRaisesRegex(ValueError, "cancelled_prerequisite"):
            self.command("add_dependency", "next", requires="first")
        self.command("start", "next")
        with self.assertRaisesRegex(ValueError, "definition_frozen"):
            self.command("rename_card", "next", title="Another definition")
        with self.assertRaisesRegex(ValueError, "dependencies_frozen"):
            self.command("add_dependency", "next", requires="first")
        self.command("pause", "next")
        self.command("rename_card", "next", title="Another definition")
        self.assertEqual(self.read()[1][-1]["title"], "Another definition")

    def test_self_duplicates_and_terminal_commands_leave_revision_intact(self):
        self.seed("a", "b")
        for action, key, fields, error in (
            ("add_dependency", "a", {"requires": "a"}, "dependency_cycle"),
            ("create_card", "a", {"title": "Other"}, "card_key_conflict"),
            ("complete", "a", {"confirmed": True}, "invalid_transition"),
            ("cancel", "a", {"confirmed": 1}, "confirmation_required"),
            ("start", "a", {"tool": "fixture"}, "invalid_command"),
            ("unknown", "a", {}, "invalid_command"),
        ):
            with self.subTest(action=action), self.assertRaisesRegex(ValueError, error):
                self.command(action, key, **fields)
        self.command("add_dependency", "b", requires="a")
        with self.assertRaisesRegex(ValueError, "dependency_exists"):
            self.command("add_dependency", "b", requires="a")
        self.command("start", "a")
        self.command("complete", "a", confirmed=True)
        with self.assertRaisesRegex(ValueError, "invalid_transition"):
            self.command("pause", "a")
        self.assertEqual(self.read()[0], self.revision)
        self.assertEqual(len(self.read()[-1]), 6)

    def test_writers_cannot_commit_opposite_edges_from_the_same_revision(self):
        self.seed("a", "b")
        wait = Barrier(2, timeout=5)
        expected = self.revision

        def worker(key, requires, login):
            with closing(connect(self.path)) as db:
                wait.wait()
                try:
                    change(db, "alpha", "board", login, self.live, "add_dependency",
                           expected, 110, key=key, requires=requires)
                    return key
                except ValueError as error:
                    return str(error)

        with ThreadPoolExecutor(max_workers=2) as pool:
            first = pool.submit(worker, "a", "b", ALPHA)
            second = pool.submit(worker, "b", "a", COLLEAGUE)
            outcomes = [first.result(timeout=10), second.result(timeout=10)]
        self.assertEqual(outcomes.count("revision_conflict"), 1)
        winner = next(result for result in outcomes if result != "revision_conflict")
        loser = "b" if winner == "a" else "a"
        self.revision = expected + 1
        with self.assertRaisesRegex(ValueError, "dependency_cycle"):
            self.command("add_dependency", loser, requires=winner)
        self.assertEqual(len(self.read()[2]), 1)
        self.assertEqual(len(self.read()[3]), self.revision)

    def test_audit_failure_rolls_back_graph_and_revision_before_reopen(self):
        self.seed("a", "b")
        self.db.execute("""
            CREATE TRIGGER fail_history BEFORE INSERT ON board_event
            WHEN NEW.command='add_dependency' BEGIN SELECT RAISE(ABORT,'fixture'); END;
        """)
        with self.assertRaisesRegex(sqlite3.IntegrityError, "fixture"):
            self.command("add_dependency", "b", requires="a")
        self.db.close()
        with closing(connect(self.path)) as db:
            revision, cards, graph, events = snapshot(db, "alpha", "board", ALPHA_RENEWED, {ALPHA_RENEWED})
        self.assertEqual(revision, self.revision)
        self.assertEqual(graph, [])
        self.assertFalse(any(card["blocked"] for card in cards))
        self.assertEqual([event["command"] for event in events], ["create_board", "create_card", "create_card"])

    def test_history_contains_fixed_fields_and_only_opaque_links(self):
        self.seed("private-card-a", "private-card-b")
        self.revision = change(self.db, "alpha", "board", ALPHA, self.live,
                               "add_dependency", self.revision, 98,
                               key="private-card-b", requires="private-card-a")
        revision, cards, _, events = self.read()
        self.assertEqual([value["revision"] for value in events], list(range(1, revision + 1)))
        self.assertEqual(set(events[3]), {"revision", "command", "card", "related", "state", "recorded_ms"})
        self.assertNotIn("private-card", repr(events))
        self.assertNotIn("fixture-a", repr(events))
        self.assertEqual((events[3]["card"], events[3]["related"]), (cards[1]["id"], cards[0]["id"]))
        self.assertEqual([value["recorded_ms"] for value in events], [100, 102, 102, 102])

    def test_definition_validation_preserves_board_and_does_not_accept_hidden_fields(self):
        for bad_key, bad_title, error in (
            ("a/b", "Valid", "invalid_key"),
            ("card", "á" * 81, "invalid_text"),
            ("card", "Text\ncontinued", "invalid_text"),
        ):
            with self.subTest(key=bad_key), self.assertRaisesRegex(ValueError, error):
                self.command("create_card", bad_key, title=bad_title)
        with self.assertRaisesRegex(ValueError, "invalid_command"):
            change(self.db, "alpha", "board", ALPHA, self.live,
                   "create_card", True, 103, key="card", title="Valid")
        self.assertEqual(self.read()[:3], (1, [], []))

    def test_admission_is_bounded_per_board_without_modifying_a_saturated_graph(self):
        self.seed("card", *(f"p{n}" for n in range(MAX_PREREQUISITES + 1)))
        for n in range(MAX_PREREQUISITES):
            self.command("add_dependency", "card", requires=f"p{n}")
        with self.assertRaisesRegex(ValueError, "dependency_capacity"):
            self.command("add_dependency", "card", requires=f"p{MAX_PREREQUISITES}")
        revision, _, edges, events = self.read()
        self.assertEqual((revision, len(edges), len(events)), (self.revision, MAX_PREREQUISITES, revision))

    def test_card_and_global_edge_caps_reject_inputs_before_mutation(self):
        self.seed(*(f"c{n}" for n in range(MAX_CARDS)))
        with self.assertRaisesRegex(ValueError, "board_capacity"):
            self.command("create_card", "extra", title="Exceeds capacity")
        for card in range(MAX_EDGES // MAX_PREREQUISITES):
            for prerequisite in range(MAX_PREREQUISITES):
                self.command("add_dependency", f"c{card}", requires=f"c{MAX_CARDS - 1 - prerequisite}")
        with self.assertRaisesRegex(ValueError, "dependency_capacity"):
            self.command("add_dependency", "c99", requires=f"c{MAX_CARDS - 1}")
        revision, cards, edges, events = self.read()
        self.assertEqual((len(cards), len(edges), len(events)), (MAX_CARDS, MAX_EDGES, revision))
