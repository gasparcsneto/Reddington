"""Validate live operator control of run retention through the local Rust API."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from hashlib import sha256
import json
import os
from pathlib import Path
import sqlite3
from tempfile import TemporaryDirectory
from threading import Barrier
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from effects_smoke import sink
from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_api_smoke import wait_run


POLICY = "/api/workflows/retention-fixture/retention"
PREVIEW = POLICY + "/preview"
APPLY = POLICY + "/apply"


def configure(base, operator, expected, age_ms, status=200):
    retention = {"mode": "disabled"} if age_ms is None else {"mode": "after", "age_ms": age_ms}
    return call(base, POLICY, token=operator, method="PUT", status=status,
                payload={"expected_revision": expected, "retention": retention})


def request_json(base, operator, path, *, payload=None, method="POST", confirmation=None):
    headers = {"Authorization": f"Bearer {operator}", "Content-Type": "application/json"}
    if confirmation:
        headers["If-Match"] = f'"{confirmation}"'
    data = json.dumps(payload).encode() if payload is not None else None
    request = Request(base + path, data=data, headers=headers, method=method)
    try:
        response = urlopen(request, timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.headers["Cache-Control"] == "no-store"
        raw = response.read()
        return response.status, json.loads(raw) if raw else None


def apply_request(base, operator, page, path=APPLY, confirmed=True):
    return request_json(base, operator, path, payload=page["plan"],
                        confirmation=page["confirmation"] if confirmed else None)


def apply(base, operator, page, status, *, path=APPLY, confirmation=True):
    actual, receipt = apply_request(base, operator, page, path, confirmation)
    assert actual == status, (actual, status)
    return receipt


def recompute(plan):
    encoded = json.dumps(plan, ensure_ascii=False, separators=(",", ":")).encode()
    return {"plan": plan, "confirmation": sha256(b"reddington.retention-plan-v1:" + encoded).hexdigest()}


def publish(base, operator, identifier):
    call(base, "/api/workflows", token=operator, method="POST", status=201, payload={"workflow": {
        "schema_version": 1, "id": identifier, "name": "Confirm retention",
        "nodes": [{"id": "trigger", "kind": "manual"},
                  {"id": "result", "kind": "set", "fields": {"protected": False}}],
        "edges": [{"from": "trigger", "to": "result"}],
    }})


def run(base, operator, key=None):
    request = {"workflow_id": "retention-fixture", "revision": 1, "input": {"amount": 1.0}}
    if key:
        request["idempotency_key"] = key
    identifier = call(base, "/api/runs", token=operator, method="POST", status=202, payload=request)["run_id"]
    assert wait_run(base, operator, identifier)["state"] == "succeeded"
    return identifier


def age_run(database, identifier, *others):
    with closing(sqlite3.connect(database)) as db, db:
        db.executemany("UPDATE runs SET finished_ms=1 WHERE id=?", ((run_id,) for run_id in (identifier, *others)))


def race(operation, competing):
    barrier = Barrier(2, timeout=5)

    def ready(call):
        barrier.wait()
        return call()

    with ThreadPoolExecutor(2) as executor:
        first = executor.submit(ready, operation)
        second = executor.submit(ready, competing)
        return first.result(), second.result()


def race_replay_or_effect(base, operator, profile, database, operation):
    identifier = run(base, operator)
    age_run(database, identifier)
    page = call(base, PREVIEW, token=operator, method="POST", payload={})
    assert [item["run_id"] for item in page["plan"]["candidates"]] == [identifier]
    if operation == "replay":
        endpoint = f"/api/runs/{identifier}/replay"
        payload, admitted = None, 202
    else:
        turn = call(base, "/api/agents/alpha/retention/turns", token=profile, method="POST",
                    payload={"request_key": "effect", "input": "Controlled retention race"})
        endpoint, admitted = "/api/effects", 200
        payload = {"run_id": identifier, "turn_id": turn["id"], "request_key": "held", "reservation": "held"}
    result, other = race(
        lambda: apply_request(base, operator, page),
        lambda: request_json(base, operator, endpoint, payload=payload),
    )
    assert (result[0], other[0]) in [(201, 410), (409, admitted)], (result, other)
    if other[0] == admitted and operation == "effect":
        assert other[1]["state"] == "awaiting_approval"
    call(base, f"/api/runs/{identifier}", token=operator, status=410 if result[0] == 201 else 200)


def bounded_scope(base, operator, database):
    for identifier in ("pager", "separate"):
        call(base, f"/api/workflows/{identifier}/retention", token=operator, method="PUT",
             payload={"expected_revision": 0, "retention": {"mode": "after", "age_ms": 5000}})
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("""
            WITH RECURSIVE runs_to_seed(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM runs_to_seed WHERE i<17)
            INSERT INTO runs(workflow_id,revision,input,state,created_ms,finished_ms)
            SELECT 'pager',1,'{}','succeeded',1,2 FROM runs_to_seed
        """)
    path = "/api/workflows/pager/retention/preview"
    page = call(base, path, token=operator, method="POST", payload={})
    assert len(page["plan"]["candidates"]) == 16 and page["next"]
    call(base, path.replace("pager", "separate"), token=operator, method="POST",
         payload={"after": page["next"]}, status=409)
    next_page = call(base, path, token=operator, method="POST", payload={"after": page["next"]})
    assert len(next_page["plan"]["candidates"]) == 1 and next_page["next"] is None
    assert page["plan"]["cutoff_ms"] == next_page["plan"]["cutoff_ms"]


def main():
    with TemporaryDirectory(prefix="reddington-run-retention-api-") as directory, patch.dict(os.environ):
        root = Path(directory)
        database, authority = root / "workflow.sqlite", root / "auth.json"
        tokens = auth_file(authority)
        policy, peer_socket = root / "effects.json", root / "peer.sock"
        policy.write_text(json.dumps({"socket": str(peer_socket), "replay_safe": True, "grants": [{
            "profile": "alpha", "workflow": "retention-fixture", "revision": 1,
            "tool": "local.reservation", "compensate": False,
        }]}))
        os.environ.update(REDDINGTON_AUTH_FILE=str(authority), REDDINGTON_EFFECTS_POLICY=str(policy))
        binary = test_binary()
        with sink(peer_socket) as peer, launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            other = signin(base, "alpha", tokens["alpha"])
            publish(base, operator, "retention-fixture")
            publish(base, operator, "separate")
            publish(base, operator, "pager")
            bounded_scope(base, operator, database)
            call(base, POLICY, status=401)
            call(base, POLICY, token=other, status=403)
            configure(base, other, 0, 5000, status=403)
            assert call(base, POLICY, token=operator) == {
                "workflow_id": "retention-fixture", "revision": 0, "age_ms": None,
            }
            call(base, PREVIEW, token=operator, method="POST", payload={}, status=409)
            existing = configure(base, operator, 0, 5000)
            assert (existing["revision"], existing["age_ms"]) == (1, 5000)
            configure(base, operator, 0, 6000, status=409)
            eligible, keyed = run(base, operator), run(base, operator, "duplicate")
            age_run(database, eligible, keyed)
            fabricated = recompute({"workflow_id": "retention-fixture", "policy_revision": 1,
                                    "cutoff_ms": 2, "candidates": [
                {"run_id": eligible, "revision": 1, "state": "succeeded", "finished_ms": 1},
            ]})
            assert "review is missing" in apply(base, operator, fabricated, 409)["message"]
            call(base, PREVIEW, token=other, method="POST", payload={}, status=403)
            page = call(base, PREVIEW, token=operator, method="POST", payload={})
            assert [item["run_id"] for item in page["plan"]["candidates"]] == [eligible]
            assert page["protected"] == 1 and page["confirmation"]
            assert call(base, f"/api/runs/{eligible}", token=operator)["input"] == {"amount": 1.0}
            apply(base, other, page, 403)
            apply(base, operator, page, 400, confirmation=False)
            apply(base, operator, page, 400, path="/api/workflows/separate/retention/apply")
            assert recompute(page["plan"])["confirmation"] == page["confirmation"]
            changed = recompute(page["plan"] | {"cutoff_ms": page["plan"]["cutoff_ms"] - 1})
            assert "review is missing" in apply(base, operator, changed, 409)["message"]
            configure(base, operator, 1, 6000)
            apply(base, operator, page, 409)
            page = call(base, PREVIEW, token=operator, method="POST", payload={})
            call(base, "/api/session", token=operator, method="DELETE")
            apply(base, operator, page, 401)
            operator = signin(base, "operator", tokens["operator"])
            assert "review is missing" in apply(base, operator, page, 409)["message"]
            page = call(base, PREVIEW, token=operator, method="POST", payload={})
            receipt = apply(base, operator, page, 201)
            assert receipt["run_ids"] == [eligible] and not receipt["reused"]
            for suffix in ("", "/events", "/stream"):
                failure = call(base, f"/api/runs/{eligible}{suffix}", token=operator, status=410)
                assert failure["error"] == "run_details_expired"
            call(base, f"/api/runs/{eligible}/replay", token=operator, method="POST", status=410)
            assert call(base, f"/api/runs/{keyed}", token=operator)["state"] == "succeeded"
            summaries = call(base, "/api/workflows/retention-fixture/runs", token=operator)
            assert next(entry for entry in summaries if entry["id"] == eligible)["expired_ms"] == receipt["applied_ms"]
            race_replay_or_effect(base, operator, other, database, "replay")
            race_replay_or_effect(base, operator, other, database, "effect")
            assert not peer.received
            target = run(base, operator)
            age_run(database, target)
            pending = call(base, PREVIEW, token=operator, method="POST", payload={})
            decision, revoked = race(
                lambda: apply_request(base, operator, pending),
                lambda: request_json(base, operator, "/api/session", method="DELETE"),
            )
            assert decision[0] in (201, 401, 403) and revoked[0] == 200, (decision, revoked)
            operator = signin(base, "operator", tokens["operator"])
            call(base, f"/api/runs/{target}", token=operator, status=410 if decision[0] == 201 else 200)
            assert configure(base, operator, 2, None)["age_ms"] is None
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            assert apply(base, operator, page, 200) == receipt | {"reused": True}
            call(base, PREVIEW, token=operator, method="POST", payload={}, status=409)
            assert call(base, f"/api/runs/{keyed}", token=operator)["state"] == "succeeded"
            assert call(base, "/api/workflows/retention-fixture", token=operator)["revision"] == 1
    print(json.dumps({"workflow_run_retention": "passed", "operator_boundary": True,
                      "forged_review_denied": True, "session_bound_review": True,
                      "races": ["replay", "effect", "revocation"], "receipt_after_restart": True, "expired_status": 410}))


if __name__ == "__main__":
    main()
