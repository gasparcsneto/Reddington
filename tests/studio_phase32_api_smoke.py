"""Exercise persisted Cloudroom chat threads and env-only credential profiles."""

import json
import os
import sqlite3
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from tempfile import TemporaryDirectory
from urllib.error import HTTPError
from urllib.request import Request, urlopen

from server_harness import launch, test_binary

WORKSPACE = "phase32-lab"
TOKEN_ENV = "PHASE32_HTTP_TOKEN"
TOKEN_VALUE = "phase32-runtime-token"


def scoped(path, workspace_id=WORKSPACE):
    join = "&" if "?" in path else "?"
    return f"{path}{join}workspace_id={workspace_id}"


def call(base, path, *, method="GET", payload=None, status=200, timeout=20):
    body = None if payload is None else json.dumps(payload).encode()
    headers = {"Content-Type": "application/json"} if body is not None else {}
    try:
        response = urlopen(Request(base + path, body, headers, method=method), timeout=timeout)
    except HTTPError as error:
        response = error
    with response:
        raw = response.read()
        if isinstance(status, (list, tuple, set)):
            assert response.status in status, (path, response.status, status, raw)
        else:
            assert response.status == status, (path, response.status, status, raw)
        content_type = response.headers.get_content_type()
        if not raw or content_type != "application/json":
            return raw
        return json.loads(raw)


def publish(base, workflow, status=201):
    return call(
        base,
        scoped("/api/workflows"),
        method="POST",
        payload={"workflow": workflow, "expected_revision": None},
        status=status,
    )


