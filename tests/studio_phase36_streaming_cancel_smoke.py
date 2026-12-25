"""Exercise token streaming and cancellation for chat, Arena, and llm nodes."""

import base64
import json
import sqlite3
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORDS = ["alpha ", "beta ", "gamma ", "delta"]
SLOW_CHUNKS = 200
STATS = {"aborted": 0, "slow_chunks": 0, "http_started": 0, "http_finished": 0}
SEEN = []
PNG_1X1 = (
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
)
PERSONA = "You are Raymond, a terse concierge."


class MockHandler(BaseHTTPRequestHandler):
    """OpenAI-compatible stub: streams SSE deltas, or plain JSON for `plain` models."""

    def log_message(self, format, *args):
        return

    def do_GET(self):
        """Slow endpoint for the http node: answers after 8 s unless the caller hangs up."""
        STATS["http_started"] += 1
        try:
            for _ in range(80):
                time.sleep(0.1)
                self.connection.settimeout(0.001)
                try:
                    if self.connection.recv(1, 2) == b"":  # MSG_PEEK: peer closed
                        STATS["aborted"] += 1
                        return
                except (BlockingIOError, TimeoutError, OSError):
                    pass
            self.connection.settimeout(None)
            body = b'{"slow": true}'
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            STATS["http_finished"] += 1
        except (BrokenPipeError, ConnectionResetError):
            STATS["aborted"] += 1

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        SEEN.append(request)
        model = str(request.get("model", ""))
        if "plain" in model or not request.get("stream"):
            body = json.dumps({"choices": [{"message": {"content": "plain reply"}}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        slow = "slow" in model
        chunks = [f"tok{index} " for index in range(SLOW_CHUNKS)] if slow else WORDS
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for chunk in chunks:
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
        raw = response.read()
        assert response.status == status, (path, response.status, status, raw)
        return json.loads(raw) if raw else None


def sse(base, path, payload=None, on_event=None):
    """Read a server-sent event stream to its end; returns [(event, data), ...]."""
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Accept": "text/event-stream"}
    if body is not None:
        headers["Content-Type"] = "application/json"
    events = []
    with urlopen(Request(base + path, body, headers, method="POST" if body else "GET"), timeout=60) as response:
        assert response.status == 200, response.status
        assert response.headers.get_content_type() == "text/event-stream", response.headers
        name = None
        for raw in response:
            line = raw.decode().rstrip("\n")
            if line.startswith("event:"):
                name = line[6:].strip()
            elif line.startswith("data:") and name:
                item = (name, json.loads(line[5:].strip()), time.monotonic())
                events.append(item)
                if on_event:
                    on_event(*item[:2])
                name = None
    return events


def named(events, name):
    return [data for event, data, _ in events if event == name]


def provider(base, provider_id, model_id, mock_base, classification="standard"):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": provider_id, "name": provider_id, "kind": "openai_compatible",
        "classification": classification, "locality": "local",
        "model_id": model_id, "base_url": f"{mock_base}/v1", "enabled": True,
    })


def llm_workflow(workflow_id, provider_id):
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {"id": "ask", "kind": "llm", "model": {"provider_id": provider_id, "prompt": "Say the words."}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"}],
    }


def wait_run(base, run_id, timeout=20):
    deadline = time.time() + timeout
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "failed", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def wait_aborted(expected, timeout=5):
    deadline = time.time() + timeout
    while time.time() < deadline and STATS["aborted"] < expected:
        time.sleep(0.05)
    assert STATS["aborted"] >= expected, STATS
    assert STATS["slow_chunks"] < SLOW_CHUNKS * expected, STATS


def cancel_after_tokens(base, count=3):
    seen = {"tokens": 0, "stream_id": None, "done": False}

    def on_event(name, data):
        if name == "start":
            seen["stream_id"] = data["stream_id"]
        if name == "token":
            seen["tokens"] += 1
            if seen["tokens"] == count and not seen["done"]:
                seen["done"] = True
                cancelled = call(base, f"/api/streams/{seen['stream_id']}/cancel", method="POST", payload={})
                assert cancelled["cancelled"] is True, cancelled
    return on_event


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp, launch(binary, Path(tmp) / "phase36.sqlite") as base:
            provider(base, "phase36-fast", "fast-standard", mock_base)
            provider(base, "phase36-abl", "fast-abliterated", mock_base, "abliterated")
            provider(base, "phase36-slow", "slow-standard", mock_base)
            provider(base, "phase36-plain", "plain-standard", mock_base)

            # Chat: tokens arrive one by one, spread over time, and the reply is stored.
            session = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "title": "Streaming", "mode": "direct_model",
                "provider_id": "phase36-fast", "model_id": "fast-standard"})
            path = f"/api/chat/sessions/{session['id']}/messages/stream"
            events = sse(base, path, {"content": "stream please"})
            order = [name for name, _, _ in events]
            assert order[0] == "start" and order[-1] == "done", order
            assert named(events, "start")[0]["user"]["content"] == "stream please", events[0]
            assert [item["delta"] for item in named(events, "token")] == WORDS, events
            stamps = [stamp for name, _, stamp in events if name == "token"]
            assert stamps[-1] - stamps[0] >= 0.1, stamps
            done = named(events, "done")[0]
            assert done["cancelled"] is False and done["assistant"]["content"] == "".join(WORDS), done
            assert len(done["messages"]) == 2, done

            # A provider that ignores `stream` still answers, as a single delta.
            call(base, f"/api/chat/sessions/{session['id']}", method="PATCH",
                 payload={"provider_id": "phase36-plain", "model_id": "plain-standard"})
            plain = sse(base, path, {"content": "no stream"})
            assert [item["delta"] for item in named(plain, "token")] == ["plain reply"], plain
            assert named(plain, "done")[0]["assistant"]["content"] == "plain reply", plain

            # Chat cancel: the provider call is killed and the partial text is kept.
            call(base, f"/api/chat/sessions/{session['id']}", method="PATCH",
                 payload={"provider_id": "phase36-slow", "model_id": "slow-standard"})
            started = time.monotonic()
            stopped = sse(base, path, {"content": "long answer"}, cancel_after_tokens(base))
            assert time.monotonic() - started < SLOW_CHUNKS * 0.05 / 2, "cancel did not stop the stream"
            done = named(stopped, "done")[0]
            partial = done["assistant"]["content"]
            assert done["cancelled"] is True and partial.startswith("tok0 tok1 tok2"), done
            assert len(named(stopped, "token")) < SLOW_CHUNKS // 2, len(stopped)
            wait_aborted(1)
            call(base, "/api/streams/stream-unknown/cancel", method="POST", payload={}, status=404)
            call(base, f"/api/chat/sessions/{session['id']}/messages/stream", method="POST",
                 payload={"content": "   "}, status=400)

            # The non-streaming endpoint is unchanged.
            call(base, f"/api/chat/sessions/{session['id']}", method="PATCH",
                 payload={"provider_id": "phase36-fast", "model_id": "fast-standard"})
            classic = call(base, f"/api/chat/sessions/{session['id']}/messages", method="POST",
                           payload={"content": "classic"})
            assert classic["assistant"]["content"] == "plain reply", classic

            # Arena: standard and abliterated candidates stream into their own cards.
            arena = sse(base, "/api/arena/run/stream", {
                "prompt": "arena prompt",
                "candidates": [{"provider_id": "phase36-fast"}, {"provider_id": "phase36-abl"}]})
            assert [item["candidate_index"] for item in named(arena, "candidate_start")] == [0, 1], arena
            for index in (0, 1):
                deltas = [item["delta"] for item in named(arena, "token") if item["candidate_index"] == index]
                assert deltas == WORDS, (index, deltas)
            run = named(arena, "done")[0]["run"]
            assert [item["status"] for item in run["results"]] == ["ok", "ok"], run
            assert {item["model_tier"] for item in run["candidates"]} == {"standard", "abliterated"}, run
            assert call(base, f"/api/arena/runs/{run['id']}")["id"] == run["id"]

            # Arena cancel: the slow candidate stops and later candidates are skipped.
            halted = sse(base, "/api/arena/run/stream", {
                "prompt": "arena cancel",
                "candidates": [{"provider_id": "phase36-slow"}, {"provider_id": "phase36-fast"}]},
                cancel_after_tokens(base))
            done = named(halted, "done")[0]
            assert done["cancelled"] is True, done
            assert [item.get("error") for item in done["run"]["results"]] == ["cancelled", "cancelled"], done
            assert len(named(halted, "candidate_start")) == 1, halted
            wait_aborted(2)

            # Canvas llm node: tokens stream per run and the node output is the full text.
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": llm_workflow("phase36-llm", "phase36-fast"), "expected_revision": None})
            admitted = call(base, "/api/runs", method="POST", status=202,
                            payload={"workflow_id": "phase36-llm", "input": {}})
            tokens = sse(base, f"/api/runs/{admitted['run_id']}/tokens/stream")
            text = "".join(item.get("delta", item.get("text", "")) for name, item, _ in tokens
                           if name in {"token", "snapshot"})
            assert text == "".join(WORDS), tokens
            assert all(item["node_id"] == "ask" for item in named(tokens, "token")), tokens
            assert named(tokens, "end")[0]["state"] == "succeeded", tokens
            finished = wait_run(base, admitted["run_id"])
            assert finished["output"]["ask"]["reply"] == "".join(WORDS), finished

            # POST /api/runs/{id}/cancel kills the model call in flight.
            call(base, "/api/workflows", method="POST", status=201,
                 payload={"workflow": llm_workflow("phase36-llm-slow", "phase36-slow"), "expected_revision": None})
            slow = call(base, "/api/runs", method="POST", status=202,
                        payload={"workflow_id": "phase36-llm-slow", "input": {}})
            before = STATS["slow_chunks"]
            deadline = time.time() + 10
            while STATS["slow_chunks"] < before + 3 and time.time() < deadline:
                time.sleep(0.02)
            assert call(base, f"/api/runs/{slow['run_id']}/cancel", method="POST", payload={})["state"] == "cancelled"
            wait_aborted(3)
            ended = sse(base, f"/api/runs/{slow['run_id']}/tokens/stream")
            assert named(ended, "end")[0]["state"] == "cancelled", ended
            assert call(base, f"/api/runs/{slow['run_id']}")["state"] == "cancelled"

            # Workflow-mode chat relays node tokens and links the run.
            thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "title": "Workflow stream", "mode": "workflow", "workflow_id": "phase36-llm"})
            flow = sse(base, f"/api/chat/sessions/{thread['id']}/messages/stream", {"content": "go"})
            run_id = named(flow, "run")[0]["run_id"]
            assert [item["delta"] for item in named(flow, "token")] == WORDS, flow
            assert named(flow, "done")[0]["assistant"]["run_id"] == run_id, flow
            call(base, "/api/runs/999999/tokens/stream", status=404)

            # The classic endpoint streams too when the client asks for SSE.
            negotiated = sse(base, f"/api/chat/sessions/{session['id']}/messages", {"content": "negotiate"})
            assert [item["delta"] for item in named(negotiated, "token")] == WORDS, negotiated

            # Persona: stored on the session, sent as a system message, kept by forks.
            persona = call(base, "/api/chat/sessions", method="POST", status=201, payload={
                "title": "Persona", "mode": "direct_model", "provider_id": "phase36-fast",
                "model_id": "fast-standard", "system_prompt": PERSONA})
            assert persona["system_prompt"] == PERSONA, persona
            turn = call(base, f"/api/chat/sessions/{persona['id']}/messages", method="POST",
                        payload={"content": "who are you"})
            assert SEEN[-1]["messages"][0] == {"role": "system", "content": PERSONA}, SEEN[-1]
            assert SEEN[-1]["messages"][1]["role"] == "user", SEEN[-1]
            fork = call(base, f"/api/chat/sessions/{persona['id']}/fork", method="POST",
                        payload={"from_message_id": turn["user"]["id"]}, status=201)
            forked = fork.get("session", fork)
            assert call(base, f"/api/chat/sessions/{forked['id']}")["system_prompt"] == PERSONA, fork
            cleared = call(base, f"/api/chat/sessions/{persona['id']}", method="PATCH", payload={"system_prompt": ""})
            assert "system_prompt" not in cleared, cleared
            call(base, f"/api/chat/sessions/{persona['id']}", method="PATCH", status=400,
                 payload={"system_prompt": "use sk-phase36secretsecretsecret"})
            sse(base, f"/api/chat/sessions/{persona['id']}/messages/stream", {"content": "no persona"})
            assert SEEN[-1]["messages"][0]["role"] == "user", SEEN[-1]

            # Direct chat sends vault images to the model and documents as prompt text.
            image = call(base, "/api/files/upload", method="POST", payload={
                "filename": "dot.png", "mime_type": "image/png", "content_base64": PNG_1X1})
            note = call(base, "/api/files/upload", method="POST", payload={
                "filename": "note.txt", "mime_type": "text/plain",
                "content_base64": base64.b64encode(b"The vault note says heliotrope.").decode()})
            ids = [item["file"]["id"] if "file" in item else item["id"] for item in (image, note)]
            sse(base, f"/api/chat/sessions/{persona['id']}/messages/stream", {
                "content": "describe the attachments",
                "attachments": [{"file_id": ids[0], "kind": "image"}, {"file_id": ids[1]}]})
            content = SEEN[-1]["messages"][0]["content"]
            assert isinstance(content, list), SEEN[-1]
            assert any(block.get("type") == "image_url"
                       and block["image_url"]["url"].startswith("data:image/png;base64,") for block in content), content
            assert "heliotrope" in content[0]["text"], content

            # Cancelling a run aborts an http node request that is still in flight.
            call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": {
                "schema_version": 26, "id": "phase36-http-slow", "name": "slow http", "permission_mode": "full_access",
                "nodes": [
                    {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
                    {"id": "fetch", "kind": "http", "http": {
                        "method": "GET", "url": f"{mock_base}/slow", "timeout_ms": 20000,
                        "allow_private_hosts": True}},
                ],
                "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}]}})
            fetch = call(base, "/api/runs", method="POST", status=202,
                         payload={"workflow_id": "phase36-http-slow", "input": {}})
            deadline = time.time() + 10
            while STATS["http_started"] < 1 and time.time() < deadline:
                time.sleep(0.02)
            assert STATS["http_started"] == 1, STATS
            aborted = STATS["aborted"]
            call(base, f"/api/runs/{fetch['run_id']}/cancel", method="POST", payload={})
            wait_aborted(aborted + 1)
            assert STATS["http_finished"] == 0, STATS

            version = sqlite3.connect(Path(tmp) / "phase36.sqlite").execute("PRAGMA user_version").fetchone()[0]
            assert version == 53, version
    finally:
        mock.shutdown()


if __name__ == "__main__":
    main()
