"""A wait is ended before its time by a call.

A `wait` step that is waiting carries on when `POST
/api/runs/{id}/waits/{node_id}/resume` is called: it hands on what it was
given and, beside it, `resumed` with the call's body. Only a wait that is
waiting can be ended, and only once; an editor's sign-in is needed when the
Studio has members. n8n's Wait that resumed on a webhook call becomes such
a wait. The "Resume now" offer in the page's event list is drawn by the
browser and is not exercised here.
"""
import json
import os
import sqlite3
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase107_api_keys_smoke import cli
from studio_phase52_run_ceilings_smoke import chain, step

CHECKS = 0
LONG = 600_000  # ten minutes: a run that ends in seconds did not wait it out


def check(condition, detail=None):
    global CHECKS
    assert condition, detail
    CHECKS += 1


def send(base, path, *, method="GET", payload=None, raw=None, token=None):
    """One call: `(status, body)`, the body as JSON where it is JSON."""
    body = raw if raw is not None else None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=40)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        try:
            return response.status, json.loads(data) if data else None
        except json.JSONDecodeError:
            return response.status, data.decode(errors="replace")


def call(base, path, *, status=200, **more):
    seen, body = send(base, path, **more)
    assert seen == status, (path, seen, status, body)
    return body


def resume(base, run_id, node="pause", **more):
    return send(base, f"/api/runs/{run_id}/waits/{node}/resume", method="POST", **more)


def pause(node_id="pause", wait_ms=LONG):
    return {"id": node_id, "kind": "wait", "wait_ms": wait_ms}


def after(node_id="after"):
    return {"id": node_id, "kind": "set", "fields": {node_id: True}}


def save(base, workflow, token=None, expected_revision=None):
    return call(base, "/api/workflows", method="POST", status=201, token=token,
                payload={"workflow": workflow, "expected_revision": expected_revision})


def start(base, workflow_id, given=None, token=None):
    return call(base, "/api/runs", method="POST", status=202, token=token,
                payload={"workflow_id": workflow_id, "input": given or {}})["run_id"]


def sleeping(base, run_id, node="pause", token=None, within=20):
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}", token=token)
        if step(run, node)["state"] == "sleeping":
            return run
        time.sleep(0.03)
    raise AssertionError(("the wait never began", run_id, node, run))


def ended(base, run_id, token=None, within=20):
    began = time.monotonic()
    while time.monotonic() - began < within:
        run = call(base, f"/api/runs/{run_id}", token=token)
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.03)
    raise AssertionError(("run did not end", run_id, run))


def kinds(base, run_id, node, token=None):
    return [event["kind"] for event in call(base, f"/api/runs/{run_id}/events", token=token) if event.get("node_id") == node]


