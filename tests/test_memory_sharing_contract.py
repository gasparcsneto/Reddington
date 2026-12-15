"""Executable SQLite reference for explicit sharing, using synthetic identities."""

from contextlib import closing
from dataclasses import dataclass
import sqlite3
import unittest

from test_memory_retention_contract import writer


MAX_GRANT_MS = 30 * 24 * 60 * 60 * 1000
SCHEMA = """
CREATE TABLE membership (principal TEXT PRIMARY KEY, profile TEXT, affiliation TEXT);
CREATE TABLE notes (
    owner TEXT, key TEXT, revision TEXT, body TEXT, expires INTEGER,
    PRIMARY KEY (owner, key)
);
CREATE TABLE grants (
    id TEXT PRIMARY KEY, issuer TEXT, issuer_affiliation TEXT, request_key TEXT,
    owner TEXT, key TEXT, revision TEXT, recipient TEXT, profile TEXT, affiliation TEXT,
    use TEXT, expires INTEGER, revoked INTEGER NOT NULL DEFAULT 0,
    UNIQUE (issuer, issuer_affiliation, request_key)
);
CREATE TABLE shared_receipts (
    recipient TEXT, profile TEXT, affiliation TEXT, session TEXT, request_key TEXT,
    grant_id TEXT, owner TEXT, key TEXT, revision TEXT, deadline INTEGER,
    PRIMARY KEY (recipient, profile, affiliation, session, request_key)
);
"""


@dataclass(frozen=True)
class Member:
    principal: str
    profile: str
    affiliation: str

    def scope(self):
        return self.principal, self.profile, self.affiliation


def require_member(db, login):
    if login is None or db.execute(
        "SELECT 1 FROM membership WHERE principal=? AND profile=? AND affiliation=?", login.scope()
    ).fetchone() is None:
        raise PermissionError("profile session required")


def issue(db, issuer, recipient, *, key, revision, use, expires, now, request_key, grant_id):
    with writer(db):
        require_member(db, issuer)
        require_member(db, recipient)
        if issuer.profile == recipient.profile or use not in {"read", "read_and_local_turn"}:
            raise PermissionError("invalid sharing scope")
        if not now < expires <= now + MAX_GRANT_MS:
            raise ValueError("invalid grant expiry")
        note = db.execute(
            "SELECT revision,expires FROM notes WHERE owner=? AND key=?", (issuer.profile, key)
        ).fetchone()
        if note is None or note[0] != revision:
            raise ValueError("stale source revision")
        if note[1] is not None and expires > note[1]:
            raise ValueError("grant exceeds the note deadline")

        fields = (issuer.profile, key, revision, *recipient.scope(), use, expires)
        previous = db.execute(
            """SELECT id,revoked,owner,key,revision,recipient,profile,affiliation,use,expires
                 FROM grants WHERE issuer=? AND issuer_affiliation=? AND request_key=?""",
            (issuer.principal, issuer.affiliation, request_key),
        ).fetchone()
        if previous:
            if previous[1] or previous[2:] != fields:
                raise ValueError("conflicting grant request")
            return previous[0]
        db.execute("INSERT INTO grants VALUES(?,?,?,?,?,?,?,?,?,?,?,?,0)",
                   (grant_id, issuer.principal, issuer.affiliation, request_key, *fields))
        return grant_id


def lookup(db, login, grant_id, now, *, turn=False):
    require_member(db, login)
    row = db.execute(
        """SELECT g.id,g.owner,g.key,g.revision,g.use,g.expires,n.body,n.expires
           FROM grants g
           JOIN notes n ON n.owner=g.owner AND n.key=g.key AND n.revision=g.revision
           JOIN membership m ON m.principal=g.issuer AND m.profile=g.owner
                            AND m.affiliation=g.issuer_affiliation
           WHERE g.id=? AND g.recipient=? AND g.profile=? AND g.affiliation=?
             AND g.revoked=0 AND g.expires>? AND (n.expires IS NULL OR n.expires>?)
             AND (?=0 OR g.use='read_and_local_turn')""",
        (grant_id, *login.scope(), now, now, turn),
    ).fetchone()
    if row is None:
        raise LookupError("shared note unavailable")
    return row


def revoke(db, issuer, grant_id):
    with writer(db):
        require_member(db, issuer)
        return db.execute("UPDATE grants SET revoked=1 WHERE id=? AND owner=? AND revoked=0",
                          (grant_id, issuer.profile)).rowcount


def admit(db, login, grant_id, now, *, request_key):
    with writer(db):
        require_member(db, login)
        scope = (*login.scope(), "synthetic-session", request_key)
        saved = db.execute(
            """SELECT grant_id,owner,key,revision,deadline FROM shared_receipts WHERE
                 recipient=? AND profile=? AND affiliation=? AND session=? AND request_key=?""",
            scope,
        ).fetchone()
        if saved:
            if saved[0] != grant_id:
                raise ValueError("request already has a different reference")
            return saved, None
        ref, owner, key, revision, _, grant_expiry, body, note_expiry = lookup(db, login, grant_id, now, turn=True)
        deadline = min(now + 45_000, grant_expiry, note_expiry if note_expiry is not None else grant_expiry)
        receipt = (ref, owner, key, revision, deadline)
        db.execute("INSERT INTO shared_receipts VALUES(?,?,?,?,?,?,?,?,?,?)", (*scope, *receipt))
        return receipt, body


ALPHA = Member("owner", "alpha", "owner-membership")
BETA = Member("recipient", "beta", "beta-membership")
NEIGHBOR = Member("neighbor", "beta", "other-membership")
MARKER = "private synthetic note"


