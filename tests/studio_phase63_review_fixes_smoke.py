"""What the full code review found, checked through the real server: inputs
that used to crash it, data that was cut short or leaked between runs,
schedules, the dead-letter queue, workflow tests, approvals and what a
published API answers for a run that has not finished."""

import json
import socket
import sqlite3
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.parse import urlparse

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step, transform, wait_run

LONG = " ".join(f"palavra{index}" for index in range(120))  # well over 240 characters


def alive(base):
    assert call(base, "/api/system/health")["node_kind_count"] == 28


def crashes(base):
    # A chunk boundary that falls inside an accented letter.
    text = "a" * 600 + "\u00e9" + "b" * 119 + "\n\n" + "c" * 100
    for index, content in enumerate([text, "\u00e7\u00e3o " * 700, "\u4e2d\u6587" * 900]):
        made = call(base, "/api/knowledge/documents", method="POST", status=201,
                    payload={"id": f"p63-doc-{index}", "title": f"Doc {index}", "content": content,
                             "tags": [], "source_type": "markdown"})
        assert made["chunk_count"] >= 1, made
    alive(base)

    # A blocked word after a capital whose lowercase form is longer.
    guard = {"id": "guard", "kind": "guardrail", "guardrail": {
        "redact_pii": False, "blocked_patterns": ["password"], "required_patterns": [],
        "max_length": 4000, "action": "redact"}}
    save(base, chain("p63-guard", [guard], schema=21))
    run = run_to_end(base, "p63-guard", {"note": "\u0130 PassWord reset", "text": LONG + " password"})
    assert run["state"] == "succeeded", run
    out = step(run, "guard")["output"]
    assert out["note"] == "\u0130 [REDACTED] reset", out
    # The payload's own text is redacted where it stands, not replaced by a short summary.
    assert out["text"] == LONG + " [REDACTED]", out["text"][-80:]
    alive(base)

    # A text far longer than the old scan allowance is still redacted at its end.
    scan = {"id": "guard", "kind": "guardrail", "guardrail": {
        "redact_pii": False, "blocked_patterns": ["ABC-\\d+"], "required_patterns": [],
        "max_length": 60000, "action": "redact"}}
    save(base, chain("p63-scan", [scan], schema=21))
    body = ("lorem ipsum " * 3000) + "ticket ABC-42"
    run = run_to_end(base, "p63-scan", {"body": body})
    assert run["state"] == "succeeded", run
    assert step(run, "guard")["output"]["body"].endswith("ticket [REDACTED]"), step(run, "guard")["output"]["body"][-40:]

    # A wildcard pattern that used to take hours answers at once.
    route = {"id": "route", "kind": "switch", "switch": {
        "rules": [{"branch": "hit", "path": ["title"], "op": "matches", "value": "*a*a*a*a*a*b"}],
        "default_branch": "miss"}}
    save(base, chain("p63-glob", [route], schema=21))
    started = time.time()
    run = run_to_end(base, "p63-glob", {"title": "a" * 4000})
    assert run["state"] == "succeeded" and time.time() - started < 15, (run["state"], time.time() - started)
    alive(base)

    # A query string cut inside a character is answered, not crashed on.
    target = urlparse(base)
    for query in (b"workspace_id=%\xe2\x82\xac", b"workspace_id=%", b"workspace_id=%e", b"workspace_id=%zz%41"):
        with socket.create_connection((target.hostname, target.port), timeout=20) as raw:
            raw.sendall(b"GET /api/chat/sessions?" + query + b" HTTP/1.1\r\nHost: " + target.netloc.encode()
                        + b"\r\nConnection: close\r\n\r\n")
            assert raw.recv(64).startswith(b"HTTP/1.1 "), query
    alive(base)


def whole_values(base):
    # What a person is shown is cut; what the run continues from is not.
    review = {"id": "review", "kind": "human_input", "human_input": {
        "title": "Review", "instructions": "Check the draft", "require_decision": True, "on_reject": "continue",
        "fields": [{"key": "notes", "label": "Notes", "field_type": "textarea", "required": True}]}}
    after = {"id": "after", "kind": "set", "fields": {"reached": True}}
    save(base, chain("p63-human", [review, after], schema=21))
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": "p63-human", "input": {"draft": LONG}})["run_id"]
    deadline = time.time() + 20
    task = None
    while time.time() < deadline and task is None:
        task = next((item for item in call(base, "/api/human-tasks?status=pending") if item["run_id"] == run_id), None)
        time.sleep(0.1)
    assert task, "no pending task"
    call(base, f"/api/human-tasks/{task['id']}/respond", method="POST",
         payload={"decision": "approve", "values": {"notes": LONG}, "comment": "ok"})
    done = wait_run(base, run_id)
    assert done["state"] == "succeeded", done
    out = step(done, "review")["output"]
    assert out["draft"] == LONG, out["draft"][-40:]
    assert out["values"]["notes"] == LONG, out["values"]
    assert step(done, "after")["output"]["draft"] == LONG