def a_call_ends_a_wait_and_hands_its_body_on(base):
    save(base, chain("p175-hold", [pause(), after()]))
    run_id = start(base, "p175-hold", {"order": 7})
    held = sleeping(base, run_id)
    check(held["state"] == "running" and step(held, "after")["state"] == "waiting", held)
    check(step(held, "pause")["timer_state"] == "pending")
    wake = step(held, "pause")["wake_ms"]
    began = time.time() * 1000
    status, view = resume(base, run_id, payload={"paid": True, "amount": 12.5, "lines": [1, 2]})
    check(status == 200 and view["id"] == run_id, (status, view))
    waited = step(view, "pause")
    check(waited["state"] == "succeeded" and waited["timer_state"] == "resumed", waited)
    told = waited["output"]["resumed"]
    check(told["by"] == "call" and told["body"] == {"paid": True, "amount": 12.5, "lines": [1, 2]}, told)
    check(began - 2000 <= told["at_ms"] <= time.time() * 1000 + 2000 and told["at_ms"] < wake - LONG // 2, (told, wake))
    check(waited["output"]["order"] == 7, waited)
    run = ended(base, run_id)
    check(run["state"] == "succeeded", run)
    # The next step ran, and was handed the same.
    check(step(run, "after")["output"]["after"] is True)
    check(step(run, "after")["output"]["resumed"]["body"]["paid"] is True)
    check(step(run, "after")["output"]["order"] == 7)
    check(run["output"]["after"]["resumed"]["by"] == "call", run["output"])
    check(kinds(base, run_id, "pause") == ["step.claimed", "step.wait_armed", "step.wait_resumed", "step.succeeded"],
          kinds(base, run_id, "pause"))
    events = call(base, f"/api/runs/{run_id}/events")
    resumed = next(event for event in events if event["kind"] == "step.wait_resumed")
    armed = next(event for event in events if event["kind"] == "step.wait_armed")
    check(resumed["wake_ms"] == armed["wake_ms"] == wake and resumed["time_ms"] == told["at_ms"], (resumed, armed))
    check(not any(event["kind"] == "step.wait_elapsed" for event in events))


def what_a_call_may_send(base):
    save(base, chain("p175-bodies", [pause(), after()]))
    # Nothing at all, and every kind of JSON, is handed on as it came.
    for label, more, kept in [
        ("no body", {}, None),
        ("an empty body", {"raw": b""}, None),
        ("only spaces", {"raw": b" \n\t "}, None),
        ("null", {"raw": b"null"}, None),
        ("an object", {"payload": {"a": {"b": [1, {"c": None}]}}}, {"a": {"b": [1, {"c": None}]}}),
        ("a list", {"payload": [1, "two", 3.5]}, [1, "two", 3.5]),
        ("a text", {"payload": "go on"}, "go on"),
        ("a number", {"payload": 42}, 42),
        ("false", {"payload": False}, False),
    ]:
        run_id = start(base, "p175-bodies", {"case": label})
        sleeping(base, run_id)
        status, view = resume(base, run_id, **more)
        check(status == 200, (label, status, view))
        told = step(view, "pause")["output"]["resumed"]
        check(told["by"] == "call" and "body" in told and told["body"] == kept and type(told["body"]) is type(kept), (label, told))
        check(ended(base, run_id)["state"] == "succeeded", label)


def a_call_that_is_refused_changes_nothing(base):
    save(base, chain("p175-refused", [pause(), after()]))
    run_id = start(base, "p175-refused")
    sleeping(base, run_id)
    before = call(base, f"/api/runs/{run_id}/events")

    def unchanged(label):
        run = call(base, f"/api/runs/{run_id}")
        check(run["state"] == "running" and step(run, "pause")["state"] == "sleeping"
              and step(run, "pause")["timer_state"] == "pending" and step(run, "after")["state"] == "waiting", (label, run))
        check(call(base, f"/api/runs/{run_id}/events") == before, label)

    for label, raw in [("cut short", b"{"), ("not JSON", b"go on"), ("two values", b"{} {}"), ("a bare word", b"yes")]:
        status, body = resume(base, run_id, raw=raw)
        check(status == 400 and body["error"] == "invalid_input" and "JSON" in body["message"], (label, status, body))
        unchanged(label)
    # More than 64 KiB is not read.
    status, _ = resume(base, run_id, payload={"blob": "x" * 70_000})
    check(status == 413, status)
    unchanged("too large")
    # Just under the limit is taken: shown on another run below.
    for label, target, expected in [
        ("the trigger", (run_id, "trigger"), 409),
        ("a step not reached", (run_id, "after"), 409),
        ("no such step", (run_id, "nowhere"), 409),
        ("no such run", (987_654, "pause"), 404),
        ("not an id", (run_id, "not%20an%20id"), 400),
    ]:
        status, body = resume(base, *target, payload={})
        check(status == expected, (label, status, body))
        unchanged(label)
    status, _ = send(base, f"/api/runs/{run_id}/waits/pause/resume")
    check(status == 405, status)
    unchanged("a GET")
    status, _ = send(base, "/api/runs/not-a-number/waits/pause/resume", method="POST", payload={})
    check(status == 400, status)
    # Still there to be ended, with a body just under the limit.
    large = {"blob": "x" * 60_000}
    status, view = resume(base, run_id, payload=large)
    check(status == 200 and step(view, "pause")["output"]["resumed"]["body"] == large, status)
    check(ended(base, run_id)["state"] == "succeeded")


def a_wait_is_ended_once(base):
    save(base, chain("p175-once", [pause(), after()]))
    run_id = start(base, "p175-once")
    sleeping(base, run_id)
    with ThreadPoolExecutor(max_workers=8) as pool:
        answers = list(pool.map(lambda n: resume(base, run_id, payload={"caller": n}), range(8)))
    statuses = sorted(status for status, _ in answers)
    check(statuses == [200] + [409] * 7, statuses)
    winner = next(view for status, view in answers if status == 200)
    refused = [body for status, body in answers if status == 409]
    check(all(body["error"] == "conflict" and "not waiting" in body["message"] for body in refused), refused)
    run = ended(base, run_id)
    check(run["state"] == "succeeded")
    # One caller's body, the same one everywhere; the next step ran once.
    caller = step(winner, "pause")["output"]["resumed"]["body"]["caller"]
    check(step(run, "after")["output"]["resumed"]["body"] == {"caller": caller}, run)
    check(kinds(base, run_id, "pause").count("step.wait_resumed") == 1)
    check(kinds(base, run_id, "after") == ["step.claimed", "step.succeeded"], kinds(base, run_id, "after"))
    # A call after the run is over.
    status, body = resume(base, run_id, payload={"late": True})
    check(status == 409 and body["error"] == "conflict", (status, body))
    check(step(call(base, f"/api/runs/{run_id}"), "after")["output"]["resumed"]["body"] == {"caller": caller})


def a_wait_that_ended_another_way_is_not_ended_by_a_call(base):
    # Its own time came.
    save(base, chain("p175-short", [pause(wait_ms=300), after()]))
    run_id = start(base, "p175-short", {"order": 9})
    run = ended(base, run_id)
    check(run["state"] == "succeeded" and "resumed" not in step(run, "pause")["output"], run)
    check(step(run, "pause")["timer_state"] == "resumed")
    check(kinds(base, run_id, "pause") == ["step.claimed", "step.wait_armed", "step.wait_elapsed", "step.succeeded"])
    status, body = resume(base, run_id, payload={"late": True})
    check(status == 409, (status, body))
    check("resumed" not in call(base, f"/api/runs/{run_id}")["output"]["after"])
    # The run was cancelled while it waited.
    save(base, chain("p175-cancelled", [pause(), after()]))
    run_id = start(base, "p175-cancelled")
    sleeping(base, run_id)
    check(call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})["state"] == "cancelled")
    status, body = resume(base, run_id, payload={})
    check(status == 409 and body["error"] == "conflict", (status, body))
    run = call(base, f"/api/runs/{run_id}")
    check(run["state"] == "cancelled" and step(run, "pause")["state"] == "cancelled" and step(run, "after")["state"] == "cancelled", run)
    check(step(run, "pause")["timer_state"] == "cancelled")
    time.sleep(0.4)
    check(call(base, f"/api/runs/{run_id}")["state"] == "cancelled")


