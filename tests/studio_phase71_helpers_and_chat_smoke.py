"""Addresses with an @, a model that refuses temperature, NaN in a body, a replay that
outlasts its request, and specs that name their server as a path."""
import json
import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

RETRY = {"max_retries": 0, "backoff_ms": 10}
SEEN = {"paths": [], "temperature": [], "flaky": 0}

SPEC = {
    "openapi": "3.0.0", "info": {"title": "Pets"}, "servers": [{"url": "/api/v3"}],
    "paths": {"/pets": {"get": {"operationId": "listPets",
                                "summary": "Send `Authorization: Bearer <token>` to list pets"}}},
}


class Outside(BaseHTTPRequestHandler):
    """A model that refuses temperature, and a few plain addresses."""

    def log_message(self, format, *args):
        return

    def answer(self, status, body, content_type="application/json"):
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        SEEN["paths"].append(self.path)
        if self.path.startswith("/nan"):
            return self.answer(200, b'{"reading": NaN, "limit": Infinity}')
        if self.path.startswith("/spec"):
            return self.answer(200, SPEC)
        if self.path.startswith("/flaky"):
            SEEN["flaky"] += 1
            if SEEN["flaky"] == 1:
                # Hangs up without an answer: the step fails.
                self.close_connection = True
                return None
            return self.answer(200, {"attempt": SEEN["flaky"]})
        return self.answer(200, {"path": self.path})

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        SEEN["temperature"].append(request.get("temperature", "absent"))
        if "temperature" in request:
            return self.answer(400, {"error": {"message": "Unsupported value: 'temperature' does not support 0 with this model."}})
        reply = "answered at the model's own temperature"
        if request.get("stream"):
            frame = json.dumps({"choices": [{"delta": {"content": reply}}]})
            return self.answer(200, f"data: {frame}\n\ndata: [DONE]\n\n".encode(), "text/event-stream")
        return self.answer(200, {"choices": [{"message": {"content": reply}, "finish_reason": "stop"}]})


def fetch(node_id, url):
    return {"id": node_id, "kind": "http", "retry": RETRY,
            "http": {"method": "GET", "url": url, "timeout_ms": 5000, "allow_private_hosts": True}}


def addresses(base, outside):
    # An @ in a path or a query is part of the address. Only one before the host is a credential.
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": chain(
        "p71-at", [fetch("author", f"{outside}/@author/post?email=a@b.c"), fetch("nan", f"{outside}/nan")])})
    run = run_to_end(base, "p71-at", {})
    assert run["state"] == "succeeded", run
    assert step(run, "author")["output"]["body_json_or_text"] == {"path": "/@author/post?email=a@b.c"}, step(run, "author")
    # NaN is not JSON: the body comes back as the text it is. The step used to fail on the helper's answer.
    assert step(run, "nan")["output"]["body_json_or_text"] == '{"reading": NaN, "limit": Infinity}', step(run, "nan")
    # A password before the host is refused when the workflow is saved: it used to be stored
    # with the workflow and refused only when the step ran.
    host = outside.split("://", 1)[1]
    for node in (fetch("login", f"http://user:hunter2pw@{host}/x"),
                 {"id": "page", "kind": "web_extract", "web_extract": {"url": "https://user:hunter2pw@example.com/"}}):
        refused = call(base, "/api/workflows", method="POST", status=400, payload={
            "expected_revision": None, "workflow": chain("p71-userinfo", [node])})
        assert "credentials" in refused["message"], refused


def temperature(base, outside):
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p71-strict", "name": "Strict", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "strict", "base_url": outside, "enabled": True})
    thread = call(base, "/api/side-chat/threads", method="POST", status=201,
                  payload={"title": "Strict model", "workflow_id": None, "session_id": "studio"})
    turn = call(base, f"/api/side-chat/threads/{thread['id']}/messages", method="POST", status=201,
                payload={"content": "Are you there?", "role": "user", "provider_id": "p71-strict"})
    # Asked with temperature 0, refused for it, asked once more without it.
    assert turn["assistant"]["content"] == "answered at the model's own temperature", turn
    assert SEEN["temperature"] == [0, "absent"], SEEN["temperature"]


