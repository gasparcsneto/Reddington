"""Schema-29 flow control through the real server: a step that stops its run
with an error (never retried, with its reason kept), the reason of a failed
transform step, and webhooks that answer at once or with what a `respond`
step wrote (status, headers, JSON, text, a page without scripts, a redirect)."""

import http.client
import json
import os
import sqlite3
import subprocess
import sys
import time
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from server_harness import launch, max_schema, test_binary

# Built at run time: no key-shaped literal lives in the repository.
KEY = "sk-" + "p6Q7" * 6
ORDER = {"id": "A-17", "total": 0, "next": "https://example.com/orders/A-17"}


def call(base, path, *, method="GET", payload=None, status=200, timeout=40):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:600])
        return json.loads(data) if data else None


def hook(base, path, payload, method="POST"):
    """One webhook call, read as sent: no redirect is followed."""
    target = urlparse(base)
    connection = http.client.HTTPConnection(target.hostname, target.port, timeout=40)
    try:
        body = json.dumps(payload).encode()
        started = time.time()
        connection.request(method, "/api/webhooks/" + path, body, {"Content-Type": "application/json"})
        response = connection.getresponse()
        raw = response.read()
        return {"status": response.status, "headers": {name.lower(): value for name, value in response.getheaders()},
                "body": raw, "seconds": time.time() - started}
    finally:
        connection.close()


def transform(node_id, **binding):
    extra = {key: binding.pop(key) for key in ("on_error", "retry", "permission_mode") if key in binding}
    return {"id": node_id, "kind": "transform", "transform": binding, **extra}


def chain(workflow_id, nodes, schema=29, trigger=None):
    ordered = [{"id": "start", "kind": "trigger", "trigger": trigger or {"trigger_type": "manual"}}, *nodes]
    return {
        "schema_version": schema, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": ordered,
        "edges": [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"}
                  for a, b in zip(ordered, ordered[1:])]}


def webhook(path, mode=None):
    trigger = {"trigger_type": "webhook", "path": path, "method": "POST"}
    if mode:
        trigger["response_mode"] = mode
    return trigger


