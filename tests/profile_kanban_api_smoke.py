"""Exercise private Kanban boards through the authenticated loopback API."""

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

ROOT = "/api/agents/alpha/kanban/boards"
ITEM = ROOT + "/planning"
PRIVATE = "Private planning title"


def board(base, token, key, title):
    return call(base, ROOT, token=token, method="POST", status=201, payload={"key": key, "title": title})


def update(revision, card, command, **fields):
    return {"expected_revision": revision, "card": card, "change": {"command": command} | fields}


def change(base, token, path, revision, card, command, status=200, **fields):
    return call(base, path + "/commands", token=token, method="POST", status=status,
                payload=update(revision, card, command, **fields))


def create_card(base, token, path, revision, key):
    return change(base, token, path, revision, key, "create_card", title=f"Card {key}")["revision"]


def opposite_edges(base, alpha, colleague, revision):
    gate = Barrier(2, timeout=5)

    def add(token, card, requires):
        encoded = json.dumps(update(revision, card, "add_dependency", requires=requires)).encode()
        request = Request(base + ITEM + "/commands", data=encoded, method="POST",
                          headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        gate.wait()
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            return card, requires, response.status, json.loads(response.read())

    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(add, alpha, "first", "second")
        second = pool.submit(add, colleague, "second", "first")
        outcomes = [first.result(timeout=10), second.result(timeout=10)]
    assert sorted(result[2] for result in outcomes) == [200, 409]
    winner = next(result for result in outcomes if result[2] == 200)
    loser = next(result for result in outcomes if result[2] == 409)
    assert winner[3]["revision"] == revision + 1
    assert "revision" in loser[3]["message"]
    return winner[:2]


def verify_capacity(base, token):
    path = ROOT + "/capacity"
    revision = board(base, token, "capacity", "Capacity review")["revision"]
    for key in ["task", *(f"p{i}" for i in range(17))]:
        revision = create_card(base, token, path, revision, key)
    for index in range(16):
        revision = change(base, token, path, revision, "task", "add_dependency", requires=f"p{index}")["revision"]
    rejected = change(base, token, path, revision, "task", "add_dependency", status=429, requires="p16")
    assert rejected == {"error": "capacity", "message": "Resource capacity reached"}
    page = call(base, path, token=token)
    assert page["board"]["revision"] == revision and len(page["dependencies"]) == 16


def exercise(base, tokens):
    call(base, ROOT, status=401)
    alpha, colleague, operator, beta = [signin(base, name, tokens[name])
                                        for name in ("alpha", "colleague", "operator", "beta")]
    for denied in (operator, beta):
        call(base, ROOT, token=denied, status=403)
        call(base, ITEM + "/commands", token=denied, method="POST", payload={}, status=403)
    call(base, "/api/agents/%61lpha/kanban/boards/planning", token=beta, status=403)
    call(base, ITEM, token=alpha, status=404)
    beta_root = "/api/agents/beta/kanban/boards"
    beta_board = call(base, beta_root, token=beta, method="POST", status=201,
                      payload={"key": "planning", "title": "Beta board"})

    draft = {"key": "planning", "title": PRIVATE}
    bad = call(base, ROOT, token=alpha, method="POST", status=422, payload=draft | {"profile": "beta"})
    assert bad == {"error": "invalid_input", "message": "Invalid Kanban request"}
    call(base, ROOT, token=alpha, method="POST", status=413, payload=draft | {"title": "x" * 9000})
    created = board(base, alpha, "planning", PRIVATE)
    assert created["revision"] == 1 and created["title"] == PRIVATE
    assert call(base, ITEM, token=colleague)["board"] == created
    call(base, ROOT, token=alpha, method="POST", status=409, payload=draft)
    neighbor = board(base, alpha, "second", "Neighbor")
    create_card(base, alpha, ROOT + "/second", neighbor["revision"], "outside")
    first = call(base, ROOT + "?limit=1", token=alpha)
    assert first["next_after"] == "planning" and first["boards"] == [created]
    tail = call(base, ROOT + "?limit=1&after=planning", token=alpha)
    assert tail["next_after"] is None and tail["boards"][0]["key"] == "second"
    for path in (ROOT + "?limit=51", ROOT + "?unknown=x", ROOT + "?after=planning&after=second",
                 ITEM + "?after=-1", ITEM + "?limit=x", ITEM + "?limit=1&limit=2"):
        call(base, path, token=alpha, status=400)

    revision = created["revision"]
    for key in ("first", "second", "third"):
        revision = create_card(base, alpha, ITEM, revision, key)
    change(base, alpha, ITEM, revision, "first", "add_dependency", status=404, requires="outside")
    change(base, alpha, ITEM, revision, "first", "start", status=422, tool="fixture")
    dependent, prerequisite = opposite_edges(base, alpha, colleague, revision)
    revision += 1
    rejected = change(base, alpha, ITEM, revision, prerequisite, "add_dependency", status=409, requires=dependent)
    assert "cycle" in rejected["message"]
    revision = change(base, alpha, ITEM, revision, "third", "add_dependency", requires=dependent)["revision"]
    blocked = change(base, alpha, ITEM, revision, dependent, "start", status=409)
    assert "prerequisites" in blocked["message"]
    revision = change(base, alpha, ITEM, revision, prerequisite, "start")["revision"]
    change(base, alpha, ITEM, revision, prerequisite, "complete", status=400, confirmed=False)
    revision = change(base, alpha, ITEM, revision, prerequisite, "complete", confirmed=True)["revision"]
    unlocked = {card["key"]: card for card in call(base, ITEM, token=alpha)["cards"]}
    assert not unlocked[dependent]["blocked"] and unlocked["third"]["blocked"]
    revision = change(base, colleague, ITEM, revision, dependent, "start")["revision"]
    revision = change(base, colleague, ITEM, revision, dependent, "complete", confirmed=True)["revision"]
    ready = {card["key"]: card for card in call(base, ITEM, token=alpha)["cards"]}
    assert not ready["third"]["blocked"]
    change(base, alpha, ITEM, revision, "third", "cancel", status=400, confirmed=False)
    done = change(base, alpha, ITEM, revision, "third", "cancel", confirmed=True)
    history = call(base, ITEM + "?after=6&limit=3", token=colleague)
    assert history["board"] == done
    assert history["next_after"] == 9
    assert [event["revision"] for event in history["events"]] == [7, 8, 9]
    assert all(set(event) == {"revision", "command", "card", "related", "state", "recorded_ms"}
               for event in history["events"])
    assert PRIVATE not in json.dumps(history["events"])
    assert "colleague" not in json.dumps(history["events"])
    assert call(base, beta_root + "/planning", token=beta) == {
        "board": beta_board, "cards": [], "dependencies": [], "next_after": None,
        "events": [{"revision": 1, "command": "create_board", "card": None, "related": None,
                    "state": None, "recorded_ms": beta_board["updated_ms"]}],
    }

    new = signin(base, "alpha", tokens["alpha"])
    call(base, ITEM, token=alpha, status=401)
    change(base, alpha, ITEM, done["revision"], "third", "start", status=401)
    assert call(base, ITEM, token=new)["board"] == done
    call(base, "/api/session", token=colleague, method="DELETE")
    call(base, ITEM, token=colleague, status=401)
    verify_capacity(base, new)
    return done, new


def main():
    with TemporaryDirectory(prefix="reddington-kanban-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        database = root / "kanban.sqlite"
        tokens = fixture(auth)
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
            call(base, ROOT, status=403)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), database, worker_mode="external") as base:
            done, old = exercise(base, tokens)
        with launch(test_binary(), database, worker_mode="external") as base:
            call(base, ITEM, token=old, status=401)
            alpha = signin(base, "alpha", tokens["alpha"])
            restored = call(base, ITEM, token=alpha)
            assert restored["board"] == done and len(restored["dependencies"]) == 2
            assert restored["events"][-1]["command"] == "cancel"
        with closing(sqlite3.connect(database)) as db:
            for table in ("runs", "model_turns", "agent_delegations"):
                assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
    print(json.dumps({"kanban_api": "passed", "checks": ["authenticated_profile", "strict_bodies",
                      "bounded_pages", "board_isolation", "concurrent_revision", "cycle_and_readiness",
                      "explicit_terminal_commands", "sanitized_events", "capacity", "revocation",
                      "restart", "manual_transitions_without_dispatch"]}))


if __name__ == "__main__":
    main()
