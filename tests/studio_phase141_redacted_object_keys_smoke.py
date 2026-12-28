"""Credential-shaped object keys must not survive HTTP/agent redaction."""
import json
import os
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory

from server_harness import launch, test_binary
from studio_phase60_stop_and_respond_smoke import call, chain, run_to_end, save, step
from studio_phase53_session_sandbox_smoke import flow, provider

KEY = "sk-" + "p6Q7" * 6
BODY = {"nested": [{KEY: "drop-value", "[redacted-key]": "keep", "plain": "visible"}]}
FOLLOWUPS = []


class Stub(BaseHTTPRequestHandler):
    def log_message(self, *_):
        return

    def respond(self, value):
        raw = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        self.respond(BODY)

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        user = next(m["content"] for m in request["messages"] if m["role"] == "user")
        if not isinstance(user, str):
            user = json.dumps(user)
        if "Tool results so far" in user:
            FOLLOWUPS.append(user)
            reply = "done"
        else:
            reply = json.dumps({"tool": "fs_list", "arguments": {
                "path": ".", "extra": {KEY: "drop-value", "[redacted-key]": "keep"},
            }})
        self.respond({"choices": [{"message": {"role": "assistant", "content": reply}}]})


def clean(value):
    encoded = json.dumps(value)
    assert KEY[3:] not in encoded, "credential-shaped object key reached a response"
    assert "drop-value" not in encoded, "value of a credential-shaped key reached a response"


def http_output(run):
    assert run["state"] == "succeeded", run["state"]
    clean(run)
    item = step(run, "get")["output"]["body_json_or_text"]["nested"][0]
    assert item == {"[redacted-key]": "keep", "[redacted-key]_": "[redacted]", "plain": "visible"}, item


def linked(base, workflow):
    thread = call(base, "/api/chat/sessions", method="POST", status=201, payload={
        "mode": "workflow", "workflow_id": workflow, "title": "Redaction regression",
    })
    turn = call(base, f"/api/chat/sessions/{thread['id']}/messages", method="POST",
                payload={"content": "Exercise redaction"})
    clean(turn)
    return call(base, f"/api/runs/{turn['assistant']['run_id']}")


def main():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    previous = os.environ.get("REDDINGTON_AGENT_WORKSPACE")
    try:
        with TemporaryDirectory() as folder:
            root = Path(folder) / "workspace"
            root.mkdir()
            (root / "ordinary.txt").write_text("visible")
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = str(root)
            address = f"http://127.0.0.1:{server.server_address[1]}"
            with launch(test_binary(), Path(folder) / "p141.sqlite") as base:
                save(base, chain("p141-http", [{"id": "get", "kind": "http", "http": {
                    "method": "GET", "url": address + "/json", "allow_private_hosts": True,
                    "timeout_ms": 5000}}]))
                http_output(run_to_end(base, "p141-http", {}))
                http_output(linked(base, "p141-http"))
                provider(base, address)
                save(base, flow("p141-agent", "key141", sandbox="shared"))
                graph = run_to_end(base, "p141-agent", {})
                assert graph["state"] == "succeeded"
                clean(graph)
                chat = linked(base, "p141-agent")
                assert chat["state"] == "succeeded"
                for run in (graph, chat):
                    trace = call(base, f"/api/runs/{run['id']}/agent-steps?node_id=worker")
                    clean(trace)
                assert len(FOLLOWUPS) == 2, len(FOLLOWUPS)
                for prompt in FOLLOWUPS:
                    clean(prompt)
                    assert "[redacted-key]_" in prompt and "ordinary.txt" in prompt
    finally:
        server.shutdown()
        server.server_close()
        if previous is None:
            os.environ.pop("REDDINGTON_AGENT_WORKSPACE", None)
        else:
            os.environ["REDDINGTON_AGENT_WORKSPACE"] = previous
    print(json.dumps({"studio_phase141_redacted_object_keys": "passed"}))


if __name__ == "__main__":
    main()
