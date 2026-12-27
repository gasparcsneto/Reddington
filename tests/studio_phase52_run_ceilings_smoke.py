"""Run ceilings stop a run that would spend past them, at the model call that
would cross the line; and a published workflow held to its tests serves the
newest revision that passed them."""

import json
import os
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

REPLY = "y" * 40  # ten tokens by the four-characters-a-token estimate
STATS = {"calls": 0}
# Items of one length, so every call of the loop sends a prompt of the same size.
ITEMS = ["aaa", "bbb", "ccc", "ddd", "eee", "fff"]


class Handler(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint that answers every call with REPLY."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        STATS["calls"] += 1
        if not request.get("stream"):
            body = json.dumps({"choices": [{"message": {"content": REPLY}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            frame = json.dumps({"choices": [{"delta": {"content": REPLY}}]})
            self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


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
        if not data:
            return None
        try:
            return json.loads(data)
        except json.JSONDecodeError:
            return data.decode(errors="replace")


def provider(base, provider_id, mock, **extra):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "m", "base_url": f"{mock}/v1", "enabled": True, **extra})


def trigger():
    return {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}


def chain(workflow_id, nodes, limits=None):
    """A workflow running `nodes` one after another, after a manual trigger."""
    ordered = [trigger(), *nodes]
    workflow = {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": ordered,
        "edges": [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"}
                  for a, b in zip(ordered, ordered[1:])]}
    if limits is not None:
        workflow["limits"] = limits
    return workflow


def save(base, workflow, expected_revision=None, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": workflow, "expected_revision": expected_revision})


def loop(model):
    return {"id": "each", "kind": "loop", "loop": {
        "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 10,
        "action_kind": "llm", "continue_on_error": False, "provider_id": model,
        "prompt": "Describe {{item}}", "fallback_items": ITEMS}}


def llm(node_id, model, prompt="Say hi."):
    return {"id": node_id, "kind": "llm", "model": {"provider_id": model, "prompt": prompt, "output_field": node_id}}


def run_to_end(base, workflow_id, payload=None):
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": payload or {}})["run_id"]
    deadline = time.time() + 40
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end", workflow_id, run))


def step(run, node_id):
    return next(item for item in run["steps"] if item["node_id"] == node_id)


def ceilings(base, mock_base):
    provider(base, "p52", mock_base)

    # Control: without a ceiling the loop makes one call per item and succeeds.
    save(base, chain("p52-free", [loop("p52")]))
    before = STATS["calls"]
    run = run_to_end(base, "p52-free")
    assert run["state"] == "succeeded", run
    assert STATS["calls"] - before == len(ITEMS), STATS
    view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["limits"] == {} and "stopped_by" not in view, view
    assert view["spent"]["model_calls"] == len(ITEMS), view
    per_call, uneven = divmod(view["spent"]["tokens"], len(ITEMS))
    assert uneven == 0 and per_call > 10, view
    assert view["spent"]["completion_tokens"] == 10 * len(ITEMS), view
    assert view["spent"]["cost_usd"] == 0, "a local provider costs nothing"

    # The same loop under a token ceiling that fits three calls: the fourth is
    # never sent to the provider, and the run stops with the ceiling's code.
    # One token more than three calls use: the fourth call's prompt alone would pass it.
    ceiling = per_call * 3 + 1
    save(base, chain("p52-capped", [loop("p52")], {"max_tokens": ceiling}))
    before = STATS["calls"]
    run = run_to_end(base, "p52-capped")
    made = STATS["calls"] - before
    assert made == 3, (made, ceiling, per_call)
    assert run["state"] == "dead_letter", run
    assert step(run, "each")["failure"] == "run_limit_tokens", run
    assert step(run, "each")["attempt"] == 1, "a ceiling is not retried"
    view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["stopped_by"] == "tokens", view
    assert view["limits"] == {"max_tokens": ceiling}, view
    assert view["spent"]["model_calls"] == 3 and view["spent"]["tokens"] == per_call * 3, view
    kinds = [event["kind"] for event in call(base, f"/api/runs/{run['id']}/events")]
    assert "run.limit_exceeded" in kinds and kinds[-1] == "run.dead_letter", kinds

    # An agent turns a refused call into a local reply of its own. The run
    # still stops: the first step fits the ceiling, the agent's prompt does not.
    agent = {"id": "worker", "kind": "agent", "agent": {
        "provider_id": "p52", "harness": "openai_compatible", "prompt": "Summarise this. " * 40,
        "output_field": "reply", "allowed_tools": []}}
    save(base, chain("p52-agent", [llm("ask", "p52"), agent], {"max_tokens": 60}))
    before = STATS["calls"]
    run = run_to_end(base, "p52-agent")
    assert STATS["calls"] - before == 1, "the agent's call was never sent"
    assert run["state"] == "dead_letter", run
    assert step(run, "ask")["state"] == "succeeded", run
    assert step(run, "worker")["failure"] == "run_limit_tokens", run
    assert step(run, "worker").get("output") is None, run

    # Reaching the ceiling does not fail steps that spend nothing.
    wrap = {"id": "wrap", "kind": "set", "fields": {"done": True}}
    save(base, chain("p52-wrap", [llm("ask", "p52", "Explain. " * 10), wrap], {"max_tokens": 5}))
    run = run_to_end(base, "p52-wrap")
    assert step(run, "ask")["failure"] == "run_limit_tokens", "a prompt alone past the ceiling is refused"
    save(base, chain("p52-wrap2", [llm("ask", "p52"), wrap], {"max_tokens": 8}))
    run = run_to_end(base, "p52-wrap2")
    assert run["state"] == "succeeded", run
    view = call(base, f"/api/runs/{run['id']}/limits")
    assert view["spent"]["tokens"] > 8 and "stopped_by" not in view, view

    # The step ceiling stops any kind of step.
    save(base, chain("p52-steps", [wrap, {"id": "more", "kind": "set", "fields": {"more": 1}}], {"max_steps": 2}))
    run = run_to_end(base, "p52-steps")
    assert run["state"] == "dead_letter" and step(run, "more")["failure"] == "run_limit_steps", run
    assert call(base, f"/api/runs/{run['id']}/limits")["stopped_by"] == "steps"

    # The cost ceiling is covered by the Rust tests: a cloud provider must use
    # an https URL, so no local stand-in can charge for a call here.

    # Ceilings outside their range are refused when the workflow is saved.
    # (A value of the wrong type, or an unknown ceiling, is refused while the request is read.)
    for bad, status in (({"max_tokens": 0}, 400), ({"max_cost_usd": -2}, 400),
                        ({"max_steps": 1.5}, 422), ({"max_tools": 3}, 422)):
        save(base, chain("p52-bad", [wrap], bad), status=status)

    health = call(base, "/api/system/health")
    assert health["protection"]["run_limits"] == {"max_tokens": None, "max_cost_cents": None, "max_steps": None,
                                                  "max_seconds": None}
    counters = health["protection"]["counters"]
    assert counters["runs_stopped_by_limit"] >= 4 and counters["model_calls_refused"] >= 2, counters


def release_gate(base):
    def flow(value):
        return chain("p52-gate", [{"id": "answer", "kind": "set", "fields": {"version": value}}])

    def served():
        reply = call(base, "/api/run/p52-gate", method="POST", payload={"input": {}})
        return json.dumps(reply["output"])

    draft = {"slug": "p52-gate", "title": "Gate", "mode": "form"}
    save(base, flow("first"))
    refused = call(base, "/api/workflows/p52-gate/publish", method="POST", status=409,
                   payload={**draft, "require_tests": True})
    assert "has no tests" in json.dumps(refused), refused
    call(base, "/api/workflows/p52-gate/tests", method="POST", status=201, payload={
        "id": "p52-ok", "name": "Runs", "input_payload": {}, "assertions": [{"type": "status_ok"}]})
    refused = call(base, "/api/workflows/p52-gate/publish", method="POST", status=409,
                   payload={**draft, "require_tests": True})
    assert "no revision has passed" in json.dumps(refused), refused

    report = call(base, "/api/workflows/p52-gate/tests/run", method="POST", payload={})
    assert (report["passed"], report["failed"], report["revision"]) == (1, 0, 1), report
    app = call(base, "/api/workflows/p52-gate/publish", method="POST", status=201,
               payload={**draft, "require_tests": True})
    assert app["require_tests"] is True, app
    assert "first" in served()

    # A newer revision is saved: callers stay on the one that passed.
    save(base, flow("second"), expected_revision=1)
    gate = call(base, "/api/workflows/p52-gate/release-gate")
    assert (gate["latest_revision"], gate["tested_revision"], gate["served_revision"]) == (2, 1, 1), gate
    assert "has not passed" in gate["reason"], gate
    assert "first" in served() and "second" not in served()

    # Its tests pass: callers move to it.
    report = call(base, "/api/workflows/p52-gate/tests/run", method="POST", payload={})
    assert (report["failed"], report["revision"]) == (0, 2), report
    gate = call(base, "/api/workflows/p52-gate/release-gate")
    assert gate["served_revision"] == 2 and "reason" not in gate, gate
    assert "second" in served()

    # A third revision fails a new test: callers stay on the second.
    save(base, flow("third"), expected_revision=2)
    call(base, "/api/workflows/p52-gate/tests", method="POST", status=201, payload={
        "id": "p52-strict", "name": "Says second", "input_payload": {},
        "assertions": [{"type": "contains", "value": "second"}]})
    # The new test is newer than every run: nothing vouches for any revision.
    call(base, "/api/run/p52-gate", method="POST", status=409, payload={"input": {}})
    report = call(base, "/api/workflows/p52-gate/tests/run", method="POST", payload={})
    assert (report["failed"], report["revision"]) == (1, 3), report
    call(base, "/api/run/p52-gate", method="POST", status=409, payload={"input": {}})

    # Without the gate the newest revision is served again; republishing
    # without naming the gate keeps whatever it was.
    app = call(base, "/api/workflows/p52-gate/publish", method="POST", payload={**draft, "require_tests": False})
    assert app["require_tests"] is False and "third" in served(), app
    app = call(base, "/api/workflows/p52-gate/publish", method="POST", payload=draft)
    assert app["require_tests"] is False, app


def instance_ceiling(binary, tmp, mock_base):
    """The instance's ceiling applies to every workflow, and none can raise it."""
    os.environ["REDDINGTON_RUN_MAX_TOKENS"] = "20"
    os.environ["REDDINGTON_RUN_MAX_STEPS"] = "50"
    try:
        with launch(binary, Path(tmp) / "phase52-instance.sqlite") as base:
            provider(base, "p52", mock_base)
            save(base, chain("p52-raised", [loop("p52")], {"max_tokens": 5_000, "max_steps": 9}))
            before = STATS["calls"]
            run = run_to_end(base, "p52-raised")
            assert run["state"] == "dead_letter" and step(run, "each")["failure"] == "run_limit_tokens", run
            assert STATS["calls"] - before < len(ITEMS), STATS
            view = call(base, f"/api/runs/{run['id']}/limits")
            assert view["limits"] == {"max_tokens": 20, "max_steps": 9}, view
            assert view["workflow_limits"] == {"max_tokens": 5_000, "max_steps": 9}, view
            assert view["instance_limits"] == {"max_tokens": 20, "max_steps": 50}, view
            health = call(base, "/api/system/health")["protection"]["run_limits"]
            assert health == {"max_tokens": 20, "max_cost_cents": None, "max_steps": 50, "max_seconds": None}, health
        # A value that is not a ceiling stops the start instead of silently removing the limit.
        os.environ["REDDINGTON_RUN_MAX_TOKENS"] = "plenty"
        environment = {**os.environ, "REDDINGTON_ADDR": "127.0.0.1:0",
                       "REDDINGTON_DB": str(Path(tmp) / "phase52-bad.sqlite")}
        refused = subprocess.run([str(binary)], env=environment, capture_output=True, text=True, timeout=20)
        assert refused.returncode != 0, refused
        assert "REDDINGTON_RUN_MAX_TOKENS" in refused.stderr + refused.stdout, refused
    finally:
        os.environ.pop("REDDINGTON_RUN_MAX_TOKENS", None)
        os.environ.pop("REDDINGTON_RUN_MAX_STEPS", None)


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase52.sqlite"
            with launch(test_binary(), database) as base:
                ceilings(base, mock_base)
                release_gate(base)
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 71, version
                stored = connection.execute("SELECT COUNT(*), SUM(calls) FROM run_model_spend").fetchone()
                assert stored[0] >= 4 and stored[1] >= 10, stored
            instance_ceiling(test_binary(), tmp, mock_base)
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase52_run_ceilings": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