def save(base, workflow, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": workflow, "expected_revision": None})


def publish(base, workflow):
    """Saves a webhook workflow and registers its trigger."""
    save(base, workflow)
    synced = call(base, "/api/triggers/sync", method="POST",
                  payload={"workflow_id": workflow["id"], "workflow": workflow})
    assert synced["triggers"], synced
    return synced["triggers"][0]


def run_to_end(base, workflow_id, payload):
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": payload})["run_id"]
    return wait_run(base, run_id)


def wait_run(base, run_id, timeout=40):
    deadline = time.time() + timeout
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end", run_id, run))


def step(run, node_id):
    return next(item for item in run["steps"] if item["node_id"] == node_id)


def fired(base, registration, count, timeout=20):
    """The trigger's recorded fires, once there are `count` of them."""
    deadline = time.time() + timeout
    while time.time() < deadline:
        events = call(base, f"/api/triggers/{registration['id']}/events")
        if len(events) >= count:
            return events
        time.sleep(0.05)
    raise AssertionError(("fires were not recorded", registration["id"], events))


def stopping(base):
    stop = transform("stop", operation="stop_error", template="order {{input.order.id}} has no total")
    after = {"id": "after", "kind": "set", "fields": {"reached": True}}
    save(base, chain("p60-stop", [stop, after]))
    run = run_to_end(base, "p60-stop", {"order": ORDER})
    assert run["state"] == "dead_letter", run
    stopped = step(run, "stop")
    assert stopped["state"] == "dead_letter" and stopped["failure"] == "stopped: order A-17 has no total", stopped
    assert not stopped.get("output") and step(run, "after")["state"] == "cancelled", run["steps"]
    # The dead-letter queue shows the message the workflow's author wrote.
    entry = next(item for item in call(base, "/api/dlq?status=open")["entries"] if item["run_id"] == run["id"])
    assert entry["failed_node_id"] == "stop" and entry["error_message"] == "stopped: order A-17 has no total", entry

    # A stop is never retried, whatever the node's retry policy says.
    retried = transform("stop", operation="stop_error", template="stopped once",
                        retry={"max_retries": 3, "backoff_ms": 0})
    save(base, chain("p60-stop-retry", [retried]))
    once = step(run_to_end(base, "p60-stop-retry", {}), "stop")
    assert once["attempt"] == 1 and once["failure"] == "stopped: stopped once", once

    # Behind a condition: only the branch that is taken stops the run.
    guarded = chain("p60-guard", [])
    guarded["nodes"] += [
        {"id": "empty", "kind": "condition", "predicate": {"op": "gt", "path": ["order", "total"], "value": 0}},
        transform("stop", operation="stop_error", template="order {{input.order.id}} has no total"),
        {"id": "accepted", "kind": "set", "fields": {"accepted": True}},
    ]
    guarded["edges"] = [
        {"from": "start", "from_port": "main", "to": "empty", "to_port": "main"},
        {"from": "empty", "from_port": "true", "to": "accepted", "to_port": "main"},
        {"from": "empty", "from_port": "false", "to": "stop", "to_port": "main"},
    ]
    save(base, guarded)
    assert run_to_end(base, "p60-guard", {"order": {**ORDER, "total": 12}})["state"] == "succeeded"
    refused = run_to_end(base, "p60-guard", {"order": ORDER})
    assert refused["state"] == "dead_letter" and step(refused, "stop")["failure"].startswith("stopped: "), refused

    # The node's own "on error: continue" still applies: the run goes on and carries the reason.
    soft = transform("stop", operation="stop_error", template="soft stop", on_error="continue")
    save(base, chain("p60-stop-soft", [soft, after]))
    went_on = run_to_end(base, "p60-stop-soft", {})
    assert went_on["state"] == "succeeded" and step(went_on, "after")["state"] == "succeeded", went_on
    assert step(went_on, "stop")["output"]["error_code"] == "stopped: soft stop", step(went_on, "stop")

    # In plan mode nothing stops: the plan shows the message the run would stop with.
    planned = transform("stop", operation="stop_error", template="would stop for {{input.order.id}}",
                        permission_mode="plan")
    save(base, chain("p60-stop-plan", [planned]))
    preview = run_to_end(base, "p60-stop-plan", {"order": ORDER})
    assert preview["state"] == "succeeded", preview
    shown = step(preview, "stop")["output"]
    assert shown["planned"] is True and shown["stop_error"] == "would stop for A-17", shown

    # A message that would carry a key is replaced before it is stored.
    leaking = transform("stop", operation="stop_error", template="bad credential {{input.credential}}")
    save(base, chain("p60-stop-leak", [leaking]))
    # A short secret-shaped fixture reaches the downstream guard; long
    # provider-key shapes are refused at admission (Phase 181-R).
    short = "sk-example"
    leaked = run_to_end(base, "p60-stop-leak", {"credential": short})
    assert leaked["state"] == "dead_letter", leaked
    assert step(leaked, "stop")["failure"] == "invalid_output: transform output cannot include secret material"
    assert all(short not in item["error_message"] for item in call(base, "/api/dlq?status=open")["entries"])
    # A key typed into the message is refused when the workflow is saved.
    save(base, chain("p60-stop-key", [transform("stop", operation="stop_error", template=f"key {KEY}")]), status=400)
    return run


def reasons(base):
    # A transform step that fails says why, where it only said invalid_output before.
    cases = [
        (transform("out", operation="sort", array_path=["orders"]), {"orders": "none"},
         "invalid_output: sort found no list at orders"),
        (transform("out", operation="date_format", value_path=["at"], output_field="out"), {"at": "soon"},
         "invalid_output: date_format found no date at at"),
        (transform("out", operation="encode", value_path=["text"], codec="hex_decode", output_field="out"),
         {"text": "xyz"}, "invalid_output: encode could not read the text at text"),
    ]
    for index, (node, payload, expected) in enumerate(cases):
        workflow_id = f"p60-reason-{index}"
        save(base, chain(workflow_id, [node], schema=28))
        failed = step(run_to_end(base, workflow_id, payload), "out")
        assert failed["state"] == "dead_letter" and failed["failure"] == expected, failed


def answering(base):
    # 1. A respond step answers while the workflow goes on.
    slow = [
        transform("reply", operation="respond", status_code=201, value_path=["order"],
                  headers={"X-Order": "{{input.order.id}}"}),
        {"id": "later", "kind": "wait", "wait_ms": 1500},
        {"id": "done", "kind": "set", "fields": {"finished": True}},
    ]
    registration = publish(base, chain("p60-order", slow, trigger=webhook("p60-order", "respond_node")))
    answer = hook(base, "p60-order", {"order": ORDER})
    assert answer["status"] == 201 and json.loads(answer["body"]) == ORDER, answer
    assert answer["headers"]["content-type"] == "application/json" and answer["headers"]["x-order"] == "A-17", answer
    assert answer["seconds"] < 1.2, answer["seconds"]
    # The reply is the body alone: no run id, no envelope.
    assert b"run_id" not in answer["body"]
    # Every webhook reply is a document of its own origin that runs nothing.
    policy = answer["headers"]["content-security-policy"]
    assert policy.startswith("sandbox;") and "default-src 'none'" in policy, policy
    assert answer["headers"]["x-content-type-options"] == "nosniff" and answer["headers"]["cache-control"] == "no-store"
    # The fire is recorded when the run ends, after the answer.
    event = fired(base, registration, 1)[0]
    assert event["status"] == "succeeded" and event["duration_ms"] >= 1400, event
    ended = wait_run(base, event["run_id"])
    assert ended["state"] == "succeeded" and step(ended, "done")["state"] == "succeeded", ended
    assert step(ended, "reply")["output"]["webhook_response"]["status"] == 201

    # 2. Text, a page, a redirect and an empty reply.
    variants = {
        "text": (dict(template="order {{input.order.id}} received"), 200, "text/plain; charset=utf-8",
                 b"order A-17 received"),
        "page": (dict(template="<h1>Order {{input.order.id}}</h1><script>alert(1)</script>", content_type="html"),
                 200, "text/html; charset=utf-8", b"<h1>Order A-17</h1><script>alert(1)</script>"),
        "json-text": (dict(template="{{input.order.id}}", content_type="json"), 200, "application/json", b'"A-17"'),
        "moved": (dict(status_code=303, headers={"Location": "{{input.order.next}}"}), 303, None, b""),
        "empty": (dict(status_code=204, value_path=["order"]), 204, None, b""),
        "teapot": (dict(status_code=418, value_path=["order", "id"]), 418, "application/json", b'"A-17"'),
    }
    for name, (binding, status, kind, body) in variants.items():
        publish(base, chain(f"p60-{name}", [transform("reply", operation="respond", **binding)],
                            trigger=webhook(f"p60-{name}", "respond_node")))
        answer = hook(base, f"p60-{name}", {"order": ORDER})
        assert (answer["status"], answer["body"]) == (status, body), (name, answer)
        assert answer["headers"].get("content-type") == kind, (name, answer["headers"])
        assert answer["headers"]["content-security-policy"].startswith("sandbox;"), name
    assert hook(base, "p60-moved", {"order": ORDER})["headers"]["location"] == ORDER["next"]

    # 3. A redirect that is not a web address fails the step: the caller gets an error without detail.
    hostile = {**ORDER, "next": "javascript:alert(1)"}
    refused = hook(base, "p60-moved", {"order": hostile})
    body = json.loads(refused["body"])
    assert refused["status"] == 500 and body["code"] == "run_failed" and "location" not in refused["headers"], refused
    assert b"javascript" not in refused["body"]
    failed = step(call(base, f"/api/runs/{body['run_id']}"), "reply")
    assert failed["failure"] == "invalid_output: respond could not write the header Location", failed
    # A header that would break out of its line is refused the same way.
    publish(base, chain("p60-inject", [transform("reply", operation="respond", headers={"X-Note": "{{input.note}}"})],
                        trigger=webhook("p60-inject", "respond_node")))
    injected = hook(base, "p60-inject", {"note": "a\r\nSet-Cookie: session=stolen"})
    assert injected["status"] == 500 and "set-cookie" not in injected["headers"], injected
    assert hook(base, "p60-inject", {"note": "plain"})["headers"]["x-note"] == "plain"

    # 4. Two branches, two answers: the branch that runs is the one that answers.
    branches = chain("p60-branch", [], trigger=webhook("p60-branch", "respond_node"))
    branches["nodes"] += [
        {"id": "paid", "kind": "condition", "predicate": {"op": "gt", "path": ["order", "total"], "value": 0}},
        transform("accepted", operation="respond", status_code=202, template="accepted"),
        transform("rejected", operation="respond", status_code=422, value_path=["order", "id"]),
    ]
    branches["edges"] = [
        {"from": "start", "from_port": "main", "to": "paid", "to_port": "main"},
        {"from": "paid", "from_port": "true", "to": "accepted", "to_port": "main"},
        {"from": "paid", "from_port": "false", "to": "rejected", "to_port": "main"},
    ]
    publish(base, branches)
    good = hook(base, "p60-branch", {"order": {**ORDER, "total": 9}})
    bad = hook(base, "p60-branch", {"order": ORDER})
    assert (good["status"], good["body"]) == (202, b"accepted"), good
    assert (bad["status"], bad["body"]) == (422, b'"A-17"'), bad

    # 5. A run that stops itself, or ends without a respond step.
    publish(base, chain("p60-stopped", [transform("stop", operation="stop_error", template="secret detail A-17")],
                        trigger=webhook("p60-stopped", "respond_node")))
    stopped = hook(base, "p60-stopped", {"order": ORDER})
    assert stopped["status"] == 500 and json.loads(stopped["body"])["code"] == "run_failed", stopped
    assert b"secret detail" not in stopped["body"], "the reason stays in the Studio"
    publish(base, chain("p60-silent", [{"id": "done", "kind": "set", "fields": {"finished": True}}],
                        trigger=webhook("p60-silent", "respond_node")))
    silent = hook(base, "p60-silent", {"order": ORDER})
    summary = json.loads(silent["body"])
    assert silent["status"] == 200 and summary["ok"] is True and summary["status"] == "succeeded", silent

    # 6. At once: 202 with the run's id before the run has done anything.
    registration = publish(base, chain("p60-queue", [{"id": "later", "kind": "wait", "wait_ms": 1200},
                                                     {"id": "done", "kind": "set", "fields": {"finished": True}}],
                                       trigger=webhook("p60-queue", "immediately")))
    queued = hook(base, "p60-queue", {"order": ORDER})
    receipt = json.loads(queued["body"])
    assert queued["status"] == 202 and receipt["ok"] is True and receipt["status"] == "queued", queued
    assert queued["seconds"] < 0.9 and receipt["registration_id"] == registration["id"], queued
    assert call(base, f"/api/runs/{receipt['run_id']}")["state"] not in {"succeeded", "dead_letter"}
    assert wait_run(base, receipt["run_id"])["state"] == "succeeded"
    event = fired(base, registration, 1)[0]
    assert event["run_id"] == receipt["run_id"] and event["status"] == "succeeded", event

    # 7. Without a response mode a webhook answers as it always did, respond step or not.
    publish(base, chain("p60-classic", [transform("reply", operation="respond", status_code=201, template="ignored")],
                        schema=29, trigger=webhook("p60-classic")))
    classic = hook(base, "p60-classic", {"order": ORDER})
    envelope = json.loads(classic["body"])
    assert classic["status"] == 200 and envelope["ok"] is True and envelope["status"] == "succeeded", classic
    assert set(envelope) >= {"ok", "run_id", "status", "outputs", "duration_ms", "registration_id", "trigger_type"}
    older = chain("p60-older", [{"id": "done", "kind": "set", "fields": {"finished": True}}], schema=21,
                  trigger=webhook("p60-older"))
    publish(base, older)
    assert json.loads(hook(base, "p60-older", {})["body"])["status"] == "succeeded"

    # 8. A manual run of a workflow with a respond step just records the response.
    manual = run_to_end(base, "p60-text", {"order": ORDER})
    assert step(manual, "reply")["output"]["webhook_response"] == {
        "status": 200, "content_type": "text", "headers": {}, "body": "order A-17 received"}, manual


def gating(base):
    respond = transform("reply", operation="respond")
    stop = transform("stop", operation="stop_error", template="stop")
    for older in (26, 28):
        for node in (respond, stop):
            operation = node["transform"]["operation"]
            refused = save(base, chain("p60-old", [node], schema=older), status=400)
            assert refused["message"] == f"transform operation {operation} requires workflow schema_version 29", refused
        refused = save(base, chain("p60-old", [], schema=older, trigger=webhook("p60-old", "immediately")), status=400)
        assert refused["message"] == "trigger response_mode requires workflow schema_version 29", refused
    save(base, chain("p60-future", [stop], schema=max_schema() + 1), status=400)
    bad_triggers = [
        {"trigger_type": "manual", "response_mode": "immediately"},
        {"trigger_type": "schedule", "schedule": "@every 5m", "response_mode": "respond_node"},
        {"trigger_type": "webhook", "path": "p60-bad", "response_mode": "last_node"},
    ]
    bad_nodes = [
        dict(operation="stop_error"),
        dict(operation="stop_error", template=""),
        dict(operation="stop_error", template="x" * 501),
        dict(operation="respond", status_code=199),
        dict(operation="respond", status_code=600),
        dict(operation="respond", template="a", value_path=["b"]),
        dict(operation="respond", content_type="xml"),
        dict(operation="respond", headers={"Set-Cookie": "session=1"}),
        dict(operation="respond", headers={"Content-Type": "text/html"}),
        dict(operation="respond", headers={"Content-Security-Policy": "default-src *"}),
        dict(operation="respond", headers={"X-Key": KEY}),
        dict(operation="respond", headers={f"X-{n}": "v" for n in range(17)}),
        dict(operation="respond", template=f"key {KEY}"),
    ]
    documents = [chain("p60-bad", [], trigger=trigger) for trigger in bad_triggers]
    documents += [chain("p60-bad", [transform("bad", **binding)]) for binding in bad_nodes]
    for document in documents:
        body = json.dumps({"workflow": document, "expected_revision": None}).encode()
        try:
            urlopen(Request(base + "/api/workflows", body, {"Content-Type": "application/json"}, method="POST"), timeout=20)
        except HTTPError as error:
            assert error.code in (400, 422), (document["nodes"], error.code)
            assert KEY.encode() not in error.read()
        else:
            raise AssertionError(("accepted", document["nodes"]))
    call(base, "/api/workflows/p60-bad", status=404)


def surfaces(base, binary, database, tmp, stop_run):
    health = call(base, "/api/system/health")
    assert health["schema_version"] == max_schema() >= 29 and health["node_kind_count"] == 28, health
    assert call(base, "/api/system/self-check", method="POST", payload={})["ok"] is True
    stored = call(base, "/api/workflows/p60-order")["workflow"]
    assert stored["nodes"][0]["trigger"] == {"trigger_type": "webhook", "path": "p60-order", "method": "POST",
                                             "response_mode": "respond_node"}, stored["nodes"][0]
    assert stored["nodes"][1]["transform"] == {"operation": "respond", "value_path": ["order"], "status_code": 201,
                                               "headers": {"X-Order": "{{input.order.id}}"}}, stored["nodes"][1]
    # The headless CLI stops with the same reason and a failing exit code.
    document = tmp / "stop.json"
    document.write_text(json.dumps(chain("p60-cli", [
        transform("stop", operation="stop_error", template="cli stop for {{input.order.id}}")])))
    done = subprocess.run(
        [str(binary), "run", "--workflow", str(document), "--input", json.dumps({"order": ORDER})],
        capture_output=True, text=True, timeout=60, env={**os.environ, "REDDINGTON_DB": str(database)})
    assert done.returncode == 1 and "stopped: cli stop for A-17" in done.stdout, (done.returncode, done.stdout[-600:])
    # No schema of the database moved, and the key typed into runs is in no failure text.
    connection = sqlite3.connect(database)
    try:
        assert connection.execute("PRAGMA user_version").fetchone()[0] == 73
        failures = " ".join(row[0] or "" for row in connection.execute("SELECT failure FROM steps"))
        failures += " ".join(row[0] or "" for row in connection.execute("SELECT error_message FROM dlq_entries"))
        assert KEY not in failures and "stopped: order A-17 has no total" in failures
    finally:
        connection.close()
    assert stop_run["id"]


def main():
    binary = test_binary()
    with TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        database = tmp / "phase60.sqlite"
        with launch(binary, database) as base:
            stop_run = stopping(base)
            reasons(base)
            answering(base)
            gating(base)
            surfaces(base, binary, database, tmp, stop_run)
    print(json.dumps({"studio_phase60_stop_and_respond": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
