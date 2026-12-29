"""Persist and find an execution annotation, from both history and workflow chat."""

import json
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
from unittest.mock import patch

from server_harness import launch, test_binary
from studio_phase41_access_roles_smoke import call as authorized, new_member
from studio_phase52_run_ceilings_smoke import call, chain, run_to_end, save
from studio_phase183_thread_title_smoke import thread

EMPTY = {"vote": "none", "tags": [], "note": ""}
SAVED = {"vote": "up", "tags": ["all", "Checked"], "note": "One line\nAnother line"}


def annotation(run):
    return f"/api/runs/{run}/annotation"


def edit(base, run, data, status=200):
    return call(base, annotation(run), method="PATCH", payload=data, status=status)


def ids(base, query):
    return [item["run_id"] for item in call(base, "/api/runs/history?" + query)]


def fixture(base):
    flow = "p192-review"
    save(base, chain(flow, [{"id": "done", "kind": "set", "fields": {"checked": True}}]))
    first = run_to_end(base, flow)
    assert first["state"] == "succeeded"
    one = thread(base, mode="workflow", workflow_id=flow, provider_id=None)
    turn = call(base, f"/api/chat/sessions/{one}/messages", method="POST",
                payload={"content": "Record an execution."})
    return first["id"], turn["assistant"]["run_id"], one, turn["assistant"]["id"]


def queries_and_changes(base, first, second):
    assert call(base, annotation(first)) == EMPTY
    assert edit(base, first, {"vote": "up", "tags": [" all ", "Checked", "checked"],
                              "note": " One line\nAnother line "}) == SAVED
    assert ids(base, "vote=all&tag=all") == [first]
    assert ids(base, "tag=checked&vote=up") == [first]
    assert ids(base, "vote=none") == [second]
    assert ids(base, "tag=all&vote=down") == []
    assert ids(base, f"before={first}&tag=all") == []
    page = call(base, "/api/runs/history?vote=up")
    assert len(page) == 1 and page[0]["annotation"] == SAVED

    edit(base, first, {"vote": "down", "tags": ["bad,tag"], "note": "should not save"}, status=400)
    edit(base, first, {"note": "n" * 1001}, status=400)
    call(base, "/api/runs/history?vote=bad", status=400)
    call(base, annotation(first + second + 5000), status=404)
    assert call(base, annotation(first)) == SAVED
    assert edit(base, second, {"vote": "down", "note": "temporary"})["vote"] == "down"
    assert edit(base, second, EMPTY) == EMPTY


def studio(base, first, second, one, assistant):
    config = {"base": base, "first": first, "second": second, "thread": one, "assistant": assistant}
    subprocess.run(["node", str(Path(__file__).parent / "e2e" / "phase192_run_annotations.cjs")],
                   check=True, timeout=60, env={**os.environ, "REDDINGTON_PHASE192": json.dumps(config)})


def roles(binary, folder, path, first):
    file = folder / "members.json"
    file.touch(mode=0o600)
    members = [(role, *new_member(binary, role, role)) for role in ("owner", "editor", "viewer")]
    file.write_text(json.dumps([entry for _, entry, _ in members]))
    with patch.dict(os.environ, {"REDDINGTON_AUTH_FILE": str(file)}), launch(binary, path) as base:
        def session(role, token):
            return authorized(base, "/api/session", method="POST",
                              payload={"id": role, "token": token})["token"]

        logins = {role: session(role, token) for role, _, token in members}
        authorized(base, annotation(first), status=401)
        assert authorized(base, annotation(first), token=logins["viewer"]) == SAVED
        authorized(base, annotation(first), token=logins["viewer"], method="PATCH",
                   payload={"note": "disallowed"}, status=403)
        changed = authorized(base, annotation(first), token=logins["editor"], method="PATCH",
                             payload={"vote": "down"})
        assert changed == {**SAVED, "vote": "down"}


def main():
    binary = test_binary()
    with TemporaryDirectory() as home, patch.dict(os.environ):
        os.environ.pop("REDDINGTON_AUTH_FILE", None)
        folder = Path(home)
        path = folder / "phase192.sqlite"
        with launch(binary, path) as base:
            first, second, one, assistant = fixture(base)
            if "--browser" in sys.argv:
                studio(base, first, second, one, assistant)
                print(json.dumps({"studio_phase192_run_annotations_browser": "passed"}))
                return
            queries_and_changes(base, first, second)
        with launch(binary, path) as base:
            assert call(base, annotation(first)) == SAVED
            assert ids(base, "tag=all") == [first]
            assert call(base, annotation(second)) == EMPTY
        roles(binary, folder, path, first)
    print(json.dumps({"studio_phase192_run_annotations": "passed",
                      "scope": "local workflow executions without external providers"}))


if __name__ == "__main__":
    main()