def one_wait_of_two_is_ended(base):
    save(base, chain("p175-two", [pause("first"), after("between"), pause("second"), after("last")]))
    run_id = start(base, "p175-two", {"order": 3})
    sleeping(base, run_id, "first")
    # The second has not begun: it cannot be ended ahead of time.
    status, _ = resume(base, run_id, "second", payload={})
    check(status == 409, status)
    status, _ = resume(base, run_id, "first", payload={"step": 1})
    check(status == 200, status)
    held = sleeping(base, run_id, "second")
    check(held["state"] == "running" and step(held, "between")["state"] == "succeeded" and step(held, "last")["state"] == "waiting", held)
    # The first is over: a call for it does not end the second.
    status, _ = resume(base, run_id, "first", payload={"step": "again"})
    check(status == 409, status)
    check(step(call(base, f"/api/runs/{run_id}"), "second")["state"] == "sleeping")
    status, view = resume(base, run_id, "second", payload={"step": 2})
    check(status == 200, status)
    run = ended(base, run_id)
    check(run["state"] == "succeeded", run)
    # Each step saw the call that ended the wait before it.
    check(step(run, "between")["output"]["resumed"]["body"] == {"step": 1})
    check(step(run, "last")["output"]["resumed"]["body"] == {"step": 2})
    check(step(run, "last")["output"]["between"] is True and step(run, "last")["output"]["order"] == 3)
    # Another run of the same workflow was not touched.
    other = start(base, "p175-two")
    sleeping(base, other, "first")
    status, _ = resume(base, run_id, "first", payload={})
    check(status == 409, status)
    check(step(call(base, f"/api/runs/{other}"), "first")["state"] == "sleeping")
    call(base, f"/api/runs/{other}/cancel", method="POST", payload={})