def chat_workflow():
    return {
        "schema_version": 26,
        "id": "phase32-chat",
        "name": "Phase 32 chat workflow",
        "permission_mode": "full_access",
        "nodes": [
            {
                "id": "start",
                "kind": "trigger",
                "trigger": {"trigger_type": "manual"},
            },
            {
                "id": "shape",
                "kind": "transform",
                "transform": {
                    "operation": "template",
                    "template": '{"reply":"workflow:{{input.prompt}}"}',
                    "output_field": "transformed",
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "shape", "to_port": "main"}],
    }


def http_workflow(profile_id):
    return {
        "schema_version": 14,
        "id": "phase32-http",
        "name": "Phase 32 credential HTTP",
        "permission_mode": "full_access",
        "nodes": [
            {"id": "start", "kind": "trigger", "trigger": {"trigger_type": "manual"}},
            {
                "id": "fetch",
                "kind": "http",
                "http": {
                    "method": "GET",
                    "url": "HTTP_URL_PLACEHOLDER",
                    "timeout_ms": 4000,
                    "allow_private_hosts": True,
                    "credential_profile_id": profile_id,
                },
            },
        ],
        "edges": [{"from": "start", "from_port": "main", "to": "fetch", "to_port": "main"}],
    }


class CaptureHandler(BaseHTTPRequestHandler):
    seen = []

    def log_message(self, format, *args):
        return

    def do_GET(self):
        CaptureHandler.seen.append(self.headers.get("Authorization"))
        encoded = json.dumps({"ok": True, "auth": bool(self.headers.get("Authorization"))}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        raw = self.rfile.read(length)
        request = json.loads(raw.decode() or "{}")
        prompt = ""
        messages = request.get("messages") or []
        if messages:
            prompt = str(messages[0].get("content", ""))
        text = f"direct-model:{prompt[-48:]}"
        encoded = json.dumps({"choices": [{"message": {"content": text}}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(encoded)))
        self.end_headers()
        self.wfile.write(encoded)


def start_mock():
    server = ThreadingHTTPServer(("127.0.0.1", 0), CaptureHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, f"http://{host}:{port}"


def wait_run(base, run_id, wanted, timeout=16):
    import time

    deadline = time.time() + timeout
    run = None
    while time.time() < deadline:
        run = call(base, f"/api/runs/{run_id}")
        if run["state"] in wanted:
            return run
        time.sleep(0.05)
    raise AssertionError(run)


def main():
    binary = test_binary()
    mock, mock_base = start_mock()
    os.environ[TOKEN_ENV] = TOKEN_VALUE
    try:
        with TemporaryDirectory() as directory:
            db = Path(directory) / "phase32.sqlite"
            with launch(binary, db) as base:
                call(
                    base,
                    "/api/workspaces",
                    method="POST",
                    status=201,
                    payload={"id": WORKSPACE, "name": "Phase 32 Lab"},
                )
                publish(base, chat_workflow())

                created = call(
                    base,
                    scoped("/api/chat/sessions"),
                    method="POST",
                    status=201,
                    payload={
                        "title": "Untitled thread",
                        "mode": "workflow",
                        "workflow_id": "phase32-chat",
                    },
                )
                session_id = created["id"]
                listed = call(base, scoped("/api/chat/sessions?q=Untitled"))
                assert any(item["id"] == session_id for item in listed["sessions"]), listed

                turn = call(
                    base,
                    f"/api/chat/sessions/{session_id}/messages",
                    method="POST",
                    payload={"content": "hello cloudroom"},
                    timeout=25,
                )
                assert turn["user"]["role"] == "user", turn
                assert turn["assistant"]["role"] == "assistant", turn
                assert turn["assistant"]["run_id"], turn
                assert turn["assistant"]["trace_nodes"], turn
                assert any(node["node_id"] == "shape" for node in turn["assistant"]["trace_nodes"]), turn
                assert "hello cloudroom" in turn["assistant"]["content"] or "workflow:" in turn["assistant"]["content"], turn
                detail = call(base, f"/api/chat/sessions/{session_id}")
                assert detail["title"] != "Untitled thread", detail
                assert len(detail["messages"]) == 2, detail

                renamed = call(
                    base,
                    f"/api/chat/sessions/{session_id}",
                    method="PATCH",
                    payload={"title": "Pinned thread", "pinned": True},
                )
                assert renamed["title"] == "Pinned thread", renamed
                assert renamed["pinned"] is True, renamed

                call(
                    base,
                    "/api/model-providers",
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase32-direct",
                        "name": "Phase 32 Direct",
                        "kind": "openai_compatible",
                        "classification": "standard",
                        "locality": "local",
                        "model_id": "studio-direct",
                        "base_url": f"{mock_base}/v1",
                        "enabled": True,
                    },
                )
                switched = call(
                    base,
                    f"/api/chat/sessions/{session_id}",
                    method="PATCH",
                    payload={
                        "mode": "direct_model",
                        "provider_id": "phase32-direct",
                        "model_id": "studio-direct",
                    },
                )
                assert switched["mode"] == "direct_model", switched
                model_turn = call(
                    base,
                    f"/api/chat/sessions/{session_id}/messages",
                    method="POST",
                    payload={"content": "direct please"},
                    timeout=25,
                )
                assert "direct-model:" in model_turn["assistant"]["content"], model_turn

                fork_from = detail["messages"][0]["id"]
                forked = call(
                    base,
                    f"/api/chat/sessions/{session_id}/fork",
                    method="POST",
                    status=201,
                    payload={"from_message_id": fork_from},
                )
                assert forked["parent_session_id"] == session_id, forked
                assert forked["forked_from_message_id"] == fork_from, forked
                assert len(forked["messages"]) == 1, forked

                markdown = call(base, f"/api/chat/sessions/{session_id}/export?format=markdown")
                assert b"Pinned thread" in markdown or b"direct-model:" in markdown, markdown
                exported = call(base, f"/api/chat/sessions/{session_id}/export?format=json")
                assert exported["id"] == session_id, exported

                listed_pinned = call(base, scoped("/api/chat/sessions"))
                assert listed_pinned["sessions"][0]["id"] == session_id, listed_pinned

                call(
                    base,
                    scoped("/api/credentials"),
                    method="POST",
                    status=400,
                    payload={
                        "name": "Bad env",
                        "kind": "bearer_token",
                        "env_var_name": "not-valid",
                    },
                )
                call(
                    base,
                    scoped("/api/credentials"),
                    method="POST",
                    status=400,
                    payload={
                        "name": "Raw secret",
                        "kind": "bearer_token",
                        "env_var_name": TOKEN_ENV,
                        "api_key": "sk-should-never-store",
                    },
                )
                profile = call(
                    base,
                    scoped("/api/credentials"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase32-bearer",
                        "name": "Phase 32 Bearer",
                        "kind": "bearer_token",
                        "env_var_name": TOKEN_ENV,
                        "base_url": "https://example.com",
                    },
                )
                assert profile["env_present"] is True, profile
                assert "api_key" not in profile, profile
                encoded_profile = json.dumps(profile)
                assert TOKEN_VALUE not in encoded_profile, encoded_profile
                assert "sk-" not in encoded_profile, encoded_profile

                missing = call(
                    base,
                    scoped("/api/credentials"),
                    method="POST",
                    status=201,
                    payload={
                        "id": "phase32-missing",
                        "name": "Missing Env",
                        "kind": "api_key_header",
                        "env_var_name": "PHASE32_MISSING_TOKEN",
                    },
                )
                assert missing["env_present"] is False, missing

                listed_creds = call(base, scoped("/api/credentials"))
                assert any(item["id"] == "phase32-bearer" and item["env_present"] for item in listed_creds["profiles"]), listed_creds

                tested = call(base, "/api/credentials/phase32-bearer/test", method="POST", payload={})
                assert tested["ready"] is True, tested
                preview = tested["header_preview"]["Authorization"]
                assert preview.startswith("Bearer ") and "••••" in preview, tested
                assert TOKEN_VALUE not in preview, tested

                template = call(base, scoped("/api/credentials/env-template"))
                assert TOKEN_ENV.encode() in template, template
                assert TOKEN_VALUE.encode() not in template, template
                assert b"PHASE32_MISSING_TOKEN=" in template, template

                workflow = http_workflow("phase32-bearer")
                workflow["nodes"][1]["http"]["url"] = f"{mock_base}/secure"
                publish(base, workflow)
                CaptureHandler.seen.clear()
                queued = call(
                    base,
                    "/api/runs",
                    method="POST",
                    status=202,
                    payload={"workflow_id": "phase32-http", "input": {"prompt": "auth"}},
                )
                ran = wait_run(base, queued["run_id"], {"succeeded", "failed", "dead_letter"})
                assert ran["state"] == "succeeded", ran
                assert any(value and value.startswith("Bearer ") for value in CaptureHandler.seen), CaptureHandler.seen

                missing_workflow = http_workflow("phase32-missing")
                missing_workflow["id"] = "phase32-http-missing"
                missing_workflow["nodes"][1]["http"]["url"] = f"{mock_base}/secure"
                publish(base, missing_workflow)
                report = call(
                    base,
                    "/api/workflows/preflight",
                    method="POST",
                    payload={"workspace_id": WORKSPACE, "graph": missing_workflow},
                )
                assert any(
                    check["code"] == "credential_profile_env_missing" and check["severity"] == "warn"
                    for check in report["checks"]
                ), report

                patched = call(
                    base,
                    "/api/credentials/phase32-bearer",
                    method="PATCH",
                    payload={"notes": "env names only"},
                )
                assert patched["notes"] == "env names only", patched

                call(base, f"/api/chat/sessions/{forked['id']}", method="DELETE", status=204)
                call(base, "/api/credentials/phase32-missing", method="DELETE", status=204)

                version = sqlite3.connect(db).execute("PRAGMA user_version").fetchone()[0]
                assert version == 56, version
                tables = {
                    row[0]
                    for row in sqlite3.connect(db).execute(
                        "SELECT name FROM sqlite_master WHERE type='table'"
                    )
                }
                assert {"chat_sessions", "chat_messages", "credential_profiles"} <= tables, tables
                stored = sqlite3.connect(db).execute(
                    "SELECT env_var_name, notes FROM credential_profiles WHERE id='phase32-bearer'"
                ).fetchone()
                assert stored[0] == TOKEN_ENV, stored
                dumped = Path(db).read_bytes()
                assert TOKEN_VALUE.encode() not in dumped
    finally:
        mock.shutdown()
        os.environ.pop(TOKEN_ENV, None)

    print(json.dumps({"studio_phase32_api": "passed"}))


if __name__ == "__main__":
    main()