def scope(base):
    # An expression reads this run's outputs only. `later` runs after `read`,
    # so in a second run its name must not resolve to what the first run left.
    read = transform("read", operation="template", template="seen={{later.marker}}", output_field="seen")
    later = {"id": "later", "kind": "set", "fields": {"marker": "from-an-earlier-run"}}
    save(base, chain("p63-scope", [read, later]))
    first = run_to_end(base, "p63-scope", {"n": 1})
    second = run_to_end(base, "p63-scope", {"n": 2})
    for run in (first, second):
        assert run["state"] == "succeeded", run
        assert "from-an-earlier-run" not in json.dumps(step(run, "read")["output"]), step(run, "read")["output"]

    # A loop writes its result onto its own input: no scope, and no growth from run to run.
    loop = {"id": "each", "kind": "loop", "loop": {
        "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 25,
        "action_kind": "template", "continue_on_error": False, "fallback_items": [],
        "template": '{"id":"{{item.id}}"}'}}
    seed = {"id": "seed", "kind": "set", "fields": {"pad": "x" * 6000}}
    save(base, chain("p63-loop", [seed, loop], schema=21))
    sizes = []
    for _ in range(4):
        run = run_to_end(base, "p63-loop", {"items": [{"id": "a"}, {"id": "b"}]})
        assert run["state"] == "succeeded", run
        out = step(run, "each")["output"]
        assert "$node" not in out and "seed" not in out, sorted(out)
        assert out["processed"] == 2, out
        sizes.append(len(json.dumps(out)))
    assert max(sizes) == min(sizes), sizes


def dead_letters(base):
    stop = transform("stop", operation="stop_error", template="always fails")
    save(base, chain("p63-dlq", [stop]))
    run = run_to_end(base, "p63-dlq", {})
    assert run["state"] == "dead_letter", run
    entry = next(item for item in call(base, "/api/dlq?workflow_id=p63-dlq")["entries"] if item["run_id"] == run["id"])
    call(base, f"/api/dlq/{entry['id']}", method="DELETE", status=204)
    # Listing sweeps for failed runs without an entry: the deleted one stays deleted.
    for _ in range(3):
        assert not [item for item in call(base, "/api/dlq?workflow_id=p63-dlq")["entries"] if item["run_id"] == run["id"]]
    call(base, f"/api/dlq/{entry['id']}", status=404)


def workflow_tests(base):
    shape = transform("shape", operation="template", template="result:{{input.prompt}}", output_field="shaped")
    save(base, chain("p63-qa", [shape]))
    marker = "only-in-the-input"
    made = call(base, "/api/workflows/p63-qa/tests", method="POST", status=201, payload={
        "name": "Finds output, not input", "input_payload": {"prompt": "hello", "marker": marker, "pad": LONG},
        "assertions": [{"type": "status_ok"}, {"type": "contains", "value": "result:hello"}]})
    late = call(base, "/api/workflows/p63-qa/tests", method="POST", status=201, payload={
        "name": "Past 240 characters", "input_payload": {"prompt": LONG},
        "assertions": [{"type": "contains", "value": LONG[-60:]},
                       {"type": "not_contains", "value": "never-there-63"}]})
    report = call(base, "/api/workflows/p63-qa/tests/run", method="POST", payload={}, timeout=60)
    by_id = {item["test_id"]: item for item in report["results"]}
    assert by_id[made["id"]]["passed"] is True, by_id[made["id"]]
    assert by_id[late["id"]]["passed"] is True, by_id[late["id"]]
    # An update is held to the same secret check as a create.
    key = "sk-" + "r3V1" * 6
    call(base, f"/api/workflows/p63-qa/tests/{made['id']}", method="PATCH", status=400,
         payload={"input_payload": {"prompt": key}})


