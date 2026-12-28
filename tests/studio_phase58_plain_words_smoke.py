"""Ordinary words that contain a key prefix (`task-1`, `risk-free`,
`Flask-Login`, `network-policy`) are not secrets: they pass through chat,
transform steps, knowledge documents and the guardrail node. Text with the
shape of a key is still refused or redacted in the same places."""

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

# Built at run time: a literal with the shape of a key does not belong in a repository.
KEY = "sk-" + "x1Y2" * 6
PLAIN = "Start with task-1: a risk-free change to Flask-Login, then check disk-usage."
REPLIES = {"plain": PLAIN, "leak": f"The key is {KEY}."}


class Handler(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint whose reply is chosen by the model id."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        reply = REPLIES[request.get("model", "plain")]
        if not request.get("stream"):
            body = json.dumps({"choices": [{"message": {"content": reply}}]}).encode()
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
            for piece in (reply[:20], reply[20:]):
                frame = json.dumps({"choices": [{"delta": {"content": piece}}]})
                self.wfile.write(f"data: {frame}\n\n".encode())
                self.wfile.flush()
            self.wfile.write(b"data: [DONE]\n\n")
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
        return json.loads(data) if data else None


def chain(workflow_id, nodes):
    ordered = [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes]
    return {
        "schema_version": 26, "id": workflow_id, "name": workflow_id, "permission_mode": "full_access",
        "nodes": ordered,
        "edges": [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"}
                  for a, b in zip(ordered, ordered[1:])]}


def save(base, workflow, status=201):
    return call(base, "/api/workflows", method="POST", status=status,
                payload={"workflow": workflow, "expected_revision": None})


def run_to_end(base, workflow_id, payload):
    run_id = call(base, "/api/runs", method="POST", status=202,
                  payload={"workflow_id": workflow_id, "input": payload})["run_id"]
    deadline = time.time() + 40
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in {"succeeded", "dead_letter", "cancelled"}:
            return run
        time.sleep(0.05)
    raise AssertionError(("run did not end", workflow_id, run))


def output(run, node_id):
    return next(item for item in run["steps"] if item["node_id"] == node_id).get("output")


def chat(base, mock):
    for model in ("plain", "leak"):
        call(base, "/api/model-providers", method="POST", status=201, payload={
            "id": f"p58-{model}", "name": model, "kind": "openai_compatible", "classification": "standard",
            "locality": "local", "model_id": model, "base_url": f"{mock}/v1", "enabled": True})
    # A thread may be named with such words, and the model's reply is kept as written.
    thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "title": "Flask-Login questions", "mode": "direct_model", "provider_id": "p58-plain", "model_id": "plain"})
    assert thread["title"] == "Flask-Login questions", thread
    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                payload={"content": "What comes after task-1 on the risk-register?"})
    assert turn["assistant"]["content"] == PLAIN, turn
    stored = call(base, f"/api/chat/sessions/{thread['id']}")
    texts = [message["content"] for message in stored["messages"]]
    assert texts == ["What comes after task-1 on the risk-register?", PLAIN], texts

    # A title or a message with the shape of a key is still refused.
    call(base, "/api/chat/sessions", method="POST", status=400, payload={
        "title": f"my {KEY}", "mode": "direct_model", "provider_id": "p58-plain", "model_id": "plain"})
    call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST", status=400,
         payload={"content": f"remember {KEY}"})
    # And a model that answers with one does not get it stored.
    leaky = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "title": "Leak", "mode": "direct_model", "provider_id": "p58-leak", "model_id": "leak"})
    body = json.dumps({"content": "say it"}).encode()
    try:
        response = urlopen(Request(base + f"/api/chat/sessions/{leaky['id']}/messages", body,
                                   {"Content-Type": "application/json"}, method="POST"), timeout=40)
    except HTTPError as error:
        response = error
    with response:
        answer = response.read().decode(errors="replace")
    assert KEY not in answer, "the reply came back with the key"
    assert KEY not in json.dumps(call(base, f"/api/chat/sessions/{leaky['id']}"))


