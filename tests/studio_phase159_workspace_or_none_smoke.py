"""A workflow's steps read its own workspace, or none.

Variables, credential profiles, files, tables, the cache, knowledge and
notifications belong to a workspace, and a step finds its workspace through
its workflow. Where that lookup failed, the default workspace used to stand
in. Checked here against a real server:

* a workflow saved in another workspace reads that workspace's variable;
* a draft that was never saved is previewed with the variables of the
  workspace it is previewed in;
* when the row of a saved workflow cannot be read while its run waits, the
  step does not read the default workspace's variable: the run ends in the
  dead-letter queue and the default workspace's value is nowhere in it.

Nothing in the product removes a workflow's row. The test removes it from
outside, as a damaged database or another program writing to it would.
"""
import json
import sqlite3
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase25_api_smoke import call
from studio_phase60_stop_and_respond_smoke import chain, step, wait_run

OTHER = "p159-other"
THEIRS = "of-default-p159"
MINE = "of-other-p159"


def flow(workflow_id, wait_ms):
    return chain(workflow_id, [
        {"id": "pause", "kind": "wait", "wait_ms": wait_ms},
        {"id": "say", "kind": "transform",
         "transform": {"operation": "template", "template": '{"whose":"{{vars.WHOSE}}"}'}}])


def start(base, workflow_id):
    return call(base, "/api/runs", method="POST", status=202, payload={"workflow_id": workflow_id, "input": {}})["run_id"]


def preview(base, workspace, workflow_id):
    return call(base, "/api/expressions/preview", method="POST", payload={
        "template": "{{vars.WHOSE}}", "workflow_id": workflow_id, "workspace_id": workspace})


def main():
    with TemporaryDirectory() as tmp:
        db = str(Path(tmp) / "workspace.sqlite")
        with launch(test_binary(), db) as base:
            call(base, "/api/workspaces", method="POST", status=201, payload={"id": OTHER, "name": "Other"})
            for workspace, value in (("default", THEIRS), (OTHER, MINE)):
                call(base, f"/api/variables?workspace_id={workspace}", method="POST", status=201,
                     payload={"id": f"whose-{workspace}", "key": "WHOSE", "value": value})
            for workflow_id in ("p159-kept", "p159-unread"):
                call(base, f"/api/workflows?workspace_id={OTHER}", method="POST", status=201,
                     payload={"workflow": flow(workflow_id, 1500), "expected_revision": None})

            # Its own workspace's variable, in a run and in a preview.
            view = wait_run(base, start(base, "p159-kept"))
            assert view["state"] == "succeeded" and step(view, "say")["output"]["whose"] == MINE, view
            assert preview(base, OTHER, "p159-kept")["rendered"] == MINE
            # A mismatched explicit workspace is now rejected rather than silently substituted.
            refused = call(base, "/api/expressions/preview", method="POST", status=400, payload={
                "template": "{{vars.WHOSE}}", "workflow_id": "p159-kept", "workspace_id": "default"})
            assert MINE not in json.dumps(refused) and THEIRS not in json.dumps(refused), refused
            # A draft has no workspace of its own yet: the one it is previewed in.
            assert preview(base, OTHER, "p159-never-saved")["rendered"] == MINE
            assert preview(base, "default", "p159-never-saved")["rendered"] == THEIRS

            # The row cannot be read while the run waits.
            run_id = start(base, "p159-unread")
            time.sleep(0.4)
            with sqlite3.connect(db, timeout=20) as connection:
                connection.execute("PRAGMA foreign_keys=OFF")
                assert connection.execute("DELETE FROM workflows WHERE id='p159-unread'").rowcount == 1
                assert connection.execute("SELECT COUNT(*) FROM revisions WHERE workflow_id='p159-unread'").fetchone()[0] == 1
            view = wait_run(base, run_id, timeout=90)
            assert view["state"] == "dead_letter", view
            said = step(view, "say")
            assert said["state"] != "succeeded" and not said.get("output"), said
            assert THEIRS not in json.dumps(view), "the default workspace's variable is in the run"
            # Nor is it previewed with another workspace's variables.
            refused = call(base, "/api/expressions/preview", method="POST", status=500, payload={
                "template": "{{vars.WHOSE}}", "workflow_id": "p159-unread", "workspace_id": "default"})
            assert THEIRS not in json.dumps(refused), refused
            # The other workflow is as it was.
            view = wait_run(base, start(base, "p159-kept"))
            assert view["state"] == "succeeded" and step(view, "say")["output"]["whose"] == MINE, view
    print(json.dumps({"studio_phase159_workspace_or_none": "passed", "checks": 9}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
