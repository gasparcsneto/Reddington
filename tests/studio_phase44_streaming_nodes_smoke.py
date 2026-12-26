"""Every node that calls a model streams its text to the canvas, and
cancelling the run stops the call in flight: router, crew, compare, loop and agent nodes."""

import json
import sqlite3
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORDS = ["alpha ", "beta ", "gamma"]
SLOW_CHUNKS = 400
STATS = {"slow_chunks": 0, "aborted": 0, "streamed": 0, "plain": 0}


class Handler(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint; models named `slow-*` answer very slowly."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        model = str(request.get("model", ""))
        if not request.get("stream"):
            STATS["plain"] += 1
            body = json.dumps({"choices": [{"message": {"content": "".join(WORDS)}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        STATS["streamed"] += 1
        slow = model.startswith("slow")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for chunk in ([f"tok{index} " for index in range(SLOW_CHUNKS)] if slow else WORDS):
                frame = json.dumps({"choices": [{"delta": {"content": chunk}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
                if slow:
                    STATS["slow_chunks"] += 1
                time.sleep(0.05)
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            STATS["aborted"] += 1


def call(base, path, *, method="GET", payload=None, status=200):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=30)
    except HTTPError as error:
        response = error
    with response:
        data = response.read()
        assert response.status == status, (method, path, response.status, status, data[:400])
        return json.loads(data) if data else None


def tokens(base, run_id):
    """Read a run's token stream to its end: ({node_id: text}, [arrival times], end state)."""
    text, times, state, name = {}, [], None, None
    request = Request(f"{base}/api/runs/{run_id}/tokens/stream", headers={"Accept": "text/event-stream"})
    with urlopen(request, timeout=60) as response:
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                data = json.loads(line[5:].strip())
                if name in {"token", "snapshot"}:
                    text[data["node_id"]] = text.get(data["node_id"], "") + data.get("delta", data.get("text", ""))
                    times.append(time.monotonic())
                if name == "end":
                    state = data["state"]
                    break
    return text, times, state


def provider(base, provider_id, model_id, mock, classification="standard"):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible", "classification": classification,
        "locality": "local", "model_id": model_id, "base_url": f"{mock}/v1", "enabled": True})


def flow(workflow_id, node):
    return {"workflow": {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, node],
        "edges": [{"from": "start", "from_port": "main", "to": node["id"], "to_port": "main"}]},
        "expected_revision": None}


def nodes(model):
    """One workflow per node kind, each calling `model`'s provider."""
    return {
        "router": {"id": "route", "kind": "router", "router": {
            "strategy": "fallback_chain", "fallback_on_refusal": True, "provider_chain": [model],
            "default_provider_id": model, "prompt": "Route this.", "rules": []}},
        "crew": {"id": "team", "kind": "crew", "crew": {
            "mode": "sequential", "rounds": 1, "task_prompt": "Plan a launch.", "members": [
                {"id": "planner", "name": "Planner", "role": "Planner", "provider_id": model, "system_prompt": "Plan."},
                {"id": "critic", "name": "Critic", "role": "Critic", "provider_id": model, "system_prompt": "Critique."}]}},
        "compare": {"id": "arena", "kind": "compare", "compare": {
            "prompt": "Answer briefly.", "strategy": "manual_pick", "candidates": [
                {"id": "one", "provider_id": model}, {"id": "two", "provider_id": model}]}},
        "loop": {"id": "each", "kind": "loop", "loop": {
            "items_path": "items", "item_var": "item", "mode": "sequential", "max_iterations": 5,
            "action_kind": "llm", "continue_on_error": False, "provider_id": model, "prompt": "Describe {{item}}",
            "fallback_items": ["first", "second"]}},
        "agent": {"id": "worker", "kind": "agent", "agent": {
            "provider_id": model, "harness": "openai_compatible", "prompt": "Summarise the input.",
            "output_field": "reply", "allowed_tools": []}},
    }


def start(base, workflow_id, payload=None):
    return call(base, "/api/runs", method="POST", status=202,
                payload={"workflow_id": workflow_id, "input": payload or {}})["run_id"]


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase44.sqlite"
            with launch(test_binary(), database) as base:
                provider(base, "p44-fast", "fast-model", mock_base)
                provider(base, "p44-slow", "slow-model", mock_base)
                calls = {"router": 1, "crew": 2, "compare": 2, "loop": 2, "agent": 1}
                for kind, node in nodes("p44-fast").items():
                    call(base, "/api/workflows", method="POST", status=201, payload=flow(f"p44-{kind}", node))
                    before = dict(STATS)
                    run_id = start(base, f"p44-{kind}")
                    text, times, state = tokens(base, run_id)
                    assert state == "succeeded", (kind, state, call(base, f"/api/runs/{run_id}"))
                    assert list(text) == [node["id"]], (kind, text)
                    shown = text[node["id"]]
                    # Each model call is introduced by a line naming provider and model, then its tokens.
                    assert shown.count("▸ p44-fast · fast-model\n") == calls[kind], (kind, shown)
                    assert shown.count("".join(WORDS)) == calls[kind], (kind, shown)
                    assert STATS["streamed"] - before["streamed"] == calls[kind], (kind, STATS, before)
                    assert STATS["plain"] == before["plain"], f"{kind} made a call without streaming"
                    # Tokens arrive while the provider is still writing, not all at the end.
                    assert times[-1] - times[0] >= 0.08, (kind, times[-1] - times[0])
                    run = call(base, f"/api/runs/{run_id}")
                    assert "".join(WORDS) in json.dumps(run), (kind, run)

                # Cancelling the run stops the provider call in flight, for each kind.
                for index, (kind, node) in enumerate(nodes("p44-slow").items(), start=1):
                    call(base, "/api/workflows", method="POST", status=201, payload=flow(f"p44-slow-{kind}", node))
                    before = STATS["slow_chunks"]
                    run_id = start(base, f"p44-slow-{kind}")
                    deadline = time.time() + 10
                    while STATS["slow_chunks"] < before + 3 and time.time() < deadline:
                        time.sleep(0.02)
                    assert STATS["slow_chunks"] >= before + 3, (kind, "the slow call never started")
                    cancelled = call(base, f"/api/runs/{run_id}/cancel", method="POST", payload={})
                    assert cancelled["state"] == "cancelled", (kind, cancelled)
                    deadline = time.time() + 5
                    while STATS["aborted"] < index and time.time() < deadline:
                        time.sleep(0.05)
                    assert STATS["aborted"] == index, (kind, STATS)
                    assert STATS["slow_chunks"] - before < 60, (kind, "the provider kept streaming after cancel")
                    _, _, state = tokens(base, run_id)
                    assert state == "cancelled", (kind, state)
                    assert call(base, f"/api/runs/{run_id}")["state"] == "cancelled"
            with sqlite3.connect(database) as connection:
                version = connection.execute("PRAGMA user_version").fetchone()[0]
                assert version == 62, version
    finally:
        mock.shutdown()
    print(json.dumps({"studio_phase44_streaming_nodes": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
