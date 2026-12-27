"""Release audit: drive the Studio's critical flows in a real browser.

Needs Node with the `playwright` package and a Chromium it can launch
(`npm install --no-save playwright && npx playwright install chromium`).
Run after `cargo build --locked`:  python3 tests/studio_release_e2e.py
"""

import json
import os
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen

from server_harness import launch, test_binary
from studio_phase86_checkpoint_resume_smoke import flow as checkpoint_flow, stopped

REPLY = "hello from the audit model"
AUDIT = Path(__file__).resolve().parent / "e2e" / "release_audit.cjs"


class Model(BaseHTTPRequestHandler):
    """An OpenAI-compatible endpoint that streams a fixed reply."""

    def log_message(self, format, *args):
        return

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))) or b"{}")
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
        for word in REPLY.split(" "):
            frame = json.dumps({"choices": [{"delta": {"content": word + " "}}]})
            self.wfile.write(f"data: {frame}\n\n".encode())
            self.wfile.flush()
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def post(base, path, payload, token=None):
    headers = {"Content-Type": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    with urlopen(Request(base + path, json.dumps(payload).encode(), headers, method="POST"), timeout=30) as response:
        return json.loads(response.read())


def provider(base, provider_id, mock):
    post(base, "/api/model-providers", {
        "id": provider_id, "name": provider_id, "kind": "openai_compatible", "classification": "standard",
        "locality": "local", "model_id": provider_id, "base_url": f"{mock}/v1", "enabled": True})


def flow(workflow_id, name, provider_id):
    return {"expected_revision": None, "workflow": {
        "schema_version": 26, "id": workflow_id, "name": name, "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}, "position": {"x": 80, "y": 160}},
            {"id": "ask", "kind": "llm", "model": {"provider_id": provider_id, "prompt": "Say hello"},
             "position": {"x": 360, "y": 160}},
            {"id": "mark", "kind": "set", "fields": {"audited": True}, "position": {"x": 640, "y": 160}},
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "ask", "to_port": "main"},
                  {"from": "ask", "from_port": "main", "to": "mark", "to_port": "main"}]}}


def review_flows():
    """Two small workflows the editor checks may change freely."""
    def chain(workflow_id, name, nodes):
        nodes = [{"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}}, *nodes]
        for index, node in enumerate(nodes):
            node["position"] = {"x": 80 + 280 * index, "y": 160}
        edges = [{"from": a["id"], "from_port": "main", "to": b["id"], "to_port": "main"} for a, b in zip(nodes, nodes[1:])]
        return {"expected_revision": None, "workflow": {
            "schema_version": 26, "id": workflow_id, "name": name, "permission_mode": "full_access",
            "nodes": nodes, "edges": edges}}
    return [
        chain("review-flow", "Review flow", [{"id": "alpha", "kind": "set", "fields": {"a": 1}},
                                             {"id": "beta", "kind": "set", "fields": {"b": 2}}]),
        chain("review-memory", "Review memory", [
            {"id": "remember", "kind": "memory",
             "memory": {"operation": "write", "namespace": "notes", "key": "k", "value_path": ["reply"]}},
            {"id": "omega", "kind": "set", "fields": {"b": 2}}]),
    ]


def main():
    binary = test_binary()
    mock = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    mock_base = f"http://127.0.0.1:{mock.server_address[1]}"
    try:
        with TemporaryDirectory() as tmp:
            # A package made on another instance, with a provider this one does not have.
            with launch(binary, Path(tmp) / "source.sqlite") as source:
                provider(source, "partner-model", mock_base)
                post(source, "/api/workflows", flow("shared-flow", "Shared flow", "partner-model"))
                package = post(source, "/api/packages/export",
                               {"id": "audit-kit", "name": "Audit kit", "workflow_ids": ["shared-flow"]})
            members, tokens = [], {}
            for member, role in (("olga", "owner"), ("vera", "viewer")):
                made = json.loads(subprocess.run([str(binary), "auth-entry", member, role],
                                                 capture_output=True, text=True, check=True).stdout)
                members.append(made["entry"])
                tokens[member] = made["token"]
            auth_file = Path(tmp) / "auth.json"
            auth_file.touch(mode=0o600)
            auth_file.write_text(json.dumps(members))

            with launch(binary, Path(tmp) / "studio.sqlite") as base:
                provider(base, "audit-fast", mock_base)
                provider(base, "audit-second", mock_base)
                post(base, "/api/workflows", flow("audit-flow", "Audit flow", "audit-fast"))
                for document in review_flows():
                    post(base, "/api/workflows", document)
                post(base, "/api/workflows", {"workflow": checkpoint_flow("audit-checkpoint", manual=False),
                                              "expected_revision": None})
                original, checkpoint = stopped(base, "audit-checkpoint")
                os.environ["REDDINGTON_AUTH_FILE"] = str(auth_file)
                try:
                    with launch(binary, Path(tmp) / "team.sqlite") as auth_base:
                        session = post(auth_base, "/api/session", {"id": "olga", "token": tokens["olga"]})["token"]
                        post(auth_base, "/api/workflows", flow("team-flow", "Team flow", "llama-local"), session)
                        config = {
                            "base": base, "authBase": auth_base, "tokens": tokens, "reply": REPLY,
                            "workflow": "audit-flow", "workflowName": "Audit flow", "nodeCount": 3,
                            "provider": "audit-fast", "secondProvider": "audit-second",
                            "packageJson": json.dumps(package), "packageNodeCount": 3,
                            "packageWorkflow": "shared-flow", "packageProvider": "partner-model",
                            "checkpoint": checkpoint, "checkpointSource": original["id"],
                        }
                        done = subprocess.run(["node", str(AUDIT)], capture_output=True, text=True, timeout=300,
                                              env={**os.environ, "REDDINGTON_E2E": json.dumps(config)})
                finally:
                    del os.environ["REDDINGTON_AUTH_FILE"]
    finally:
        mock.shutdown()
    if "Cannot find module 'playwright'" in done.stderr:
        print("The browser audit needs Node's `playwright` package: npm install --no-save playwright", file=sys.stderr)
        return 2
    try:
        report = json.loads(done.stdout)
    except json.JSONDecodeError:
        print(done.stdout[-2000:], done.stderr[-3000:], file=sys.stderr)
        return 1
    for item in report["steps"]:
        print(f"{'ok  ' if item['ok'] else 'FAIL'} {item['ms']:>6} ms  {item['name']}  —  {item['detail']}")
    for problem in report["problems"]:
        print(f"PROBLEM {problem}")
    failed = [item for item in report["steps"] if not item["ok"]]
    if failed or report["problems"] or done.returncode:
        return 1
    print(json.dumps({"studio_release_e2e": "passed", "steps": len(report["steps"])}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
