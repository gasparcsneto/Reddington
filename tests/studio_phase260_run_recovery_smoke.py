"""L0/L1 fixture: one Chat run across disconnect, restart and timed wait."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing, contextmanager
import json
import os
from pathlib import Path
import sqlite3
import subprocess
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from identity_smoke import call, signin
from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import chain, transform
from studio_phase175_wait_resume_smoke import after, ended, pause, sleeping, start
from studio_phase237_workflow_drafts_smoke import setup_authority

SPACE = "recovery-lab"
OTHER = "another-lab"
WORKFLOW = "recovery-fixture"
PROMPT = "synthetic durable input"


def scope(space=SPACE):
    return f"?workspace_id={space}"


@contextmanager
def listen(base, path, login, *, body=None, cursor=None, status=200):
    headers = {"Authorization": f"Bearer {login}", "Accept": "text/event-stream"}
    if cursor is not None:
        headers["Last-Event-ID"] = str(cursor)
    if body is not None:
        headers["Content-Type"] = "application/json"
    request = Request(base + path, None if body is None else json.dumps(body).encode(), headers)
    try:
        response = urlopen(request, timeout=12)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        yield response


def frames(response):
    event = {}
    for raw in response:
        line = raw.decode().rstrip("\r\n")
        if not line:
            if "data" in event:
                yield event
            event = {}
        elif line.startswith(("event:", "id:", "data:")):
            key, _, value = line.partition(":")
            event[key] = value.lstrip()


def send_and_disconnect(base, chat, login, prompt=PROMPT):
    with listen(base, f"/api/chat/sessions/{chat}/messages/stream", login,
                body={"content": prompt}) as response:
        for frame in frames(response):
            if frame.get("event") == "run":
                data = json.loads(frame["data"])
                assert data["detachable"] is True, data
                return data["run_id"]
    raise AssertionError("the Chat stream never announced its run")


def diagnose(base, run, login, space=SPACE, status=200):
    return call(base, f"/api/runs/{run}/diagnostics" + scope(space), token=login, status=status)


def resume(base, run, login, space=SPACE, status=200):
    return call(base, f"/api/runs/{run}/waits/pause/resume" + scope(space),
                token=login, method="POST", status=status)


def stored_cursor(base, run, login):
    with listen(base, f"/api/runs/{run}/events/stream" + scope(), login) as response:
        for frame in frames(response):
            if json.loads(frame["data"]).get("kind") == "step.wait_armed":
                return int(frame["id"])
    raise AssertionError("the persisted wait cursor never appeared")


def replay_events(base, run, login, cursor=None):
    with listen(base, f"/api/runs/{run}/events/stream" + scope(), login, cursor=cursor) as response:
        retained = list(frames(response))
    sequence = [int(event["id"]) for event in retained if "id" in event]
    assert sequence == sorted(set(sequence)), sequence
    for event in retained:
        if "id" in event:
            data = json.loads(event["data"])
            assert data["run_id"] == run and data["sequence"] == int(event["id"]), data
    return sequence, retained


def fixture(base, owner):
    for space in (SPACE, OTHER):
        call(base, "/api/workspaces", token=owner, method="POST", status=201,
             payload={"id": space, "name": space})
    call(base, "/api/workflows" + scope(), token=owner, method="POST", status=201,
         payload={"workflow": chain(WORKFLOW, [pause(), after()], schema=32)})
    return call(base, "/api/chat/sessions", token=owner, method="POST", status=201,
                payload={"workspace_id": SPACE, "mode": "workflow",
                         "workflow_id": WORKFLOW, "title": "Durable fixture"})["id"]


def submit_replay(base, run, login, key, status=200):
    path = f"/api/runs/{run}/diagnostics/replay" + scope()
    request = Request(base + path, method="POST", headers={
        "Authorization": f"Bearer {login}", "Idempotency-Key": key,
    })
    try:
        response = urlopen(request, timeout=15)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        return json.load(response)


def browser_lab(base, auth, password, chat, first, database):
    failing = "recovery-refusal"
    call(base, "/api/workflows" + scope(), token=auth, method="POST", status=201,
         payload={"workflow": chain(failing, [transform("fail", operation="stop_error",
                                                       template="Synthetic failure")], schema=32)})
    receipt_run = start(base, failing, {"source": "synthetic"}, auth)
    assert ended(base, receipt_run, auth)["state"] == "dead_letter"
    # A receipt is a database fixture. No external service is contacted.
    with closing(sqlite3.connect(database)) as db, db:
        db.execute("""
            INSERT INTO workflow_dispatch_receipts(operation_id,run_id,node_id,workflow_id,workspace_id,
                revision,epoch,attempt,position,tool,state,started_ms)
            VALUES('diagnostic-block',?,'fail',?,?,1,1,1,1,'http_request','indeterminate',1)
        """, (receipt_run, failing, SPACE))
    assert diagnose(base, receipt_run, auth)["replay"]["reason"] == "effects_need_reconciliation"
    submit_replay(base, receipt_run, auth, "guarded-intent", 409)
    wait_run = start(base, WORKFLOW, {"source": "browser wait"}, auth)
    sleeping(base, wait_run, token=auth)
    specs = {"base": base, "auth": password, "thread": chat, "run": first,
             "receipt_run": receipt_run, "workspace": SPACE, "wait_run": wait_run}
    subprocess.run(["node", "tests/e2e/studio_l01_run_diagnostics.cjs"], check=True,
                   env={**os.environ, "REDDINGTON_L01_BROWSER": json.dumps(specs)})

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with TemporaryDirectory() as folder, patch.dict(os.environ):
        root = Path(folder)
        auth = root / "members.json"
        actors = setup_authority(auth)
        database = root / "studio.sqlite"
        binary = test_binary()
        os.environ["REDDINGTON_AUTH_FILE"] = str(auth)

        with launch(binary, database) as base:
            owner = signin(base, "operator", actors["operator"])
            chat = fixture(base, owner)
            first = send_and_disconnect(base, chat, owner)
            held = sleeping(base, first, token=owner)
            assert held["revision"] == 1 and held["input"]["prompt"] == PROMPT, held
            before = stored_cursor(base, first, owner)
            diagnosis = diagnose(base, first, owner)
            assert diagnosis["run_id"] == first and diagnosis["revision"] == 1, diagnosis
            assert diagnosis["waiting"] is True and diagnosis["state"] == "running", diagnosis
            assert diagnosis["replay"]["eligible"] is False, diagnosis

        with launch(binary, database) as base:
            owner = signin(base, "operator", actors["operator"])
            editor = signin(base, "editor", actors["editor"])
            viewer = signin(base, "reader", actors["reader"])
            thread = call(base, f"/api/chat/sessions/{chat}", token=owner)
            anchor = next(message for message in thread["messages"] if message["role"] == "user")
            assert anchor["workflow_run_id"] == first, anchor
            call(base, f"/api/chat/sessions/{chat}/undo", token=owner, method="POST", status=409,
                 payload={"message_id": anchor["id"]})
            call(base, f"/api/chat/sessions/{chat}", token=owner, method="DELETE", status=409)
            call(base, f"/api/chat/sessions/{chat}", token=owner, method="PATCH", status=409,
                 payload={"mode": "direct_model", "workflow_id": ""})
            assert diagnose(base, first, viewer)["waiting"]
            diagnose(base, first, owner, OTHER, 404)
            for path in (f"/api/workflows/{WORKFLOW}", f"/api/runs/{first}",
                         f"/api/runs/{first}/events", f"/api/runs/{first}/timeline"):
                call(base, path + scope(OTHER), token=owner, status=404)
            with listen(base, f"/api/runs/{first}/events/stream" + scope(OTHER), owner, status=404):
                pass
            with listen(base, f"/api/runs/{first}/events/stream" + scope(), owner, cursor="bad", status=400):
                pass
            resume(base, first, owner, OTHER, 404)
            resume(base, first, viewer, status=403)
            resume(base, first, editor)
            resume(base, first, editor, status=409)
            final = ended(base, first, owner)
            assert final["output"]["after"]["prompt"] == PROMPT, final
            assert final["output"]["after"]["after"] is True
            remaining, _ = replay_events(base, first, owner, before)
            assert remaining and min(remaining) > before

            second = send_and_disconnect(base, chat, owner, "cancel this wait")
            sleeping(base, second, token=owner)
            other_cursor = stored_cursor(base, second, owner)
            restored, frames_after_gap = replay_events(base, first, owner, other_cursor)
            assert frames_after_gap[0]["event"] == "cursor_gap" and "id" not in frames_after_gap[0]
            assert restored and min(restored) <= before
            path = f"/api/runs/{second}/diagnostics/cancel"
            call(base, path + scope(OTHER), token=owner, method="POST", status=404)
            call(base, path + scope(), token=viewer, method="POST", status=403)
            cancelled = call(base, path + scope(), token=editor, method="POST")
            assert cancelled["state"] == "cancelled", cancelled
            resume(base, second, editor, status=409)
            assert ended(base, second, owner)["output"] == {}

            submit_replay(base, first, viewer, "same-intent", 403)
            with ThreadPoolExecutor(max_workers=2) as pool:
                responses = list(pool.map(lambda _: submit_replay(base, first, owner, "same-intent"), range(2)))
            replay = responses[0]["run_id"]
            assert responses[1]["run_id"] == replay != first, responses
            copy = sleeping(base, replay, token=owner)
            assert copy["revision"] == 1 and copy["replay_of"] == first and copy["input"] == held["input"], copy
            if args.browser:
                browser_lab(base, owner, actors["operator"], chat, first, database)

        with launch(binary, database) as base:
            owner = signin(base, "operator", actors["operator"])
            assert submit_replay(base, first, owner, "same-intent")["run_id"] == replay
    print("Phase 260 recovery: disconnect, restart, cursor, scope, cancellation and replay intent verified")


if __name__ == "__main__":
    main()
