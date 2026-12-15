"""Exercise delivery grants and the same-profile inbox through real authenticated HTTP."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
from time import time_ns
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import call, signin
from profile_goals_api_smoke import fixture
from profile_routine_delivery_runtime_smoke import enroll, wait_until
from profile_routines_supervisor_smoke import OPT_IN, ROOT
from server_harness import launch, test_binary

INBOX = "/api/agents/{profile}/routines/inbox"
GRANT = ROOT + "/{key}/delivery"
FIELDS = {"generation", "policy", "authorized_ms", "revoked_ms", "revocation_reason"}
INBOX_FIELDS = {"id", "routine_key", "scheduled_ms", "kind", "published_ms"}


def update(expected, name, **fields):
    return {"expected_generation": expected, "change": {"command": name} | fields}


def change(base, token, profile, key, expected, name, status=200, **fields):
    return call(base, GRANT.format(profile=profile, key=key), token=token,
                method="POST", status=status, payload=update(expected, name, **fields))


def race_authorization(base, alpha, colleague):
    gate = Barrier(2, timeout=5)

    def request(token, policy):
        path = GRANT.format(profile="alpha", key="review")
        data = json.dumps(update(0, "authorize", policy=policy)).encode()
        candidate = Request(base + path, data=data, method="POST", headers={
            "Authorization": f"Bearer {token}", "Content-Type": "application/json",
        })
        gate.wait()
        try:
            response = urlopen(candidate, timeout=5)
        except HTTPError as failure:
            response = failure
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            return response.status, json.loads(response.read())

    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(request, alpha, "on_time")
        second = pool.submit(request, colleague, "all_occurrences")
        result = dict([first.result(timeout=10), second.result(timeout=10)])
    assert set(result) == {200, 409}
    assert set(result[200]) == FIELDS and result[200]["generation"] == 1
    assert result[409]["error"] == "conflict"
    return result[200]


def exercise_grants(base, tokens):
    inbox = INBOX.format(profile="alpha")
    grant = GRANT.format(profile="alpha", key="review")
    call(base, inbox, status=401)
    call(base, grant, status=401)
    alpha, colleague, beta, operator = [signin(base, name, tokens[name])
                                        for name in ("alpha", "colleague", "beta", "operator")]
    for denied in (operator, beta):
        call(base, inbox, token=denied, status=403)
        call(base, grant, token=denied, status=403)
        call(base, grant, token=denied, method="POST", payload={}, status=403)
    call(base, INBOX.format(profile="%61lpha"), token=beta, status=403)
    call(base, GRANT.format(profile="%61lpha", key="review"), token=beta, status=403)
    call(base, grant, token=alpha, status=404)
    call(base, "/api/agents/alpha/routines/turns", token=alpha)
    anchor = time_ns() // 1_000_000 + 120_000
    for key in ("review", "daily", "quiet"):
        enroll(base, "alpha", alpha, key, anchor)
    enroll(base, "beta", beta, "review", anchor)
    assert call(base, grant, token=alpha) is None
    assert call(base, inbox, token=alpha) == {"items": [], "next_after": None}

    for path in ("?limit=0", "?limit=33", "?after=-1", "?after=9007199254740992",
                 "?after=x", "?after=1&after=2", "?limit=1&limit=2", "?profile=beta"):
        call(base, inbox + path, token=alpha, status=400)
    invalid = change(base, alpha, "alpha", "review", 0, "authorize", status=422,
                     policy="on_time", destination="beta")
    assert invalid == {"error": "invalid_input", "message": "Invalid routine delivery request"}
    call(base, grant, token=alpha, method="POST", status=422,
         payload=update(0, "authorize", policy="on_time") | {"profile": "beta"})
    call(base, grant, token=alpha, method="POST", status=413,
         payload=update(0, "authorize", policy="x" * 2100))
    change(base, alpha, "alpha", "review", 0, "authorize", status=422, policy="free_form")
    change(base, alpha, "alpha", "review", -1, "authorize", status=400, policy="on_time")
    change(base, alpha, "alpha", "review", 0, "revoke", status=400)
    change(base, alpha, "alpha", "review", 1, "revoke", status=422, policy="on_time")

    first = race_authorization(base, alpha, colleague)
    assert call(base, grant, token=alpha) == first
    change(base, alpha, "alpha", "review", 1, "authorize", status=409, policy="on_time")
    change(base, alpha, "alpha", "review", 2, "revoke", status=409)
    revoked = change(base, colleague, "alpha", "review", 1, "revoke")
    assert revoked["revocation_reason"] == "member" and revoked["revoked_ms"] >= revoked["authorized_ms"]
    assert call(base, grant, token=alpha) == revoked
    change(base, alpha, "alpha", "review", 0, "authorize", status=409, policy="on_time")
    second = change(base, alpha, "alpha", "review", 1, "authorize", policy="all_occurrences")
    assert second["generation"] == 2 and second["revoked_ms"] is None

    change(base, alpha, "alpha", "daily", 0, "authorize", policy="on_time")
    change(base, alpha, "alpha", "quiet", 0, "authorize", policy="on_time")
    quiet = change(base, alpha, "alpha", "quiet", 1, "revoke")
    assert quiet["revocation_reason"] == "member"
    own_beta = change(base, beta, "beta", "review", 0, "authorize", policy="on_time")
    assert own_beta["generation"] == 1
    replacement = signin(base, "alpha", tokens["alpha"])
    change(base, alpha, "alpha", "review", 2, "revoke", status=401)
    call(base, inbox, token=alpha, status=401)
    call(base, "/api/session", token=colleague, method="DELETE")
    change(base, colleague, "alpha", "review", 2, "revoke", status=401)
    assert call(base, grant, token=replacement) == second
    return replacement


def prepare_due_times(database):
    # The grant and schedule are created over HTTP. Move only the fixture clocks before startup.
    with closing(sqlite3.connect(database)) as db, db:
        now = time_ns() // 1_000_000
        last_grant = db.execute("SELECT MAX(authorized_ms) FROM profile_routine_delivery_grants").fetchone()[0]
        due = max(now, last_grant) + 10
        entries = (("alpha", "daily"), ("alpha", "review"), ("alpha", "quiet"), ("beta", "review"))
        for index, (profile, key) in enumerate(entries):
            changed = db.execute("""
                UPDATE profile_routines SET anchor_ms=?,next_ms=?
                WHERE profile=? AND routine_key=? AND revision=2 AND enabled=1
            """, (due + index, due + index, profile, key))
            assert changed.rowcount == 1
        return due


def exercise_inbox(base, tokens, previous, due):
    alpha_path = INBOX.format(profile="alpha")
    beta_path = INBOX.format(profile="beta")
    call(base, alpha_path, token=previous, status=401)
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    wait_until(lambda: len(call(base, alpha_path, token=alpha)["items"]) == 2,
               "the real consumer did not publish the two authorized alpha entries")
    wait_until(lambda: len(call(base, beta_path, token=beta)["items"]) == 1,
               "the real consumer did not publish the authorized beta entry")
    first = call(base, alpha_path + "?limit=1", token=alpha)
    assert len(first["items"]) == 1 and first["items"][0]["id"] == first["next_after"]
    second = call(base, alpha_path + f"?after={first['next_after']}&limit=1", token=alpha)
    assert len(second["items"]) == 1 and second["next_after"] is None
    assert call(base, alpha_path + f"?after={second['items'][0]['id']}", token=alpha) == {
        "items": [], "next_after": None,
    }
    combined = first["items"] + second["items"]
    assert [(item["routine_key"], item["scheduled_ms"]) for item in combined] == [
        ("daily", due), ("review", due + 1),
    ]
    beta_items = call(base, beta_path, token=beta)["items"]
    assert [(item["routine_key"], item["scheduled_ms"]) for item in beta_items] == [("review", due + 3)]
    for item in combined + beta_items:
        assert set(item) == INBOX_FIELDS
        assert item["kind"] == "scheduled" and item["published_ms"] >= item["scheduled_ms"]
    call(base, beta_path, token=alpha, status=403)
    assert call(base, GRANT.format(profile="alpha", key="quiet"), token=alpha)["revocation_reason"] == "member"
    revoked = change(base, alpha, "alpha", "review", 2, "revoke")
    assert revoked["revocation_reason"] == "member"
    assert call(base, alpha_path, token=alpha)["items"] == combined


def main():
    with TemporaryDirectory(prefix="reddington-routine-delivery-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        auth = root / "auth.json"
        database = root / "delivery.sqlite"
        tokens = fixture(auth)
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        os.environ.pop(OPT_IN, None)
        with launch(test_binary(), root / "legacy.sqlite", worker_mode="external") as base:
            call(base, INBOX.format(profile="alpha"), status=403)
            call(base, GRANT.format(profile="alpha", key="review"), status=403)
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
        with launch(test_binary(), database, worker_mode="external") as base:
            previous = exercise_grants(base, tokens)
        due = prepare_due_times(database)
        os.environ[OPT_IN] = "alpha,beta"
        with launch(test_binary(), database, worker_mode="external") as base:
            exercise_inbox(base, tokens, previous, due)
        with closing(sqlite3.connect(database)) as db:
            for table in ("workflows", "runs", "agent_turns", "model_turns", "agent_delegations", "effects"):
                assert db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] == 0
    print(json.dumps({"routine_delivery_api": "passed", "checks": [
        "live_profile_scope", "fixed_destination_and_strict_envelopes", "concurrent_generation",
        "revocation_and_regrant", "real_supervisor_to_http_inbox", "bounded_fixed_fields",
        "separate_same_key_profiles", "revocation_preserves_published_history", "no_dispatch",
    ]}))


if __name__ == "__main__":
    main()
