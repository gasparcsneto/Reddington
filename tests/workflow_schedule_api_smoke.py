"""Exercise operator schedule management against the authenticated local runtime."""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Barrier
from time import time_ns
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from workflow_schedule_runtime_smoke import OPT_IN, wait_for, workflow

ROOT = "/api/workflow-schedules"
ITEM = ROOT + "/daily"
COMMANDS = ITEM + "/commands"
REVOCATION = "/api/workflows/scheduled/revisions/1/schedule-revocation"


def definition(anchor, publication=1):
    return {
        "workflow_id": "scheduled", "publication": publication,
        "schedule": {"anchor_ms": anchor, "interval_ms": None, "grace_ms": 60_000},
    }


def draft(key, anchor, publication=1):
    return {"key": key, "definition": definition(anchor, publication)}


def update(revision, action, **fields):
    return {"expected_revision": revision, "change": {"command": action} | fields}


def command(base, token, revision, action, *, item=ITEM, status=200, **fields):
    return call(base, item + "/commands", token=token, method="POST", status=status,
                payload=update(revision, action, **fields))


def enable_concurrently(base, token):
    gate = Barrier(2, timeout=5)

    def enable():
        request = Request(base + COMMANDS, data=json.dumps(update(1, "enable")).encode(), method="POST",
                          headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
        gate.wait()
        try:
            response = urlopen(request, timeout=5)
        except HTTPError as error:
            response = error
        with response:
            assert response.headers["Cache-Control"] == "no-store"
            return response.status, json.loads(response.read())

    with ThreadPoolExecutor(max_workers=2) as pool:
        first, second = pool.submit(enable), pool.submit(enable)
        results = dict([first.result(timeout=8), second.result(timeout=8)])
    assert set(results) == {200, 409}
    assert results[200]["revision"] == 2 and results[200]["enabled"]
    assert results[409]["error"] == "conflict"


def schedule_decisions(base, token, count):
    def poll():
        entries = call(base, ITEM, token=token)["decisions"]
        return entries if len(entries) == count else None

    return wait_for(poll, f"missing decision {count}")


def wait_run(base, token, run_id):
    def poll():
        run = call(base, f"/api/runs/{run_id}", token=token)
        return run if run["state"] == "succeeded" else None

    return wait_for(poll, "the worker did not execute the queued run")


def main():
    with TemporaryDirectory(prefix="reddington-schedule-api-") as directory, patch.dict(os.environ):
        path = Path(directory)
        binary = test_binary()
        database = path / "workflows.sqlite"
        for key in (OPT_IN, "REDDINGTON_ROUTINE_PROFILES", "REDDINGTON_AUTH_FILE"):
            os.environ.pop(key, None)
        with launch(binary, database) as base:
            call(base, ROOT, status=403)
            call(base, ROOT, method="POST", payload={}, status=403)
        authority = path / "auth.json"
        tokens = auth_file(authority)
        os.environ["REDDINGTON_AUTH_FILE"] = str(authority)
        os.environ[OPT_IN] = "local"
        with launch(binary, database) as base:
            operator = signin(base, "operator", tokens["operator"])
            profile = signin(base, "alpha", tokens["alpha"])
            call(base, ROOT, status=401)
            for endpoint in (ROOT, ITEM):
                call(base, endpoint, token=profile, status=403)
            for endpoint in (ROOT, COMMANDS, REVOCATION):
                call(base, endpoint, token=profile, method="POST", payload={}, status=403)
            assert call(base, ROOT, token=operator) == {"items": [], "next_after": None}
            call(base, ITEM, token=operator, status=404)
            for number, value in ((1, 11), (2, 22)):
                payload = {"workflow": workflow(value)}
                if number > 1:
                    payload["expected_revision"] = number - 1
                assert call(base, "/api/workflows", token=operator, method="POST", status=201,
                            payload=payload)["revision"] == number

            anchor = time_ns() // 1_000_000 + 2_500
            credential = "sk-" + "p6q7" * 6
            refused = call(base, ROOT, token=operator, method="POST", status=400,
                           payload=draft(credential, anchor))
            assert "credential-shaped provider keys" in refused["message"], refused
            assert credential[3:] not in json.dumps(refused)
            for key in ("quiet", "daily"):
                created = call(base, ROOT, token=operator, method="POST", status=201,
                               payload=draft(key, anchor))
                assert created["key"] == key and created["revision"] == 1
                assert created["next_ms"] is None and not created["enabled"]
            call(base, ROOT, token=operator, method="POST", status=409, payload=draft("daily", anchor))
            call(base, ROOT, token=operator, method="POST", status=404, payload=draft("unknown", anchor, 3))
            call(base, ROOT, token=operator, method="POST", status=422,
                 payload=draft("malformed", anchor) | {"actor_ref": "ignored"})
            call(base, COMMANDS, token=operator, method="POST", status=422,
                 payload={"change": {"command": "enable"}})
            call(base, COMMANDS, token=operator, method="POST", status=422,
                 payload=update(1, "enable", extra=True))
            for endpoint, query in ((ROOT, "limit=0"), (ROOT, "limit=33"), (ROOT, "after=bad%20cursor"),
                                    (ITEM, "after=x"), (ITEM, "limit=1&limit=2"), (ITEM, "foo=1")):
                call(base, endpoint + "?" + query, token=operator, status=400)
            first = call(base, ROOT + "?limit=1", token=operator)
            assert [item["key"] for item in first["items"]] == ["daily"] and first["next_after"] == "daily"
            second = call(base, ROOT + "?limit=1&after=daily", token=operator)
            assert [item["key"] for item in second["items"]] == ["quiet"] and second["next_after"] is None

            quiet = ROOT + "/quiet"
            command(base, operator, 1, "enable", item=quiet)
            assert not command(base, operator, 2, "pause", item=quiet)["enabled"]
            enable_concurrently(base, operator)
            command(base, operator, 2, "replace", status=409, definition=definition(anchor, 2))
            admitted, = schedule_decisions(base, operator, 1)
            assert admitted["first_ms"] == anchor and admitted["outcome"] == "scheduled"
            pinned = wait_run(base, operator, admitted["run_id"])
            assert pinned["revision"] == 1 and pinned["output"]["result"]["value"] == 11
            assert call(base, quiet, token=operator)["decisions"] == []

            revision = command(base, operator, 2, "pause")["revision"]
            next_anchor = time_ns() // 1_000_000 + 2_000
            changed = command(base, operator, revision, "replace", definition=definition(next_anchor))
            assert changed["revision"] == revision + 1 and changed["next_ms"] is None
            assert command(base, operator, changed["revision"], "enable")["next_ms"] == next_anchor
            call(base, REVOCATION, token=operator, method="POST", status=204)
            call(base, REVOCATION, token=operator, method="POST", status=409)
            schedule_decisions(base, operator, 2)
            first = call(base, ITEM + "?limit=1", token=operator)
            assert first["schedule"]["publication_revoked"] and first["schedule"]["next_ms"] is None
            assert first["next_after"] == anchor and first["decisions"] == [admitted]
            second = call(base, ITEM + f"?limit=1&after={anchor}", token=operator)
            revoked, = second["decisions"]
            assert second["next_after"] is None and revoked["first_ms"] == next_anchor
            assert revoked["outcome"] == "revoked" and revoked["run_id"] is None
            assert "actor_ref" not in first["schedule"] and "actor_ref" not in revoked

            manual = call(base, "/api/runs", token=operator, method="POST", status=202,
                          payload={"workflow_id": "scheduled", "revision": 1})
            assert wait_run(base, operator, manual["run_id"])["revision"] == 1
            call(base, "/api/session", token=operator, method="DELETE")
            call(base, ITEM, token=operator, status=401)
            call(base, COMMANDS, token=operator, method="POST", payload=update(5, "pause"), status=401)
        with launch(binary, database) as base:
            resumed = signin(base, "operator", tokens["operator"])
            assert call(base, ITEM, token=resumed)["decisions"] == [admitted, revoked]
    print(json.dumps({"workflow_schedule_api": "passed", "checks": [
        "operator_login_and_signout", "profile_and_unconfigured_scope_denied", "strict_http_inputs",
        "bounded_catalog_and_history_pages", "concurrent_revision_conflict", "pause_prevents_admission",
        "revision_pinned_real_run", "revocation_prevents_only_scheduled_admission", "persisted_decisions",
    ]}))


if __name__ == "__main__":
    main()