def a_wait_beside_a_form_that_is_open_is_ended_after_the_answer(base):
    # While the run waits on a person in another branch it is not `running`:
    # the wait's own time would not end it then, and a call does not either.
    workflow = {"schema_version": 26, "id": "p175-beside", "name": "p175-beside", "permission_mode": "full_access", "nodes": [
        {"id": "trigger", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
        {"id": "ask", "kind": "human_input", "human_input": {"title": "Go on?", "instructions": "Say.", "fields": [
            {"key": "word", "label": "Word", "field_type": "text"}]}},
        pause(), after()],
        "edges": [{"from": "trigger", "from_port": "main", "to": "ask", "to_port": "main"},
                  {"from": "trigger", "from_port": "main", "to": "pause", "to_port": "main"},
                  {"from": "pause", "from_port": "main", "to": "after", "to_port": "main"}]}
    save(base, workflow)
    run_id = start(base, "p175-beside")
    began = time.monotonic()
    while True:
        run = call(base, f"/api/runs/{run_id}")
        if step(run, "ask")["state"] == "waiting_human" and step(run, "pause")["state"] == "sleeping":
            break
        assert time.monotonic() - began < 20, run
        time.sleep(0.03)
    check(run["state"] == "waiting_human", run["state"])
    status, body = resume(base, run_id, payload={"early": True})
    check(status == 409 and "its run is not running" in body["message"], (status, body))
    check(step(call(base, f"/api/runs/{run_id}"), "pause")["state"] == "sleeping")
    task = next(task for task in call(base, "/api/human-tasks?status=pending") if task["run_id"] == run_id)
    call(base, f"/api/human-tasks/{task['id']}/respond", method="POST", payload={"decision": "submit", "values": {"word": "yes"}})
    check(call(base, f"/api/runs/{run_id}")["state"] == "running")
    status, _ = resume(base, run_id, payload={"early": False})
    check(status == 200, status)
    run = ended(base, run_id)
    check(run["state"] == "succeeded" and step(run, "after")["output"]["resumed"]["body"] == {"early": False}, run)


def a_secret_in_the_body_is_not_kept(base, database):
    save(base, chain("p175-secret", [pause(), after()]))
    run_id = start(base, "p175-secret")
    sleeping(base, run_id)
    # Built here so that the repository holds no key-shaped text.
    key = "sk-" + "a1B2c3D4" * 5
    status, view = resume(base, run_id, payload={"note": f"use {key} for it", "token": key, "n": 2})
    check(status == 200, status)
    check(key not in json.dumps(view), view)
    run = ended(base, run_id)
    check(run["state"] == "succeeded" and key not in json.dumps(run), run)
    check(step(run, "pause")["output"]["resumed"]["body"]["n"] == 2)
    check(key not in json.dumps(call(base, f"/api/runs/{run_id}/events")))
    check(key.encode() not in Path(database).read_bytes())
    for extra in ("-wal",):
        side = Path(str(database) + extra)
        if side.exists():
            check(key.encode() not in side.read_bytes())


def an_n8n_wait_for_a_call_is_converted_and_ended_by_one(base):
    def node(kind, name, parameters):
        return {"name": name, "type": f"n8n-nodes-base.{kind}", "typeVersion": 1, "position": [0, 0], "parameters": parameters}
    export = {"name": "Payment", "nodes": [
        node("manualTrigger", "Start", {}),
        node("wait", "Wait for payment", {"resume": "webhook", "limitWaitTime": True, "resumeAmount": 2, "resumeUnit": "minutes"}),
        node("wait", "Wait for shipping", {"resume": "webhook"}),
        node("set", "Done", {"values": {"boolean": [{"name": "done", "value": True}]}})],
        "connections": {"Start": {"main": [[{"node": "Wait for payment", "type": "main", "index": 0}]]},
                        "Wait for payment": {"main": [[{"node": "Wait for shipping", "type": "main", "index": 0}]]},
                        "Wait for shipping": {"main": [[{"node": "Done", "type": "main", "index": 0}]]}}}
    saved = call(base, "/api/integrations/n8n/convert", method="POST",
                 payload={"workflow": export, "save": True, "workflow_id": "p175-payment"})
    report = saved["report"]
    check(report["valid"] is True and saved["saved"]["workflow_id"] == "p175-payment", report)
    nodes = {item["id"]: item for item in saved["workflow"]["nodes"]}
    check((nodes["wait-for-payment"]["kind"], nodes["wait-for-payment"]["wait_ms"]) == ("wait", 120_000), nodes["wait-for-payment"])
    check(nodes["wait-for-shipping"]["wait_ms"] == 86_400_000, nodes["wait-for-shipping"])
    reasons = {}
    for item in report["pending"]:
        reasons.setdefault(item["node"], []).append(item["reason"])
    check(any("/api/runs/{run}/waits/{this node's id}/resume" in reason and "not n8n's resume URL" in reason
              for reason in reasons["Wait for payment"]), reasons)
    check(not any("24 hours" in reason for reason in reasons["Wait for payment"]), reasons)
    check(any("24 hours" in reason for reason in reasons["Wait for shipping"]), reasons)
    check(not any("human_input" in reason for reasons_of in reasons.values() for reason in reasons_of), reasons)
    # The converted workflow runs, and each wait is ended by a call. A
    # converted workflow is saved in plan mode: it is let run first.
    workflow = call(base, "/api/workflows/p175-payment")["workflow"]
    workflow["permission_mode"] = "full_access"
    save(base, workflow, expected_revision=1)
    run_id = start(base, "p175-payment", {"order": 11})
    sleeping(base, run_id, "wait-for-payment")
    check(resume(base, run_id, "wait-for-payment", payload={"paid": True})[0] == 200)
    sleeping(base, run_id, "wait-for-shipping")
    check(resume(base, run_id, "wait-for-shipping", payload={"carrier": "post"})[0] == 200)
    run = ended(base, run_id)
    check(run["state"] == "succeeded", run)
    check(step(run, "wait-for-payment")["output"]["resumed"]["body"] == {"paid": True})
    check(step(run, "wait-for-shipping")["output"]["resumed"]["body"] == {"carrier": "post"})
    check(step(run, "wait-for-shipping")["output"]["order"] == 11)


def a_separate_worker_carries_on_after_the_call(binary, tmp):
    database = Path(tmp) / "external.sqlite"
    with launch(binary, database, worker_mode="external") as base:
        save(base, chain("p175-external", [pause(), after()]))
        run_id = start(base, "p175-external", {"order": 5})
        with launch(binary, database, command=("worker",), worker_mode="external"):
            sleeping(base, run_id)
            status, view = resume(base, run_id, payload={"from": "the server"})
            check(status == 200 and step(view, "pause")["state"] == "succeeded", (status, view))
            run = ended(base, run_id)
            check(run["state"] == "succeeded" and step(run, "after")["output"]["resumed"]["body"] == {"from": "the server"}, run)
            check(kinds(base, run_id, "after") == ["step.claimed", "step.succeeded"])


def a_call_after_the_waits_time_is_refused_while_no_worker_runs(binary, tmp):
    """The worker is gone when the wait's time comes. A call then finds the
    timer still pending, and is refused all the same: the time wins, and the
    wait ends by it, once, when a worker is back."""
    database = Path(tmp) / "late.sqlite"
    with launch(binary, database, worker_mode="external") as base:
        save(base, chain("p175-late", [pause(wait_ms=6000), after()]))
        run_id = start(base, "p175-late", {"order": 9})
        with launch(binary, database, command=("worker",), worker_mode="external"):
            held = sleeping(base, run_id)
        wake = step(held, "pause")["wake_ms"]
        # The worker stopped before the wait's time: nothing ends the wait now.
        check(time.time() * 1000 < wake - 500, ("the worker took too long to stop", wake))
        time.sleep(max(0.0, wake / 1000 - time.time()) + 0.4)
        late = call(base, f"/api/runs/{run_id}")
        check(late["state"] == "running" and step(late, "pause")["state"] == "sleeping"
              and step(late, "pause")["timer_state"] == "pending", late)
        events = call(base, f"/api/runs/{run_id}/events")
        for body in ({"came_after": True}, None, {"came_after": "again"}):
            status, refused = resume(base, run_id, payload=body) if body is not None else resume(base, run_id)
            check(status == 409 and refused == {
                "error": "conflict",
                "message": "this wait's time has come: it carries on by itself, and a call no longer ends it",
            }, (status, refused))
        # Nothing changed.
        check(call(base, f"/api/runs/{run_id}") == late)
        check(call(base, f"/api/runs/{run_id}/events") == events)
        check(kinds(base, run_id, "pause") == ["step.claimed", "step.wait_armed"], kinds(base, run_id, "pause"))
        with launch(binary, database, command=("worker",), worker_mode="external"):
            run = ended(base, run_id)
            check(run["state"] == "succeeded", run)
            waited = step(run, "pause")
            check(waited["timer_state"] == "resumed" and "resumed" not in waited["output"] and waited["output"]["order"] == 9, waited)
            check("resumed" not in step(run, "after")["output"] and step(run, "after")["output"]["after"] is True, run)
            check("came_after" not in json.dumps(run), run)
            check("came_after" not in json.dumps(call(base, f"/api/runs/{run_id}/events")))
            check(kinds(base, run_id, "pause") == ["step.claimed", "step.wait_armed", "step.wait_elapsed", "step.succeeded"],
                  kinds(base, run_id, "pause"))
            check(kinds(base, run_id, "after") == ["step.claimed", "step.succeeded"])
            # Over, it is refused as any wait that ended.
            status, refused = resume(base, run_id, payload={"came_after": True})
            check(status == 409 and refused["message"] == "this step is not waiting, or its run is not running", (status, refused))
    # Nor is it anywhere in the database's files.
    for file in Path(tmp).glob("late.sqlite*"):
        check(b"came_after" not in file.read_bytes(), file.name)


def only_an_editor_ends_a_wait(binary, tmp):
    auth = Path(tmp) / "members.json"
    previous = os.environ.get("REDDINGTON_AUTH_FILE")
    os.environ["REDDINGTON_AUTH_FILE"] = str(auth)
    try:
        cli(binary, "auth-entry", "olga", "owner", "--write")
        builder = cli(binary, "api-key", "builder", "editor", "--write")["token"]
        reader = cli(binary, "api-key", "reader", "viewer", "--write")["token"]
        with launch(binary, Path(tmp) / "members.sqlite") as base:
            save(base, chain("p175-members", [pause(), after()]), token=builder)
            run_id = start(base, "p175-members", token=builder)
            sleeping(base, run_id, token=reader)
            for label, token, expected in [("no sign-in", None, 401), ("not a token", "not-a-token", 401), ("a viewer", reader, 403)]:
                status, body = resume(base, run_id, payload={"who": label}, token=token)
                check(status == expected, (label, status, body))
                run = call(base, f"/api/runs/{run_id}", token=reader)
                check(step(run, "pause")["state"] == "sleeping" and step(run, "after")["state"] == "waiting", (label, run))
            status, view = resume(base, run_id, payload={"who": "an editor"}, token=builder)
            check(status == 200, (status, view))
            run = ended(base, run_id, token=reader)
            check(run["state"] == "succeeded" and step(run, "after")["output"]["resumed"]["body"] == {"who": "an editor"}, run)
    finally:
        if previous is None:
            os.environ.pop("REDDINGTON_AUTH_FILE", None)
        else:
            os.environ["REDDINGTON_AUTH_FILE"] = previous


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "waits.sqlite"
        with launch(binary, database) as base:
            a_call_ends_a_wait_and_hands_its_body_on(base)
            what_a_call_may_send(base)
            a_call_that_is_refused_changes_nothing(base)
            a_wait_is_ended_once(base)
            a_wait_that_ended_another_way_is_not_ended_by_a_call(base)
            one_wait_of_two_is_ended(base)
            a_wait_beside_a_form_that_is_open_is_ended_after_the_answer(base)
            a_secret_in_the_body_is_not_kept(base, database)
            an_n8n_wait_for_a_call_is_converted_and_ended_by_one(base)
            # The route is in the document the Studio serves of its own API.
            document = call(base, "/api/openapi.json")
            operation = document["paths"]["/api/runs/{id}/waits/{node_id}/resume"]["post"]
            check(operation["operationId"] == "resumeWait" and set(operation["responses"]) == {"200", "400", "401", "403", "404", "409"}, operation)
        # No change to the database's layout.
        with closing(sqlite3.connect(database)) as connection:
            check(connection.execute("PRAGMA user_version").fetchone()[0] == 72)
        a_separate_worker_carries_on_after_the_call(binary, tmp)
        a_call_after_the_waits_time_is_refused_while_no_worker_runs(binary, tmp)
        only_an_editor_ends_a_wait(binary, tmp)
    print(f"phase 175 wait resume smoke passed ({CHECKS} checks)")


if __name__ == "__main__":
    sys.exit(main())