class MemorySharingContract(unittest.TestCase):
    def setUp(self):
        self.db = self.enterContext(closing(sqlite3.connect(":memory:")))
        self.db.executescript(SCHEMA)
        self.db.executemany("INSERT INTO membership VALUES(?,?,?)",
                            [member.scope() for member in (ALPHA, BETA, NEIGHBOR)])
        self.db.execute("INSERT INTO notes VALUES('alpha','note','revision-a',?,100)", (MARKER,))
        self.db.commit()

    def grant(self, **changes):
        arguments = {"key": "note", "revision": "revision-a", "use": "read", "expires": 50, "now": 10,
                     "request_key": "send", "grant_id": "grant-a"}
        return issue(self.db, ALPHA, BETA, **(arguments | changes))

    def test_only_the_named_recipient_can_read_and_session_is_required(self):
        grant = self.grant()
        self.assertEqual(lookup(self.db, BETA, grant, 49)[6], MARKER)
        for member in (NEIGHBOR, ALPHA):
            with self.subTest(member=member), self.assertRaisesRegex(LookupError, "^shared note unavailable$"):
                lookup(self.db, member, grant, 49)
        with self.assertRaises(PermissionError):
            lookup(self.db, None, grant, 49)
        self.assertEqual(revoke(self.db, NEIGHBOR, grant), 0)

    def test_rotating_membership_does_not_transfer_a_grant(self):
        grant = self.grant()
        with self.db:
            self.db.execute("UPDATE membership SET affiliation='new-binding' WHERE principal='recipient'")
        with self.assertRaises(PermissionError):
            lookup(self.db, BETA, grant, 20)
        with self.assertRaises(LookupError):
            lookup(self.db, Member(BETA.principal, BETA.profile, "new-binding"), grant, 20)

    def test_replacement_and_recreation_never_retarget_old_grants(self):
        grant = self.grant()
        with self.db:
            self.db.execute("UPDATE notes SET revision='revision-b',body='changed'")
        with self.assertRaisesRegex(ValueError, "stale source revision"):
            self.grant(request_key="new", grant_id="grant-b")
        with self.assertRaises(LookupError):
            lookup(self.db, BETA, grant, 20)
        with self.db:
            self.db.execute("DELETE FROM notes")
            self.db.execute("INSERT INTO notes VALUES('alpha','note','revision-c','recreated',100)")
        with self.assertRaises(LookupError):
            lookup(self.db, BETA, grant, 20)
        replacement = self.grant(revision="revision-c", request_key="new", grant_id="grant-c")
        self.assertEqual(lookup(self.db, BETA, replacement, 20)[6], "recreated")

    def test_grant_deadline_and_note_deadline_exclude_the_boundary(self):
        for now, expires in [(10, 10), (10, 101), (10, 11 + MAX_GRANT_MS)]:
            with self.subTest(now=now, expires=expires), self.assertRaises(ValueError):
                self.grant(now=now, expires=expires)
        grant = self.grant(expires=100)
        self.assertEqual(lookup(self.db, BETA, grant, 99)[6], MARKER)
        with self.assertRaises(LookupError):
            lookup(self.db, BETA, grant, 100)
        self.assertEqual(self.db.execute("SELECT COUNT(*) FROM grants").fetchone()[0], 1)

    def test_idempotent_retry_does_not_reopen_a_revoked_grant(self):
        grant = self.grant()
        self.assertEqual(self.grant(grant_id="ignored-new-id"), grant)
        with self.assertRaisesRegex(ValueError, "conflicting grant request"):
            self.grant(expires=51)
        self.assertEqual(revoke(self.db, ALPHA, grant), 1)
        with self.assertRaisesRegex(ValueError, "conflicting grant request"):
            self.grant(grant_id="ignored-after-revoke")
        with self.assertRaises(LookupError):
            lookup(self.db, BETA, grant, 20)

    def test_shared_turn_retains_provenance_only_and_replay_is_private(self):
        read_grant = self.grant()
        with self.assertRaises(LookupError):
            admit(self.db, BETA, read_grant, 20, request_key="turn")
        turn_grant = self.grant(use="read_and_local_turn", grant_id="for-turn", request_key="second")
        receipt, dispatch = admit(self.db, BETA, turn_grant, 20, request_key="turn")
        self.assertEqual(dispatch, MARKER)
        self.assertEqual(receipt, (turn_grant, "alpha", "note", "revision-a", 50))
        self.assertNotIn(MARKER, str(self.db.execute("SELECT * FROM shared_receipts").fetchone()))
        revoke(self.db, ALPHA, turn_grant)
        for member, request_key in ((BETA, "fresh"), (NEIGHBOR, "turn")):
            with self.subTest(member=member), self.assertRaises(LookupError):
                admit(self.db, member, turn_grant, 21, request_key=request_key)
        self.assertEqual(admit(self.db, BETA, turn_grant, 21, request_key="turn"), (receipt, None))
        with self.assertRaisesRegex(ValueError, "different reference"):
            admit(self.db, BETA, read_grant, 21, request_key="turn")

    def test_managed_restore_invalidates_backup_grants_before_serving(self):
        grant = self.grant()
        restored = self.enterContext(closing(sqlite3.connect(":memory:")))
        self.db.backup(restored)
        revoke(self.db, ALPHA, grant)
        self.assertEqual(lookup(restored, BETA, grant, 20)[6], MARKER)
        with writer(restored):
            restored.execute("UPDATE grants SET revoked=1")
        with self.assertRaises(LookupError):
            lookup(restored, BETA, grant, 20)
        self.assertEqual(restored.execute("SELECT body FROM notes").fetchone()[0], MARKER)


if __name__ == "__main__":
    unittest.main()