def long_replay(base, outside):
    wait = {"id": "pause", "kind": "wait", "wait_ms": 17_000}
    call(base, "/api/workflows", method="POST", status=201, payload={"expected_revision": None, "workflow": chain(
        "p71-slow", [fetch("flaky", f"{outside}/flaky"), wait])})
    failed = run_to_end(base, "p71-slow", {})
    assert failed["state"] == "dead_letter", failed
    entry = next(item for item in call(base, "/api/dlq?status=open")["entries"] if item["run_id"] == failed["id"])
    started = time.time()
    replay = call(base, f"/api/dlq/{entry['id']}/replay", method="POST", payload={"from_failed_node": False}, timeout=40)
    # The replay outlasts the request. It is reported as running, not as failed again.
    assert replay["ok"] is False and replay["state"] not in {"dead_letter", "failed", "cancelled"}, replay
    assert "still running" in replay["error"] and not replay.get("failed_node_id"), replay
    assert call(base, f"/api/dlq/{entry['id']}")["status"] != "replayed"
    # When the run ends, its entry is settled without anyone asking.
    deadline = time.time() + 30
    while time.time() < deadline:
        detail = call(base, f"/api/dlq/{entry['id']}")
        if detail["status"] == "replayed":
            break
        time.sleep(0.3)
    assert detail["status"] == "replayed" and detail["replayed_run_id"] == replay["run_id"], detail
    assert time.time() - started > 16, "the replay did not outlast the request"
    assert call(base, f"/api/runs/{replay['run_id']}")["state"] == "succeeded"


def specs(base, outside):
    path = "/api/integrations/import-spec"
    # The server is a path: the address comes from `base_url`, or from where the spec was downloaded.
    given = call(base, path, method="POST", payload={"spec": SPEC, "base_url": "https://pets.example/docs", "save": False})
    assert given["base_url"] == "https://pets.example/api/v3", given
    assert given["operations"][0]["node"]["http"]["url"] == "https://pets.example/api/v3/pets", given
    fetched = call(base, path, method="POST", payload={"url": f"{outside}/spec.json", "save": False})
    assert fetched["base_url"] == f"{outside}/api/v3", fetched
    # Without either, the reason says what to send. Operations that could never run used to be stored.
    refused = call(base, path, method="POST", status=400, payload={"spec": SPEC, "save": False})
    assert "relative" in refused["message"] and "base_url" in refused["message"], refused
    # A sentence about the sign-in is left out and said so; the import used to be refused for it.
    assert given["operations"][0]["summary"] == "", given["operations"][0]
    assert any("reads as a credential" in note for note in given["skipped"]), given["skipped"]
    # A password in the server's address is refused, and nothing is stored.
    with_password = {**SPEC, "info": {"title": "Guarded"}, "servers": [{"url": "https://user:hunter2pw@pets.example"}]}
    refused = call(base, path, method="POST", status=400, payload={"spec": with_password})
    assert "user name or password" in refused["message"], refused
    assert not any(item["name"] == "Guarded" for item in call(base, "/api/integrations/packages")["packages"])


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Outside)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    outside = f"http://127.0.0.1:{server.server_address[1]}"
    os.environ["REDDINGTON_ALLOW_LOCAL_WEB_EXTRACT"] = "1"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "p71.sqlite"
            with launch(test_binary(), database) as base:
                addresses(base, outside)
                temperature(base, outside)
                specs(base, outside)
                long_replay(base, outside)
            assert b"hunter2pw" not in database.read_bytes(), "a password from a spec is in the database file"
    finally:
        server.shutdown()
    print(json.dumps({"studio_phase71_helpers_and_chat": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