def workflows(base):
    save(base, chain("p58-shape", [
        {"id": "label", "kind": "transform",
         "transform": {"operation": "template", "template": '{"label":"{{input.text}}"}'}}]))
    run = run_to_end(base, "p58-shape", {"text": "a risk-free task-list"})
    assert run["state"] == "succeeded", run
    assert "a risk-free task-list" in json.dumps(output(run, "label")), output(run, "label")
    # Twice: the second run sees the first one's output in its expression scope.
    run = run_to_end(base, "p58-shape", {"text": "mask-image and kiosk-mode"})
    assert run["state"] == "succeeded", run
    # A key in the data still stops the step, and never reaches the stored output.
    run = run_to_end(base, "p58-shape", {"text": "ok"})
    assert run["state"] == "succeeded"
    run = run_to_end(base, "p58-shape", {"text": "sk-example"})
    assert run["state"] == "dead_letter" and not output(run, "label"), run

    # The guardrail node leaves the words alone and still replaces a key.
    save(base, chain("p58-guard", [{"id": "filter", "kind": "guardrail", "guardrail": {
        "redact_pii": True, "blocked_patterns": [], "required_patterns": [], "max_length": 4000, "action": "redact"}}]))
    words = "a risk-assessment of the network-policy, task-management and framework-agnostic benchmark-suite"
    run = run_to_end(base, "p58-guard", {"prompt": words})
    assert run["state"] == "succeeded", run
    assert output(run, "filter")["prompt"] == words, output(run, "filter")

    # A template or a model prompt may say such words; a template that carries a key is refused at save.
    def template(text):
        return {"id": "label", "kind": "transform",
                "transform": {"operation": "template", "template": json.dumps({"label": text})}}

    def prompt(text):
        return {"id": "ask", "kind": "llm", "model": {"provider_id": "p58-plain", "prompt": text, "output_field": "ask"}}

    save(base, chain("p58-words", [template("task-1 of the risk-register"), prompt("List every task-related risk-free item.")]))
    run = run_to_end(base, "p58-words", {})
    assert run["state"] == "succeeded" and output(run, "ask")["ask"] == PLAIN, run
    refused = save(base, chain("p58-key", [template(KEY)]), status=400)
    assert KEY not in json.dumps(refused), refused
    call(base, "/api/workflows/p58-key", status=404)


def knowledge(base):
    # A document keeps its words; a key in it is replaced, as before.
    created = call(base, "/api/knowledge/documents", method="POST", status=201, payload={
        "id": "p58-css", "title": "CSS notes", "source_type": "paste",
        "content": f"mask-image is a CSS property. Flask-Login handles sessions. Never store {KEY} here."})
    assert created["content"] == "mask-image is a CSS property. Flask-Login handles sessions. Never store [redacted] here.", created
    found = call(base, "/api/knowledge/search", method="POST", payload={"query": "mask-image", "top_k": 3})
    assert "mask-image" in json.dumps(found), found


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    mock = f"http://127.0.0.1:{server.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "phase58.sqlite"
            with launch(test_binary(), database) as base:
                chat(base, mock)
                workflows(base)
                knowledge(base)
            # The key reached no chat, knowledge or workflow table. (A run keeps the input it
            # was started with, so the run ledger is not part of this check.)
            connection = sqlite3.connect(database)
            assert connection.execute("PRAGMA user_version").fetchone()[0] == 73
            tables = [name for (name,) in connection.execute("SELECT name FROM sqlite_master WHERE type='table'")
                      if name.startswith(("chat_", "knowledge_", "workflow_revisions", "workflows"))
                      and not name.endswith(("_data", "_idx", "_docsize", "_config", "_content"))]
            assert {"chat_sessions", "chat_messages"} <= set(tables), tables
            assert any(name.startswith("knowledge_") for name in tables), tables
            for table in tables:
                dump = json.dumps(connection.execute(f"SELECT * FROM {table}").fetchall(), default=str)
                assert KEY not in dump, table
            connection.close()
    finally:
        server.shutdown()
    print(json.dumps({"studio_phase58_plain_words": "passed"}))


if __name__ == "__main__":
    sys.exit(main())
