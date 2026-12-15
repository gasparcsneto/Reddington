"""Validate durable profile goals through authenticated loopback HTTP."""

from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import secrets
import sqlite3
from tempfile import TemporaryDirectory
from unittest.mock import patch

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

ROOT = "/api/agents/alpha/goals"
ITEM = ROOT + "/budget"
COMMANDS = ITEM + "/commands"
CRITERIA = "Conferir três totais.\nRegistrar a decisão."


def draft(key):
    return {"key": key, "definition": {"title": "Revisar orçamento", "criteria": CRITERIA}}


def command(base, token, revision, name, status=200, **fields):
    return call(base, COMMANDS, token=token, status=status, method="POST",
                payload={"expected_revision": revision, "change": {"command": name} | fields})


def fixture(authority):
    tokens = auth_file(authority)
    colleague = secrets.token_hex(32)
    principals = json.loads(authority.read_text())
    principals.append({"id": "colleague", "role": "profile", "profile": "alpha",
                       "token_sha256": hashlib.sha256(colleague.encode()).hexdigest()})
    authority.write_text(json.dumps(principals))
    return tokens | {"colleague": colleague}


def exercise(base, tokens):
    call(base, ROOT, status=401)
    alpha = signin(base, "alpha", tokens["alpha"])
    colleague = signin(base, "colleague", tokens["colleague"])
    operator = signin(base, "operator", tokens["operator"])
    beta = signin(base, "beta", tokens["beta"])
    for denied in (operator, beta):
        call(base, ROOT, token=denied, status=403)
        call(base, COMMANDS, token=denied, method="POST", payload={}, status=403)
    call(base, "/api/agents/%61lpha/goals/budget/events", token=beta, status=403)
    call(base, ITEM, token=alpha, status=404)

    create = lambda data, status: call(base, ROOT, token=alpha, method="POST", payload=data, status=status)
    invalid = create(draft("budget") | {"profile": "beta"}, 422)
    assert invalid["message"] == "Invalid goal request"
    create({"key": "big", "definition": "x" * 17_000}, 413)
    first = create(draft("budget"), 201)
    assert first["state"] == "draft" and first["revision"] == 1 and first["criteria"] == CRITERIA
    assert set(first) == {"key", "title", "criteria", "state", "revision", "created_ms", "updated_ms"}
    assert call(base, ITEM, token=colleague) == first
    create(draft("budget"), 409)
    create(draft("second"), 201)
    first_page = call(base, ROOT + "?limit=1", token=alpha)
    assert first_page["next_after"] == "budget" and "criteria" not in first_page["goals"][0]
    second_page = call(base, ROOT + "?after=budget&limit=1", token=alpha)
    assert second_page["goals"][0]["key"] == "second" and second_page["next_after"] is None
    for query in ("limit=51", "after=a%2Fb", "limit=x", "after=budget&after=second", "unknown=x"):
        call(base, ROOT + "?" + query, token=alpha, status=400)
    call(base, "/api/agents/beta/goals/budget", token=beta, status=404)
    own_beta = call(base, "/api/agents/beta/goals", token=beta, method="POST", payload=draft("budget"), status=201)

    assert command(base, alpha, 1, "activate")["state"] == "active"
    command(base, colleague, 1, "pause", status=409)
    command(base, colleague, 2, "complete", status=400, confirmed=False)
    command(base, colleague, 2, "activate", status=422, tool="foreign")
    assert command(base, colleague, 2, "pause")["state"] == "paused"
    assert command(base, alpha, 3, "revise", title="Revisado", criteria=CRITERIA)["revision"] == 4
    assert command(base, alpha, 4, "activate")["state"] == "active"
    done = command(base, alpha, 5, "complete", confirmed=True)
    assert done["state"] == "completed" and done["revision"] == 6
    command(base, alpha, 6, "cancel", status=409)
    assert call(base, "/api/agents/beta/goals/budget", token=beta) == own_beta
    head = call(base, ITEM + "/events?limit=3", token=colleague)
    tail = call(base, ITEM + "/events?after=3&limit=3", token=alpha)
    assert head["goal"] == tail["goal"] == done and head["next_after"] == 3 and tail["next_after"] is None
    events = head["events"] + tail["events"]
    assert [item["command"] for item in events] == ["create", "activate", "pause", "revise", "activate", "complete"]
    assert all(set(item) == {"revision", "command", "state", "recorded_ms"} for item in events)
    assert CRITERIA not in repr(events) and "colleague" not in repr(events)

    new = signin(base, "alpha", tokens["alpha"])
    call(base, ITEM, token=alpha, status=401)
    command(base, alpha, 6, "cancel", status=401)
    assert call(base, ITEM, token=new) == done
    call(base, "/api/session", token=colleague, method="DELETE")
    call(base, ITEM + "/events", token=colleague, status=401)
    return done, new


def main():
    with TemporaryDirectory(prefix="reddington-goals-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        database = root / "goals.sqlite"
        tokens = fixture(auth)
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
            call(base, ROOT, status=403)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), database, worker_mode="external") as base:
            done, previous_token = exercise(base, tokens)
        with launch(test_binary(), database, worker_mode="external") as base:
            call(base, ITEM, token=previous_token, status=401)
            owner = signin(base, "alpha", tokens["alpha"])
            assert call(base, ITEM, token=owner) == done
        with closing(sqlite3.connect(database)) as db:
            assert db.execute("SELECT COUNT(*) FROM runs").fetchone()[0] == 0
            assert db.execute("SELECT COUNT(*) FROM model_turns").fetchone()[0] == 0
            assert db.execute("SELECT COUNT(*) FROM agent_delegations").fetchone()[0] == 0
    print(json.dumps({"goals_api":"passed","checks":["auth_and_profile_scope","strict_envelopes","bounded_pages",
                      "revision_conflict","explicit_completion","sanitized_events","revocation",
                      "restart_recovery","activation_without_dispatch"]}))


if __name__ == "__main__":
    main()
