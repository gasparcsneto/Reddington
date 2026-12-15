"""Exercise authenticated routine configuration and persisted history over loopback."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import call, signin
from profile_goals_api_smoke import fixture
from server_harness import launch, test_binary

ROOT = "/api/agents/alpha/routines/schedules"
ITEM = ROOT + "/review"
COMMANDS = ITEM + "/commands"
BETA_ROOT = "/api/agents/beta/routines/schedules"
ANCHOR = 4_102_444_800_000
PERIOD = 60_000


def definition(title):
    return {"title": title, "schedule": {
        "anchor_ms": ANCHOR, "interval_ms": PERIOD, "grace_ms": 1_000,
    }}


def draft(key, title):
    return {"key": key, "definition": definition(title)}


def update(revision, name, **fields):
    return {"expected_revision": revision, "change": {"command": name} | fields}


def command(base, token, revision, name, status=200, **fields):
    return call(base, COMMANDS, token=token, status=status, method="POST",
                payload=update(revision, name, **fields))


def concurrent_replace(base, alpha, colleague):
    gate = Barrier(2, timeout=5)

    def replace(token, title):
        data = json.dumps(update(1, "replace", definition=definition(title))).encode()
        request = Request(base + COMMANDS, data=data, method="POST", headers={
            "Authorization": f"Bearer {token}", "Content-Type": "application/json",
        })
        gate.wait()
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            return response.status, json.loads(response.read())

    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(replace, alpha, "First private title")
        second = pool.submit(replace, colleague, "Second private title")
        outcomes = dict([first.result(timeout=10), second.result(timeout=10)])
    assert set(outcomes) == {200, 409}
    assert outcomes[200]["revision"] == 2
    assert "revision" in outcomes[409]["message"]
    return outcomes[200]["definition"]["title"]


def seed_history(database):
    # Fixture rows exercise the HTTP read path independently of the future supervisor.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        routine, revision = db.execute(
            "SELECT id,revision FROM profile_routines WHERE profile='alpha' AND routine_key='review'"
        ).fetchone()
        assert revision == 3
        for index, kind in enumerate(("scheduled", "skipped", "scheduled")):
            due = ANCHOR + PERIOD * index
            skipped = int(kind == "skipped")
            recorded = due + (1_001 if skipped else 0)
            db.execute("INSERT INTO profile_routine_decisions VALUES(?,?,?,?,?,?,?,?)",
                       (routine, revision, due, due, 1, skipped, kind, recorded))
            if not skipped:
                db.execute("INSERT INTO profile_routine_occurrences VALUES(?,?,?,?,?)",
                           (routine, due, revision, kind, recorded))
        db.execute("UPDATE profile_routines SET processed_through_ms=?,next_ms=? WHERE id=?",
                   (ANCHOR + 2 * PERIOD, ANCHOR + 3 * PERIOD, routine))


def verify_history(base, token, private_title):
    first = call(base, ITEM + "?limit=1", token=token)
    assert first["routine"]["definition"]["title"] == private_title
    assert first["configurations"]["next_after"] == 1
    assert first["decisions"]["next_after"] == first["occurrences"]["next_after"] == ANCHOR
    assert first["decisions"]["items"][0]["disposition"] == "scheduled"
    assert first["occurrences"]["items"][0]["scheduled_ms"] == ANCHOR
    second = call(
        base,
        ITEM + f"?limit=1&after_revision=1&after_decision_ms={ANCHOR}&after_occurrence_ms={ANCHOR}",
        token=token,
    )
    assert second["configurations"]["items"][0]["command"] == "replace"
    assert second["configurations"]["next_after"] == 2
    assert second["decisions"]["items"][0]["skipped"] == 1
    assert second["decisions"]["items"][0]["first_ms"] == ANCHOR + PERIOD
    assert second["decisions"]["next_after"] == ANCHOR + PERIOD
    assert second["occurrences"]["items"][0]["scheduled_ms"] == ANCHOR + 2 * PERIOD
    assert second["occurrences"]["next_after"] is None
    fields = {
        "configurations": {"revision", "command", "recorded_ms"},
        "decisions": {"revision", "first_ms", "through_ms", "considered", "skipped",
                      "disposition", "recorded_ms"},
        "occurrences": {"revision", "scheduled_ms", "kind", "recorded_ms"},
    }
    for section, allowed in fields.items():
        assert set(second[section]["items"][0]) == allowed


def exercise(base, tokens, database):
    call(base, ROOT, status=401)
    alpha, colleague, beta, operator = [signin(base, name, tokens[name])
                                        for name in ("alpha", "colleague", "beta", "operator")]
    for denied in (beta, operator):
        call(base, ROOT, token=denied, status=403)
        call(base, ITEM, token=denied, status=403)
        call(base, COMMANDS, token=denied, method="POST", payload={}, status=403)
    call(base, "/api/agents/%61lpha/routines/schedules/review", token=beta, status=403)
    call(base, ITEM, token=alpha, status=404)
    call(base, "/api/agents/alpha/routines/turns", token=alpha)
    beta_own = call(base, BETA_ROOT, token=beta, method="POST", status=201,
                    payload=draft("review", "Beta review"))

    initial = draft("review", "Private review")
    assert call(base, ROOT, token=alpha, method="POST", status=422,
                payload=initial | {"profile": "beta"}) == {
                    "error": "invalid_input", "message": "Invalid routine request",
                }
    call(base, ROOT, token=alpha, method="POST", status=413, payload=draft("review", "x" * 9000))
    call(base, ROOT, token=alpha, method="POST", status=400, payload={
        "key": "review", "definition": {"title": "Invalid", "schedule": {"anchor_ms": -1}},
    })
    created = call(base, ROOT, token=alpha, method="POST", status=201, payload=initial)
    assert created["revision"] == 1 and not created["enabled"] and created["next_ms"] is None
    assert created["definition"]["schedule"]["misfire"] == "skip"
    call(base, ROOT, token=alpha, method="POST", status=409, payload=initial)
    call(base, ROOT, token=alpha, method="POST", status=201, payload=draft("second", "Second routine"))
    page = call(base, ROOT + "?limit=1", token=colleague)
    assert page == {"items": [created], "next_after": "review"}
    tail = call(base, ROOT + "?limit=1&after=review", token=alpha)
    assert tail["items"][0]["key"] == "second" and tail["next_after"] is None
    for path in (ROOT + "?limit=101", ROOT + "?after=a%2Fb", ROOT + "?after=review&after=second",
                 ITEM + "?after_revision=-1", ITEM + "?after_decision_ms=253402300800000",
                 ITEM + "?after_occurrence_ms=x", ITEM + "?after_decision_ms=1&after_decision_ms=2",
                 ITEM + "?limit=1&limit=2", ITEM + "?unknown=x", ITEM + "?limit=0"):
        call(base, path, token=alpha, status=400)
    assert call(base, ITEM + "?after_decision_ms=0&after_occurrence_ms=0", token=alpha)["routine"] == created

    command(base, alpha, 1, "enable", status=422, tool="untrusted")
    command(base, alpha, 1, "dispatch", status=422)
    call(base, ITEM + "/dispatch", token=alpha, method="POST", payload={}, status=404)
    private_title = concurrent_replace(base, alpha, colleague)
    command(base, alpha, 1, "enable", status=409)
    enabled = command(base, alpha, 2, "enable")
    assert enabled["next_ms"] == ANCHOR and enabled["enabled"] and enabled["revision"] == 3
    command(base, alpha, 3, "replace", status=409, definition=definition("Rejected"))
    live_snapshot = call(base, ITEM, token=alpha)
    assert not live_snapshot["occurrences"]["items"] and not live_snapshot["decisions"]["items"]
    seed_history(database)
    verify_history(base, colleague, private_title)
    beta_snapshot = call(base, BETA_ROOT + "/review", token=beta)
    assert beta_snapshot["routine"] == beta_own and not beta_snapshot["occurrences"]["items"]

    new_alpha = signin(base, "alpha", tokens["alpha"])
    call(base, ITEM, token=alpha, status=401)
    command(base, alpha, 3, "pause", status=401)
    call(base, "/api/session", token=colleague, method="DELETE")
    command(base, colleague, 3, "pause", status=401)
    paused = command(base, new_alpha, 3, "pause")
    assert not paused["enabled"] and paused["revision"] == 4
    assert paused["next_ms"] is None and paused["processed_through_ms"] == ANCHOR + 2 * PERIOD
    return paused, new_alpha


def main():
    with TemporaryDirectory(prefix="reddington-routines-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        database = root / "routines.sqlite"
        tokens = fixture(auth)
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
            call(base, ROOT, status=403)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), database, worker_mode="external") as base:
            paused, old_token = exercise(base, tokens, database)
        with launch(test_binary(), database, worker_mode="external") as base:
            call(base, ITEM, token=old_token, status=401)
            alpha = signin(base, "alpha", tokens["alpha"])
            reopened = call(base, ITEM, token=alpha)
            assert reopened["routine"] == paused
            assert [event["command"] for event in reopened["configurations"]["items"]] == [
                "create", "replace", "enable", "pause",
            ]
            assert len(reopened["decisions"]["items"]) == 3
            assert len(reopened["occurrences"]["items"]) == 2
        with closing(sqlite3.connect(database)) as db:
            for table in ("workflows", "runs", "agent_turns", "model_turns", "agent_delegations", "effects"):
                assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
    print(json.dumps({"routines_api": "passed", "checks": [
        "profile_scope", "strict_bodies", "collection_pagination", "independent_history_cursors",
        "concurrent_cas", "fixed_history_fields", "revocation", "restart", "no_dispatch",
    ]}))


if __name__ == "__main__":
    main()
