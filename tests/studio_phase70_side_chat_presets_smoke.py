"""A side chat a model answers, and MCP presets that can start."""
import json
import os
import sqlite3
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, step

RETRY = {"max_retries": 0, "backoff_ms": 10}
SEEN = []
FIRST, SECOND = "first-secret-value", "second-secret-value"


class Model(BaseHTTPRequestHandler):
    """Answers with how many user turns it was shown, and keeps what it was sent."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
        SEEN.append(request["messages"])
        text = json.dumps(request["messages"])
        reply = f"answer {text.count('User: ')} with a key sk-abcdefghijklmnopqrstuvwx"
        if request.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            frame = json.dumps({"choices": [{"delta": {"content": reply}}]})
            self.wfile.write(f"data: {frame}\n\ndata: [DONE]\n\n".encode())
            self.wfile.flush()
            return
        body = json.dumps({"choices": [{"message": {"content": reply}, "finish_reason": "stop"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def side_chat(base, model):
    thread = call(base, "/api/side-chat/threads", method="POST", status=201,
                  payload={"title": "Beside the run", "workflow_id": None, "session_id": "studio"})
    ask = f"/api/side-chat/threads/{thread['id']}/messages"

    # Nothing answers: the only providers are the built-in ones, with nothing behind them. The
    # message is refused and nothing is stored. It used to be "answered" with a fixed sentence.
    silent = call(base, ask, method="POST", status=409, payload={"content": "Is anyone there?", "role": "user"})
    assert ("no model provider can answer the side chat" in silent["message"]
            or "no provider answered the side chat" in silent["message"]), silent
    assert call(base, ask) == [], "a message was stored"

    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p70-model", "name": "p70", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": True})
    call(base, "/api/model-providers", method="POST", status=201, payload={
        "id": "p70-off", "name": "p70 off", "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": "stand-in", "base_url": model, "enabled": False})

    # A registered provider is asked before the built-in ones, and its answer is what is stored.
    first = call(base, ask, method="POST", status=201, payload={"content": "What does this workflow do?", "role": "user"})
    assert first["provider_id"] == "p70-model", first
    assert first["assistant"]["content"].startswith("answer 1"), first
    # A key in the model's text is not stored.
    assert "sk-abcdefghijklmnopqrstuvwx" not in json.dumps(first), first
    system = next(item["content"] for item in SEEN[-1] if item["role"] == "system")
    assert "Beside the run" in system and "Nothing you say changes a workflow or a run" in system, system

    # The model is shown the thread so far.
    second = call(base, ask, method="POST", status=201,
                  payload={"content": "And the second step?", "role": "user", "provider_id": "p70-model"})
    assert second["assistant"]["content"].startswith("answer 2"), second
    sent = json.dumps(SEEN[-1])
    assert "What does this workflow do?" in sent and "And the second step?" in sent, sent
    stored = call(base, ask)
    assert [item["role"] for item in stored] == ["user", "assistant", "user", "assistant"], stored
    assert [item["created_at"] for item in stored] == sorted(item["created_at"] for item in stored), stored

    # A provider that is named and cannot be called is refused by name; a bad message is refused too.
    off = call(base, ask, method="POST", status=409, payload={"content": "Hello?", "role": "user", "provider_id": "p70-off"})
    assert "p70-off cannot answer" in off["message"], off
    call(base, ask, method="POST", status=404, payload={"content": "Hello?", "role": "user", "provider_id": "p70-nowhere"})
    call(base, ask, method="POST", status=400, payload={"content": "x", "role": "assistant"})
    assert len(call(base, ask)) == 4

    # The workspace's default provider goes first.
    call(base, "/api/workspaces", method="POST", status=201,
         payload={"id": "p70-space", "name": "P70", "default_provider_id": "p70-model"})
    scoped = call(base, "/api/side-chat/threads?workspace_id=p70-space", method="POST", status=201,
                  payload={"title": "In a workspace", "workflow_id": None, "session_id": "studio"})
    turn = call(base, f"/api/side-chat/threads/{scoped['id']}/messages", method="POST", status=201,
                payload={"content": "Which model is this?", "role": "user"})
    assert turn["provider_id"] == "p70-model", turn


def presets(base):
    catalog = {item["id"]: item for item in call(base, "/api/integrations/mcp-catalog")["presets"]}
    # The reference servers need a second variable (Slack) or the secret as an argument (Postgres):
    # the commands say so by name. They used to be offered as ready and could not start.
    assert catalog["slack"]["command"].startswith("SLACK_TEAM_ID={env:SLACK_TEAM_ID} npx "), catalog["slack"]
    assert catalog["slack"]["api_key_env"] == "SLACK_BOT_TOKEN" and "SLACK_TEAM_ID" in catalog["slack"]["notes"]
    assert catalog["postgres"]["command"].endswith("server-postgres {env:DATABASE_URL}"), catalog["postgres"]
    assert catalog["google-drive"]["ready"] is False and "command" not in {
        key for key, value in catalog["google-drive"].items() if value}, catalog["google-drive"]


def stdio_environment(base):
    fixture = Path(__file__).parent / "fixtures" / "mcp_stdio_env.py"
    command = f"P70_SECOND={{env:P70_SECOND}} {sys.executable} {fixture} --dsn {{env:P70_SECOND}}"
    made = call(base, "/api/mcp-connectors", method="POST", status=201, payload={
        "id": "p70-env", "name": "Env server", "transport": "stdio", "command": command,
        "api_key_env": "P70_FIRST", "enabled": True})
    # The connector holds names. No value is stored or returned.
    assert SECOND not in json.dumps(made) and FIRST not in json.dumps(made), made
    checked = call(base, "/api/mcp-connectors/p70-env/check", method="POST", payload={})
    assert checked["ok"] is True and checked["tools"] == 1, checked

    node = {"id": "report", "kind": "mcp_tool", "retry": RETRY,
            "mcp_tool": {"connector_id": "p70-env", "tool_name": "report"}}
    call(base, "/api/workflows", method="POST", status=201,
         payload={"workflow": chain("p70-report", [node]), "expected_revision": None})
    run = run_to_end(base, "p70-report", {})
    output = step(run, "report")["output"]
    assert run["state"] == "succeeded", run
    # Both variables reached the server, one of them as an argument too; nothing else did.
    assert output["mcp_structured"] == {"held": {"P70_FIRST": True, "P70_SECOND": True},
                                        "argument_matches": True, "inherited_other": False}, output
    assert SECOND not in json.dumps(run) and FIRST not in json.dumps(run), "a value is in the run"

    # A variable that is not set is named in the reason, and the server is not started.
    call(base, "/api/mcp-connectors", method="POST", status=201, payload={
        "id": "p70-unset", "name": "Unset", "transport": "stdio",
        "command": f"{sys.executable} {fixture} --dsn {{env:P70_UNSET}}", "enabled": True})
    unset = call(base, "/api/mcp-connectors/p70-unset/check", method="POST", payload={})
    assert unset["ok"] is False and any("P70_UNSET is not set" in issue for issue in unset["issues"]), unset


def main():
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    os.environ.update({"REDDINGTON_MCP_STDIO": "1", "P70_FIRST": FIRST, "P70_SECOND": SECOND, "P70_NOT_NAMED": "x"})
    os.environ.pop("P70_UNSET", None)
    try:
        with TemporaryDirectory() as tmp:
            database = Path(tmp) / "side.sqlite"
            with launch(test_binary(), database) as base:
                side_chat(base, f"http://127.0.0.1:{model.server_address[1]}/v1")
                presets(base)
                stdio_environment(base)
            raw = database.read_bytes()
            assert FIRST.encode() not in raw and SECOND.encode() not in raw, "a value is in the database file"
            assert sqlite3.connect(database).execute("pragma user_version").fetchone()[0] == 69
    finally:
        model.shutdown()
    print(json.dumps({"studio_phase70_side_chat_presets": "passed"}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
