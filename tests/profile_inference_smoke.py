"""Exercise authenticated local streaming through the real bridge and a loopback SSE peer."""

from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
from queue import Queue
import select
import sqlite3
from tempfile import TemporaryDirectory
from threading import Thread
from time import monotonic, sleep
from unittest.mock import patch
from urllib.request import Request, urlopen

from identity_smoke import auth_file, call, signin
from server_harness import launch, test_binary
from skills_api_smoke import raw

ROUTE = "/api/agents/alpha/session/model-turns"
BRIDGE = Path(__file__).resolve().parents[1] / "integrations" / "llama_stream.py"


@contextmanager
def peer_server():
    requests = Queue()
    closed = Queue()

    class Peer(BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def frame(self, value):
            self.wfile.write(b"data: " + json.dumps(value).encode() + b"\n\n")
            self.wfile.flush()

        def do_POST(self):
            assert self.path == "/v1/chat/completions"
            payload = json.loads(
                self.rfile.read(int(self.headers["Content-Length"]))
            )
            assert payload["stream"] and payload["max_tokens"] == 96
            assert len(payload["messages"]) == 1 and payload["messages"][0]["role"] == "user"
            prompt = payload["messages"][0]["content"]
            requests.put(prompt)
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Connection", "close")
            self.end_headers()
            if prompt in ("block", "wait-without-chunks"):
                if prompt == "block":
                    self.frame({"choices": [{"delta": {"content": "provisional"}}]})
                ready, _, _ = select.select([self.connection], [], [], 6)
                if ready and not self.connection.recv(1):
                    closed.put(prompt)
                return
            if prompt == "invalid-tool-event":
                self.frame({"choices": [{"delta": {"tool_calls": [{"id": "ignored"}]}}]})
                return
            if prompt == "oversized-output":
                try:
                    for _ in range(6):
                        self.frame({"choices": [{"delta": {"content": "x" * 14000}}]})
                except (BrokenPipeError, ConnectionResetError):
                    pass
                return
            self.frame({"choices": [{"delta": {"content": "Local "}}]})
            self.frame({"choices": [{"delta": {"content": "fixture"}}]})
            self.frame({"choices": [{"delta": {}, "finish_reason": "stop"}],
                        "usage": {"prompt_tokens": 4}})
            self.wfile.write(b"data: [DONE]\n\n")

    with ThreadingHTTPServer(("127.0.0.1", 0), Peer) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_port, requests, closed
        finally:
            server.shutdown()
            thread.join(timeout=3)


def submit(base, token, key, prompt, **attachments):
    body = {"request_key": key, "input": prompt, **attachments}
    request = Request(base + ROUTE, json.dumps(body).encode(),
                      {"Authorization": f"Bearer {token}", "Content-Type": "application/json"})
    response = urlopen(request, timeout=5)
    assert response.status == 202
    assert response.headers["Cache-Control"] == "no-store"
    assert response.headers.get_content_type() == "application/x-ndjson"
    return response


def observed(base, token, key, state, *, route=ROUTE):
    deadline = monotonic() + 4
    while monotonic() < deadline:
        turn = call(base, route + "/" + key, token=token)
        if turn["state"] == state:
            return turn
        sleep(.025)
    raise AssertionError((key, state, turn["state"]))


def complete(base, token, key):
    with submit(base, token, key, key) as response:
        events = [json.loads(line) for line in response]
    assert [event["type"] for event in events] == ["started", "text", "text", "finished"]
    receipt = call(base, ROUTE + "/" + key, token=token)
    assert receipt["id"] == events[0]["turn_id"]
    assert receipt["state"] == "succeeded" and receipt["config_id"] == "fixture-v1"
    assert receipt["result"] == {
        "text": "Local fixture", "finish": "stop",
        "usage": {"prompt_tokens": 4, "completion_tokens": None},
    }
    return receipt


def exercise(base, tokens, requests, closed):
    alpha = signin(base, "alpha", tokens["alpha"])
    beta = signin(base, "beta", tokens["beta"])
    operator = signin(base, "operator", tokens["operator"])
    offered = {model["id"]: model for model in call(base, "/api/models", token=alpha)}
    assert offered["llama-local"]["turn_transport"] == "profile"
    assert offered["llama-local"]["context_attachments"] is False
    assert offered["llama-local"]["context_tokens"] is None
    assert all(m["id"] != "llama-local" for m in call(base, "/api/models", token=beta))
    legacy = Request(base + "/api/inference", b'{"prompt":"operator-fixture"}',
                     {"Authorization": f"Bearer {operator}", "Content-Type": "application/json"})
    with urlopen(legacy, timeout=5) as response:
        assert response.status == 200
        assert [json.loads(line)["type"] for line in response] == ["text", "text", "finished"]
    assert requests.get(timeout=2) == "operator-fixture"
    payload = {"request_key": "first", "input": "first"}
    call(base, ROUTE, method="POST", payload=payload, status=401)
    call(base, ROUTE, token=operator, method="POST", payload=payload, status=403)
    call(base, ROUTE, token=beta, method="POST", payload=payload, status=403)
    call(base, ROUTE.replace("alpha", "beta"), token=beta, method="POST", payload=payload, status=403)
    for injected in ({"tool": {"id": "ignored"}}, {"recall_key": "note"}, {"input": "é" * 2049}):
        expected = 422 if "tool" in injected else 400
        if expected == 422:
            # Axum's response to an unknown JSON field is text.
            raw(base, ROUTE, json.dumps({**payload, **injected}).encode(),
                token=alpha, status=expected)
        else:
            call(base, ROUTE, token=alpha, method="POST", payload={**payload, **injected}, status=expected)
    assert requests.empty()
    first = complete(base, alpha, "first")
    assert requests.get(timeout=2) == "first"
    assert call(base, ROUTE, token=alpha, method="POST", payload=payload) == {
        "reused": True, "turn": first,
    }
    call(base, ROUTE, token=alpha, method="POST", payload={**payload, "input": "changed"}, status=409)
    call(base, ROUTE + "/first", token=beta, status=403)
    call(base, ROUTE + "/first", token=operator, status=403)
    assert requests.empty()

    with submit(base, alpha, "abort", "block") as response:
        assert json.loads(response.readline())["type"] == "started"
        assert json.loads(response.readline())["text"] == "provisional"
        assert requests.get(timeout=2) == "block"
        duplicate = call(base, ROUTE, token=alpha, method="POST",
                         payload={"request_key": "abort", "input": "block"})
        assert duplicate["reused"] and duplicate["turn"]["state"] == "running"
        call(base, ROUTE, token=alpha, method="POST",
             payload={"request_key": "full", "input": "full"}, status=429)
        call(base, ROUTE + "/full", token=alpha, status=404)
    assert closed.get(timeout=4) == "block"
    stopped = observed(base, alpha, "abort", "cancelled")
    assert stopped["reason"] == "disconnected" and stopped["result"] is None
    complete(base, alpha, "full")
    assert requests.get(timeout=2) == "full"

    with submit(base, alpha, "logout", "wait-without-chunks") as response:
        assert json.loads(response.readline())["type"] == "started"
        assert requests.get(timeout=2) == "wait-without-chunks"
        call(base, "/api/session", token=alpha, method="DELETE")
        assert response.readline() == b""
    assert closed.get(timeout=4) == "wait-without-chunks"
    call(base, ROUTE + "/first", token=alpha, status=401)
    alpha = signin(base, "alpha", tokens["alpha"])
    assert call(base, ROUTE + "/first", token=alpha) == first
    assert observed(base, alpha, "logout", "cancelled")["reason"] == "session_ended"

    for prompt, code in (("invalid-tool-event", "provider_failed"), ("oversized-output", "invalid_output")):
        with submit(base, alpha, prompt, prompt) as response:
            frames = [json.loads(line) for line in response]
        assert requests.get(timeout=2) == prompt
        assert frames[-1]["type"] == "error" and frames[-1]["code"] == code
        failed = call(base, ROUTE + "/" + prompt, token=alpha)
        assert failed["state"] == "failed" and failed["result"] is None
    return first


def replay_after_restart(database, tokens, first):
    with sqlite3.connect(database) as connection:
        connection.execute(
            "UPDATE model_turns SET state='running',finished_ms=NULL,result=NULL,reason=NULL,"
            "created_ms=1,deadline_ms=2 WHERE request_key='abort'"
        )
    os.environ.pop("REDDINGTON_LLAMA_PORT")
    with launch(test_binary(), database) as base:
        alpha = signin(base, "alpha", tokens["alpha"])
        assert call(base, ROUTE + "/first", token=alpha) == first
        interrupted = observed(base, alpha, "abort", "interrupted")
        assert interrupted["reason"] == "deadline_elapsed"
        call(base, ROUTE, token=alpha, method="POST",
             payload={"request_key": "first", "input": "first"}, status=403)


def main():
    with TemporaryDirectory(prefix="reddington-profile-model-") as tmp, patch.dict(os.environ), peer_server() as peer:
        root = Path(tmp)
        auth = root / "auth.json"
        tokens = auth_file(auth)
        os.environ.update(REDDINGTON_AUTH_FILE=str(auth), REDDINGTON_MODEL_CONFIG_ID="fixture-v1",
                          REDDINGTON_MODEL_PROFILES="alpha", REDDINGTON_LLAMA_PORT=str(peer[0]),
                          REDDINGTON_MODEL_BRIDGE=str(BRIDGE))
        database = root / "inference.sqlite"
        with launch(test_binary(), database) as base:
            first = exercise(base, tokens, *peer[1:])
        replay_after_restart(database, tokens, first)
    print("Profile inference smoke passed: opt-in, streaming, login cancellation, peer disconnect, bounded output and recovery.")


if __name__ == "__main__":
    main()
