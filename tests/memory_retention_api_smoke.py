"""Exercise authenticated memory policy and operational cleanup on loopback."""

import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from time import monotonic, sleep, time_ns
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary

NOTE = "/api/memory/alpha/retention"
TURNS = "/api/agents/alpha/retention/turns"
MARKER = "synthetic timed note body"


def now_ms():
    return time_ns() // 1_000_000


def until(expires_ms):
    return {"mode": "until", "expires_ms": expires_ms}


def update(base, token, retention, status=200):
    return call(base, NOTE, method="PUT", token=token, status=status,
                payload={"value": MARKER, "retention": retention})


def malformed_policy(base, token, retention):
    payload = json.dumps({"value": MARKER, "retention": retention}).encode()
    request = Request(base + NOTE, data=payload, method="PUT", headers={
        "Authorization": f"Bearer {token}", "Content-Type": "application/json",
    })
    try:
        with urlopen(request, timeout=5) as response:
            raise AssertionError(f"accepted invalid retention with status {response.status}")
    except HTTPError as error:
        with error:
            assert error.code == 422, error.code
            assert error.headers["Cache-Control"] == "no-store"


def authenticated(base, tokens):
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    legacy = call(base, NOTE, method="PUT", token=alpha, payload={"value": MARKER})
    assert set(legacy) == {"key", "value", "updated_ms"}
    deadline = now_ms() + 60_000
    update(base, beta, until(deadline), status=403)
    update(base, None, until(deadline), status=401)
    note = update(base, alpha, until(deadline))
    assert note["expires_ms"] == deadline
    assert update(base, alpha, until(deadline))["expires_ms"] == deadline
    replacement = call(base, NOTE, method="PUT", token=alpha, payload={"value": "replacement"})
    assert replacement["expires_ms"] == deadline
    for invalid in (None, {"mode": "unsupported"}, {"mode": "until_deleted", "extra": True},
                    {"mode": "until", "expires_ms": str(deadline)}):
        malformed_policy(base, alpha, invalid)
    update(base, alpha, until(now_ms() - 1), status=400)
    update(base, alpha, until(now_ms() + 366 * 24 * 60 * 60 * 1_000), status=400)
    assert call(base, NOTE, token=alpha) == replacement
    assert "expires_ms" not in update(base, operator, {"mode": "until_deleted"})

    old_login = alpha
    alpha = signin(base, "alpha", tokens["alpha"])
    update(base, old_login, until(deadline), status=401)
    note = update(base, alpha, until(now_ms() + 1_500))
    request = {"request_key": "first", "input": "Synthetic prompt", "recall_key": "retention"}
    receipt = call(base, TURNS, method="POST", token=alpha, payload=request)
    assert receipt["reply"]["recalled"] is None
    assert receipt["reply"]["recalled_source"] == {
        field: note[field] for field in ("key", "updated_ms", "expires_ms")
    }
    sleep(max(0, (note["expires_ms"] - now_ms()) / 1_000) + .02)
    call(base, NOTE, token=alpha, status=404)
    call(base, NOTE, token=alpha, method="DELETE", status=404)
    assert call(base, TURNS, method="POST", token=alpha, payload=request) == receipt
    fresh = call(base, TURNS, method="POST", token=alpha, payload=request | {"request_key": "second"})
    assert fresh["reply"]["recalled"] is None and "recalled_source" not in fresh["reply"]
    return receipt


def idle_expired(database):
    with sqlite3.connect(database, timeout=3) as db:
        return db.execute("SELECT COUNT(*) FROM profile_memory WHERE expires_ms<=?", (now_ms(),)).fetchone()[0]


def await_batch(database, expected):
    deadline = monotonic() + 4
    while monotonic() < deadline:
        if idle_expired(database) == expected:
            return
        sleep(.025)
    raise AssertionError(("startup collection", idle_expired(database), expected))


def main():
    with TemporaryDirectory(prefix="reddington-memory-api-") as directory:
        root = Path(directory)
        database = root / "ledger.sqlite"
        authority = root / "authority.json"
        tokens = auth_file(authority)
        with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(authority)}):
            with launch(test_binary(), database, worker_mode="external") as base:
                receipt = authenticated(base, tokens)

            with sqlite3.connect(database) as db:
                db.executemany("INSERT INTO profile_memory VALUES(?,?,?,?,?)", [
                    (f"idle-{profile}", f"note-{key}", MARKER, 10, 20)
                    for profile in range(5) for key in range(32)
                ])
            before = idle_expired(database)
            assert before >= 160

            with launch(test_binary(), database, worker_mode="external") as base:
                await_batch(database, before - 128)
                alpha = signin(base, "alpha", tokens["alpha"])
                call(base, NOTE, token=alpha, status=404)
                assert receipt in call(base, TURNS, token=alpha)
            with launch(test_binary(), database, worker_mode="external"):
                await_batch(database, 0)

        with patch.dict(os.environ):
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
            with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
                call(base, NOTE, method="PUT", payload={"value": MARKER})
                update(base, None, until(now_ms() + 60_000), status=403)
                assert set(call(base, NOTE)) == {"key", "value", "updated_ms"}
    print(json.dumps({
        "synthetic_inputs": True,
        "authenticated_policy": ["owner_profile", "operator", "absolute_retry", "clear_deadline"],
        "refusals": ["other_profile", "unauthenticated", "stale_login", "legacy_policy",
                     "null", "unknown_field", "unknown_mode", "invalid_type", "expired", "above_maximum"],
        "active_legacy_update_preserved_expiry": True,
        "expired_recall_and_delete_status": 404,
        "history_and_idempotent_replay_preserved": True,
        "worker_mode": "external",
        "expired_before_startup": before,
        "first_startup_removed": 128,
        "second_startup_remaining": 0,
    }, indent=2))


if __name__ == "__main__":
    main()