def schedules(base):
    def register(workflow_id, expression):
        workflow = chain(workflow_id, [{"id": "mark", "kind": "set", "fields": {"ran": True}}],
                         trigger={"trigger_type": "schedule", "schedule": expression})
        save(base, workflow)
        synced = call(base, "/api/triggers/sync", method="POST", payload={"workflow_id": workflow_id, "workflow": workflow})
        return next(item for item in synced["triggers"] if item["trigger_type"] == "schedule")

    day = 86_400_000
    # The 13th or a Friday, whichever comes first: never more than a week away.
    either = register("p63-either", "0 9 13 * 5")
    assert 0 < either["next_run_at"] - time.time() * 1000 <= 7 * day + 1, either
    # Every other day counts from the 1st: always an odd day of the month.
    odd = register("p63-odd", "0 0 */2 * *")
    assert time.gmtime(odd["next_run_at"] / 1000).tm_mday % 2 == 1, odd
    # A fire time more than a year away is found.
    leap = register("p63-leap", "0 0 29 2 *")
    stamp = time.gmtime(leap["next_run_at"] / 1000)
    assert (stamp.tm_mon, stamp.tm_mday) == (2, 29), stamp

    # Firing the far schedule moves it on: it is not left due, to fire every second.
    tick = call(base, "/api/triggers/tick", method="POST", payload={"now_ms": leap["next_run_at"] + 5}, timeout=60)
    assert any(item["registration_id"] == leap["id"] for item in tick["fired"]), tick
    moved = next(item for item in call(base, "/api/triggers") if item["id"] == leap["id"])
    assert moved["next_run_at"] is None or moved["next_run_at"] > leap["next_run_at"], moved
    again = call(base, "/api/triggers/tick", method="POST", payload={"now_ms": leap["next_run_at"] + 6}, timeout=60)
    assert not any(item["registration_id"] == leap["id"] for item in again["fired"]), again


def memory_and_budget(base):
    call(base, "/api/workspaces", method="POST", status=201, payload={"id": "p63-acme", "name": "Acme"})
    made = call(base, "/api/workspace-memory?workspace_id=p63-acme", method="POST", status=201,
                payload={"namespace": "notes", "key": "todo", "value": "first", "tags": []})
    call(base, f"/api/workspace-memory/{made['id']}?workspace_id=p63-acme", method="PUT",
         payload={"value": "second", "tags": ["x"]})
    mine = call(base, "/api/workspace-memory?workspace_id=p63-acme")
    assert [item["value"] for item in mine if item["key"] == "todo"] == ["second"], mine
    assert not [item for item in call(base, "/api/workspace-memory") if item["key"] == "todo"]

    costs = call(base, "/api/analytics/costs")
    assert costs["month_cost_usd"] <= costs["estimated_cost_usd"] + 1e-9, costs


def unfinished(base):
    # A published workflow that pauses for a person is not finished when the
    # wait ends. It must not be answered as if it were, least of all with the
    # caller's own words.
    review = {"id": "review", "kind": "human_input", "human_input": {
        "title": "Hold", "instructions": "Wait", "require_decision": True, "on_reject": "continue",
        "fields": [{"key": "notes", "label": "Notes", "field_type": "text", "required": False}]}}
    save(base, chain("p63-slow", [review], schema=21))
    call(base, "/api/workflows/p63-slow/publish", method="POST", status=201,
         payload={"slug": "p63-slow", "title": "Slow", "description": "pauses", "mode": "chat"})
    results = {}

    def ask(name, path, payload):
        request = urllib.request.Request(base + path, data=json.dumps(payload).encode(),
                                         headers={"Content-Type": "application/json"}, method="POST")
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                results[name] = (response.status, json.loads(response.read()))
        except urllib.error.HTTPError as error:
            results[name] = (error.code, json.loads(error.read()))

    words = "echo-me-back-63"
    threads = [
        threading.Thread(target=ask, args=("run", "/api/run/p63-slow", {"prompt": words})),
        threading.Thread(target=ask, args=("chat", "/v1/chat/completions", {
            "model": "reddington/p63-slow", "messages": [{"role": "user", "content": words}]})),
    ]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join(90)
    status, body = results["run"]
    assert status == 202 and body["ok"] is False and body["status"] == "waiting_human", results["run"]
    assert body["output"] is None and words not in json.dumps(body), body
    status, body = results["chat"]
    assert status == 504 and "choices" not in body, results["chat"]
    assert body["error"]["code"] == "run_unfinished" and words not in json.dumps(body), body


def main():
    with TemporaryDirectory() as tmp:
        database = Path(tmp) / "phase63.sqlite"
        with launch(test_binary(), database) as base:
            crashes(base)
            whole_values(base)
            scope(base)
            dead_letters(base)
            workflow_tests(base)
            schedules(base)
            memory_and_budget(base)
            unfinished(base)
            alive(base)
        connection = sqlite3.connect(database)
        try:
            assert connection.execute("PRAGMA user_version").fetchone()[0] == 70
            columns = [row[1] for row in connection.execute("PRAGMA table_info(human_tasks)")]
            assert "resume_json" in columns, columns
            # Once a person has answered, the stored input is given up.
            assert connection.execute(
                "SELECT COUNT(*) FROM human_tasks WHERE status='responded' AND resume_json IS NOT NULL").fetchone()[0] == 0
        finally:
            connection.close()
    print(json.dumps({"studio_phase63_review_fixes": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
